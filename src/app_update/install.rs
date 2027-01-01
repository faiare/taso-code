//! 新しい版の取得と確認、アプリの差し替え、起動し直し。
//!
//! アプリと同じボリュームでないと一度に差し替えられないので、アプリの隣に隠したディレクトリを作り、
//! そこで用意する。署名と公証は、macOS の `codesign` に確かめさせる。

use std::ffi::OsStr;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context as _, Result, bail};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use rustix::io::Errno;
use rustix::process::{Pid, test_kill_process};
use sha2::Sha256;

use super::release::{Release, Version};
use crate::child_process::{self, ProcessGroup};
use crate::download;
use crate::localization::{tr, tr_format};

/// 署名するチーム。ほかのチームの署名したアプリには替えない。
const TEAM: &str = "8JDA4KX3YA";
/// アプリと dmg の識別子。`macos/bundle.sh`・`macos/release.sh` と揃える。
const IDENTIFIER: &str = "app.taso-code";
const IMAGE_IDENTIFIER: &str = "app.taso-code.dmg";
/// dmg の中のアプリの名前。
const APP: &str = "Taso Code.app";
/// 用意するディレクトリの名前の先頭。後ろに、アプリのプロセスの番号と連番が付く。
const STAGING_PREFIX: &str = ".taso-code-update-";

/// アプリが終わるのを待ち、前の版を消して、`$3` のアプリを残りの引数を渡して開く。
///
/// アプリの後に動くので、見張り（`ProcessGroup`）は付けられない。代わりに、待つのは 30 秒までにする。
const RELAUNCH: &str = r#"
tries=0
while kill -0 "$1" 2>/dev/null && [ "$tries" -lt 300 ]; do
    sleep 0.1
    tries=$((tries + 1))
done
rm -rf -- "$2"
app=$3
shift 3
exec /usr/bin/open "$app" --args "$@"
"#;

/// 用意の進み具合。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// 取得している。割合（%）は、分かるまで `None`。
    Downloading(Option<u8>),
    /// 署名を確かめて、取り出している。
    Verifying,
}

/// 用意のためのディレクトリ。落とすと消す。
#[derive(Debug)]
pub struct Staging(PathBuf);

impl Staging {
    /// `app` の隣に作る。
    pub fn beside(app: &Path) -> Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let parent = app.parent().context("the app has no parent directory")?;
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = parent.join(format!("{STAGING_PREFIX}{}-{number}", std::process::id()));
        DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .with_context(|| {
                let parent = parent.display();
                tr_format!(
                    "{parent} に書き込めません",
                    "Couldn't write to {parent}",
                    "{parent}에 쓸 수 없습니다"
                )
            })?;
        Ok(Self(dir))
    }

    /// 新しい版のアプリの置き場所。
    pub fn app(&self) -> PathBuf {
        self.0.join(APP)
    }

    fn volume(&self) -> PathBuf {
        self.0.join("volume")
    }

    /// 消さずに残し、その場所を返す。
    fn keep(self) -> PathBuf {
        let dir = self.0.clone();
        std::mem::forget(self);
        dir
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        remove(&self.0);
    }
}

/// 用意のためのディレクトリ `dir` を消す。dmg をつないだままなら、先に外す。
fn remove(dir: &Path) {
    let volume = dir.join("volume");
    if volume.join(APP).exists() {
        detach(&volume, true).ok();
    }
    fs::remove_dir_all(dir).ok();
}

/// 前に途中で終わったアプリが、`app` の隣に残したものを消す。
pub fn remove_abandoned(app: &Path) {
    let entries = app.parent().and_then(|parent| fs::read_dir(parent).ok());
    for entry in entries.into_iter().flatten().flatten() {
        let name = entry.file_name();
        let owner = name
            .to_str()
            .and_then(|name| name.strip_prefix(STAGING_PREFIX))
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(pid, _)| Pid::from_raw(pid.parse().ok()?));
        if owner.is_some_and(|owner| test_kill_process(owner) == Err(Errno::SRCH)) {
            remove(&entry.path());
        }
    }
}

/// `release` を取得して確かめ、`app` の隣に用意する。時間がかかるので、バックグラウンドで呼ぶ。
pub fn prepare(release: &Release, app: &Path, report: &dyn Fn(Progress)) -> Result<Staging> {
    let staging = Staging::beside(app)?;
    let image = staging.0.join("download.dmg");
    download::fetch(&release.image, &image, |percent| {
        report(Progress::Downloading(Some(percent)));
    })?;
    report(Progress::Verifying);
    unpack(&image, release, &staging)?;
    fs::remove_file(&image)?;
    Ok(staging)
}

/// `image` が `release` のものであることを確かめ、中のアプリを `staging` に取り出す。
fn unpack(image: &Path, release: &Release, staging: &Staging) -> Result<()> {
    if !download::hash_file::<Sha256>(image)?.eq_ignore_ascii_case(&release.sha256) {
        bail!(tr!(
            "ダウンロードしたファイルのハッシュが一致しません（改ざんか破損のおそれがあります）",
            "The downloaded file's hash doesn't match (it may have been tampered with or corrupted)",
            "다운로드한 파일의 해시가 일치하지 않습니다(변조되었거나 손상되었을 수 있습니다)"
        ));
    }
    // 確かめる前の dmg を、つながない。
    verify_signature(image, IMAGE_IDENTIFIER)?;
    let volume = staging.volume();
    run(Command::new("/usr/bin/hdiutil")
        .args(["attach", "-quiet", "-readonly", "-nobrowse", "-mountpoint"])
        .args([volume.as_path(), image]))?;
    let app = staging.app();
    let copied = run(Command::new("/usr/bin/ditto").args([&volume.join(APP), &app]));
    // Spotlight などが読んでいると、すぐには外せないことがある。
    detach(&volume, false).or_else(|_| detach(&volume, true))?;
    copied?;
    // 使うのは取り出したものなので、そちらを確かめる。
    verify_signature(&app, IDENTIFIER)?;
    verify_version(&app, release.version)
}

fn detach(volume: &Path, force: bool) -> Result<()> {
    run(Command::new("/usr/bin/hdiutil")
        .args(["detach", "-quiet"])
        .args(force.then_some("-force"))
        .arg(volume))
    .map(drop)
}

/// `path` が、`identifier` として [`TEAM`] の Developer ID で署名され、公証まで済んでいて、その後に
/// 変わっていないことを確かめる。
fn verify_signature(path: &Path, identifier: &str) -> Result<()> {
    let requirement = format!(
        "=identifier \"{identifier}\" and anchor apple generic \
         and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
         and certificate leaf[field.1.2.840.113635.100.6.1.13] exists \
         and certificate leaf[subject.OU] = \"{TEAM}\" and notarized"
    );
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "--deep", "-R", &requirement])
        .arg(path))
    .map(drop)
    .context(tr!(
        "署名を確かめられないため、使いません",
        "It can't be used because its signature couldn't be verified",
        "서명을 확인할 수 없어 사용하지 않습니다"
    ))
}

/// `app` が `version` で、この macOS で動くことを確かめる。
///
/// 署名は古い版でも正しいので、版を確かめないと、前の版に戻されうる。
fn verify_version(app: &Path, version: Version) -> Result<()> {
    let found = info(app, "CFBundleShortVersionString")?;
    if Version::parse(&found) != Some(version) {
        bail!(tr_format!(
            "中のアプリの版が {found} で、{version} ではありません",
            "The app inside is version {found}, not {version}",
            "안에 든 앱의 버전이 {version}이(가) 아니라 {found}입니다"
        ));
    }
    let required = info(app, "LSMinimumSystemVersion")?;
    let system = run(Command::new("/usr/bin/sw_vers").arg("-productVersion"))?;
    let system = text(&system);
    if numbers(&system) < numbers(&required) {
        bail!(tr_format!(
            "{version} を使うには、macOS {required} 以降が必要です",
            "{version} requires macOS {required} or later",
            "{version}을(를) 사용하려면 macOS {required} 이상이 필요합니다"
        ));
    }
    Ok(())
}

/// `app` の Info.plist の `key`。
fn info(app: &Path, key: &str) -> Result<String> {
    let output = run(Command::new("/usr/bin/plutil")
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist")))?;
    Ok(text(&output))
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// macOS の版（`26.1`）を、比べられる形にする。
fn numbers(version: &str) -> Vec<u32> {
    let mut numbers: Vec<u32> = version
        .split('.')
        .map(|number| number.parse().unwrap_or_default())
        .collect();
    // `26` と `26.0` を同じにする。
    while numbers.last() == Some(&0) {
        numbers.pop();
    }
    numbers
}

/// `command` が失敗したら、そのエラーの出力をエラーにする。
fn run(command: &mut Command) -> Result<Output> {
    let output = ProcessGroup::output(command)?;
    if !output.status.success() {
        let program = Path::new(command.get_program())
            .file_name()
            .unwrap_or_default()
            .display()
            .to_string();
        let error = String::from_utf8_lossy(&output.stderr);
        bail!("{program}: {} ({})", error.trim(), output.status);
    }
    Ok(output)
}

/// `app` を `staging` の新しい版と入れ替え、このプロセスが終わったら、`paths` を開いて起動し直す
/// ようにする。失敗したら、`app` は元のまま。
pub fn replace_and_relaunch(staging: Staging, app: &Path, paths: &[PathBuf]) -> Result<()> {
    swap(&staging.app(), app)?;
    if let Err(error) = relaunch(&staging.0, app, paths) {
        swap(&staging.app(), app)?;
        return Err(error.into());
    }
    // 前の版は、起動し直す処理が消す。動いている間は、まだ中のファイルを読むかもしれない。
    staging.keep();
    Ok(())
}

/// 2 つのアプリを、一度に入れ替える。途中で切れても、どちらかが `app` にある。
fn swap(new: &Path, app: &Path) -> Result<()> {
    renameat_with(CWD, new, CWD, app, RenameFlags::EXCHANGE).with_context(|| {
        let app = app.display();
        tr_format!(
            "{app} を差し替えられません",
            "Couldn't replace {app}",
            "{app}을(를) 바꿀 수 없습니다"
        )
    })
}

fn relaunch(staging: &Path, app: &Path, paths: &[PathBuf]) -> io::Result<()> {
    let pid = std::process::id().to_string();
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", RELAUNCH, "taso-code-relaunch", &pid])
        .args([staging, app])
        .args(paths.iter().map(AsRef::<OsStr>::as_ref))
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // 端末から起動したアプリと一緒に、止められないようにする。
        .process_group(0);
    child_process::spawn(&mut command).map(drop)
}

#[cfg(test)]
mod tests;
