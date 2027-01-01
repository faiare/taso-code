use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Instant;

use super::{RELAUNCH, STAGING_PREFIX, Staging, numbers, prepare, remove_abandoned, swap};
use crate::app_update::release::{Release, Version};
use crate::test_wait::TIMEOUT;

/// 正規化したパスの一時ディレクトリ。
fn temp() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap();
    (temp, path)
}

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_staging_directory_is_made_beside_the_app_and_removed_when_dropped() {
    let (_temp, dir) = temp();
    let app = dir.join("Taso Code.app");

    let first = Staging::beside(&app).unwrap();
    let second = Staging::beside(&app).unwrap();

    let staged = first.app();
    let staging = staged.parent().unwrap().to_path_buf();
    assert_eq!(staging.parent(), Some(dir.as_path()));
    assert_ne!(second.app(), staged);
    assert_eq!(staged.file_name().unwrap(), "Taso Code.app");
    let mode = fs::metadata(&staging).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700, "ほかの利用者に触らせない");
    write(&staged.join("Contents/Info.plist"), "");

    drop(first);

    assert!(!staging.exists());
    drop(second);
    assert_eq!(names(&dir), Vec::<String>::new());
}

#[test]
fn only_what_finished_processes_left_behind_is_removed() {
    let (_temp, dir) = temp();
    let mut finished = Command::new("/bin/sh").args(["-c", ":"]).spawn().unwrap();
    let dead = finished.id();
    finished.wait().unwrap();
    let alive = std::process::id();
    let abandoned = format!("{STAGING_PREFIX}{dead}-0");
    let kept = [
        format!("{STAGING_PREFIX}{alive}-0"),
        format!("{STAGING_PREFIX}notanumber-0"),
        format!("{STAGING_PREFIX}{dead}"),
        format!("other-{dead}-0"),
        "Taso Code.app".to_owned(),
    ];
    for name in kept.iter().chain([&abandoned]) {
        write(&dir.join(name).join("file"), "");
    }

    remove_abandoned(&dir.join("Taso Code.app"));

    let mut expected = kept.to_vec();
    expected.sort();
    assert_eq!(names(&dir), expected);
}

#[test]
fn two_apps_are_exchanged() {
    let (_temp, dir) = temp();
    let (new, app) = (dir.join("new.app"), dir.join("Taso Code.app"));
    write(&new.join("version"), "new");
    write(&app.join("version"), "old");

    swap(&new, &app).unwrap();

    assert_eq!(fs::read_to_string(app.join("version")).unwrap(), "new");
    assert_eq!(fs::read_to_string(new.join("version")).unwrap(), "old");
}

#[test]
fn the_app_stays_when_it_cannot_be_exchanged() {
    let (_temp, dir) = temp();
    let app = dir.join("Taso Code.app");
    write(&app.join("version"), "old");

    let error = swap(&dir.join("missing.app"), &app).unwrap_err();

    assert!(
        format!("{error:#}").contains("差し替えられません"),
        "{error:#}"
    );
    assert_eq!(fs::read_to_string(app.join("version")).unwrap(), "old");
    assert_eq!(names(&dir), ["Taso Code.app"]);
}

#[test]
fn nothing_is_left_when_the_download_cannot_start() {
    let (_temp, dir) = temp();
    let app = dir.join("Taso Code.app");
    write(&app.join("version"), "old");
    let release = Release {
        version: Version::current(),
        // https のほかは、取得しない。
        image: format!("file://{}", app.join("version").display()),
        size: 3,
        sha256: "0".repeat(64),
    };

    assert!(prepare(&release, &app, &|_| {}).is_err());

    assert_eq!(names(&dir), ["Taso Code.app"]);
}

#[test]
fn macos_versions_are_compared_by_their_numbers() {
    assert_eq!(numbers("26"), numbers("26.0"));
    assert_eq!(numbers("26.0.0"), numbers("26"));
    assert!(numbers("26.10") > numbers("26.9"));
    assert!(numbers("26.0.1") > numbers("26"));
    assert!(numbers("15.7") < numbers("26"));
}

/// `open` の代わりに、引数を 1 行ずつ `opened` に書くスクリプトに替えた [`RELAUNCH`]。
fn relaunch_script(dir: &Path) -> String {
    assert_eq!(RELAUNCH.matches("/usr/bin/open").count(), 1);
    let recorder = dir.join("open");
    write(
        &recorder,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$(dirname \"$0\")/opened\"\n",
    );
    fs::set_permissions(&recorder, fs::Permissions::from_mode(0o755)).unwrap();
    RELAUNCH
        .replace("/usr/bin/open", &format!("'{}'", recorder.display()))
        // 待っていることを、外から分かるようにする。
        .replace("sleep 0.1", &format!(": > '{}'; sleep 0.1", dir.join("waiting").display()))
}

fn wait_for_file(path: &Path) {
    let deadline = Instant::now() + TIMEOUT;
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "{} を待ちきれません",
            path.display()
        );
        std::thread::yield_now();
    }
}

fn sleeper() -> Child {
    Command::new("/bin/sleep").arg("60").spawn().unwrap()
}

#[test]
fn relaunching_waits_for_the_app_to_end_and_passes_the_paths_as_they_are() {
    let (_temp, dir) = temp();
    let script = relaunch_script(&dir);
    let staging = dir.join(".staging dir");
    write(&staging.join("Taso Code.app/file"), "");
    let app = dir.join("My Apps/Taso Code.app");
    let paths = [
        "/tmp/with space/file name.txt",
        "/tmp/it's \"quoted\"",
        "/tmp/$HOME `id` ; * \\n",
        "-n",
        "/tmp/日本語",
    ];
    let mut running = sleeper();
    let mut relaunch = Command::new("/bin/sh")
        .args(["-c", &script, "taso-code-relaunch"])
        .arg(running.id().to_string())
        .args([&staging, &app])
        .args(paths)
        .spawn()
        .unwrap();

    wait_for_file(&dir.join("waiting"));
    assert!(staging.exists(), "アプリが動いている間は消さない");
    assert!(!dir.join("opened").exists(), "アプリが終わるまで開かない");
    running.kill().unwrap();
    running.wait().unwrap();

    assert!(relaunch.wait().unwrap().success());
    assert!(!staging.exists());
    let opened = fs::read_to_string(dir.join("opened")).unwrap();
    let app = app.display().to_string();
    let mut expected = vec![app.as_str(), "--args"];
    expected.extend(paths);
    assert_eq!(opened.lines().collect::<Vec<_>>(), expected);
}

/// `codesign`・`hdiutil`・`plutil` を使うもの。
#[cfg(target_os = "macos")]
mod macos {
    use std::path::Path;
    use std::process::Command;

    use sha2::Sha256;

    use super::super::{
        IDENTIFIER, IMAGE_IDENTIFIER, Staging, replace_and_relaunch, unpack, verify_signature,
        verify_version,
    };
    use super::{names, temp, write};
    use crate::app_update::release::{Release, Version};
    use crate::download;

    fn run(program: &str, args: &[&str], path: &Path) {
        let status = Command::new(program).args(args).arg(path).status().unwrap();
        assert!(status.success(), "{program} {args:?}");
    }

    fn plist(version: &str, minimum: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
             <key>CFBundleShortVersionString</key><string>{version}</string>\
             <key>CFBundleIdentifier</key><string>{IDENTIFIER}</string>\
             <key>CFBundleExecutable</key><string>taso-code</string>\
             <key>CFBundlePackageType</key><string>APPL</string>\
             <key>LSMinimumSystemVersion</key><string>{minimum}</string>\
             </dict></plist>\n"
        )
    }

    /// 署名していないアプリ。
    fn app(dir: &Path) -> std::path::PathBuf {
        let app = dir.join("Taso Code.app");
        write(&app.join("Contents/Info.plist"), &plist("1.2.3", "26.0"));
        let executable = app.join("Contents/MacOS/taso-code");
        std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
        std::fs::copy("/usr/bin/true", executable).unwrap();
        app
    }

    fn assert_rejected(path: &Path, identifier: &str, what: &str) {
        let error = verify_signature(path, identifier).expect_err(what);
        let error = format!("{error:#}");
        assert!(error.contains("署名を確かめられない"), "{what}: {error}");
        // 条件の書き方の誤りで、何でも拒んでいるのではない。
        assert!(!error.contains("syntax"), "{what}: {error}");
        assert!(!error.contains("invalid requirement"), "{what}: {error}");
    }

    #[test]
    fn unsigned_ad_hoc_signed_and_modified_apps_are_rejected() {
        let (_temp, dir) = temp();
        let app = app(&dir);
        assert_rejected(&app, IDENTIFIER, "署名がない");

        run(
            "/usr/bin/codesign",
            &["--force", "--sign", "-", "--identifier", IDENTIFIER],
            &app,
        );
        run("/usr/bin/codesign", &["--verify", "--strict"], &app);
        assert_rejected(&app, IDENTIFIER, "自分で署名した");

        write(&app.join("Contents/Info.plist"), &plist("9.9.9", "26.0"));
        assert_rejected(&app, IDENTIFIER, "署名の後に書き換えた");
    }

    #[test]
    fn a_program_signed_by_somebody_else_is_rejected() {
        assert_rejected(Path::new("/usr/bin/true"), IDENTIFIER, "Apple の署名");
    }

    #[test]
    fn only_the_expected_version_that_runs_on_this_system_is_accepted() {
        let (_temp, dir) = temp();
        let app = app(&dir);
        let check = |bundled: &str, minimum: &str, expected: &str| {
            write(&app.join("Contents/Info.plist"), &plist(bundled, minimum));
            verify_version(&app, Version::parse(expected).unwrap())
                .map_err(|error| format!("{error:#}"))
        };

        assert_eq!(check("1.2.3", "11.0", "1.2.3"), Ok(()));
        // 署名の正しい古い版に、戻させない。
        let older = check("1.2.2", "11.0", "1.2.3").unwrap_err();
        assert!(older.contains("版が 1.2.2"), "{older}");
        assert!(check("1.2.4", "11.0", "1.2.3").is_err());
        assert!(check("1.2", "11.0", "1.2.3").is_err());
        let too_new = check("1.2.3", "999.0", "1.2.3").unwrap_err();
        assert!(too_new.contains("macOS 999.0 以降"), "{too_new}");
    }

    fn image(dir: &Path) -> std::path::PathBuf {
        let contents = dir.join("contents");
        app(&contents);
        let image = dir.join("download.dmg");
        let status = Command::new("/usr/bin/hdiutil")
            .args(["create", "-quiet", "-fs", "HFS+", "-volname", "Taso Code"])
            .arg("-srcfolder")
            .arg(&contents)
            .arg(&image)
            .status()
            .unwrap();
        assert!(status.success());
        image
    }

    #[test]
    fn a_disk_image_with_another_hash_or_without_a_signature_is_not_used() {
        let (_temp, dir) = temp();
        let image = image(&dir);
        let staging = Staging::beside(&dir.join("Taso Code.app")).unwrap();
        let mut release = Release {
            version: Version::parse("1.2.3").unwrap(),
            image: String::new(),
            size: 0,
            sha256: "0".repeat(64),
        };

        let error = unpack(&image, &release, &staging).unwrap_err();
        assert!(
            format!("{error:#}").contains("ハッシュが一致しません"),
            "{error:#}"
        );
        assert!(!staging.app().exists());

        // ハッシュが合っても、署名がなければ、つながずに拒む。大文字で届いても合う。
        release.sha256 = download::hash_file::<Sha256>(&image)
            .unwrap()
            .to_uppercase();
        let error = unpack(&image, &release, &staging).unwrap_err();
        assert!(
            format!("{error:#}").contains("署名を確かめられない"),
            "{error:#}"
        );
        assert!(!staging.app().exists());
        assert!(!staging.volume().exists());

        run(
            "/usr/bin/codesign",
            &["--sign", "-", "--identifier", IMAGE_IDENTIFIER],
            &image,
        );
        release.sha256 = download::hash_file::<Sha256>(&image).unwrap();
        assert!(unpack(&image, &release, &staging).is_err());
        assert!(!staging.volume().exists());
    }

    #[test]
    fn a_failed_replacement_leaves_the_app_and_nothing_else() {
        let (_temp, dir) = temp();
        let app = dir.join("Taso Code.app");
        write(&app.join("version"), "old");
        // 用意したアプリがないので、入れ替えられない（起動し直す処理は動かない）。
        let staging = Staging::beside(&app).unwrap();

        assert!(replace_and_relaunch(staging, &app, &[]).is_err());

        assert_eq!(std::fs::read_to_string(app.join("version")).unwrap(), "old");
        assert_eq!(names(&dir), ["Taso Code.app"]);
    }
}
