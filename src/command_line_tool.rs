//! ターミナルから開くコマンド `taso` を、利用者のディレクトリに入れる。
//!
//! コマンドの中身はアプリに同梱したシェルスクリプト（`macos/taso`）で、`~/.taso/bin/taso` には
//! シンボリックリンクだけを置く。シェルの設定は書き換えず、`PATH` に足す 1 行を見せる。

mod dialog;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{fmt, fs, io};

use crate::localization::tr;

pub use dialog::open;

/// 入れるのに使うもの。
#[derive(Clone, Debug)]
pub struct Setup {
    /// 動いているアプリの実行ファイル。
    pub executable: PathBuf,
    /// 利用者のホームディレクトリ。
    pub home: PathBuf,
    /// 利用者のシェル。
    pub shell: PathBuf,
}

impl Setup {
    /// コマンドを置くところ。
    fn link(&self) -> PathBuf {
        self.home.join(".taso/bin/taso")
    }

    /// アプリに同梱したスクリプト。
    fn script(&self) -> Result<PathBuf, Unavailable> {
        let script = self
            .executable
            .parent()
            .filter(|dir| dir.ends_with("Contents/MacOS"))
            .and_then(Path::parent)
            .map(|contents| contents.join("Resources/taso"))
            .filter(|script| script.is_file())
            .ok_or(Unavailable::NotBundled)?;
        // ダウンロードしたまま開いたアプリは、起動のたびに変わる一時的な場所で動く。
        if script
            .components()
            .any(|component| component.as_os_str() == "AppTranslocation")
        {
            return Err(Unavailable::Translocated);
        }
        Ok(script)
    }
}

/// コマンドを入れられない理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unavailable {
    NotBundled,
    Translocated,
}

impl fmt::Display for Unavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotBundled => {
                tr!(
                    "コマンドはアプリに同梱したものを使うので、cargo run \
                     などで起動した開発用のビルドからは入れられません。macos/bundle.sh \
                     で組み立てたアプリから入れてください。",
                    "The command comes bundled with the app, so it can't be installed \
                     from a development build started with cargo run or similar. \
                     Install it from an app built with macos/bundle.sh.",
                    "명령은 앱에 포함된 것을 사용하므로 cargo run 등으로 실행한 개발용 \
                     빌드에서는 설치할 수 없습니다. macos/bundle.sh로 만든 앱에서 \
                     설치하세요."
                )
            }
            Self::Translocated => {
                tr!(
                    "アプリが一時的な場所で動いています。アプリケーションフォルダに移して、\
                     開き直してから入れてください。",
                    "The app is running from a temporary location. Move it to the Applications \
                     folder and reopen it, then install the command.",
                    "앱이 임시 위치에서 실행 중입니다. 응용 프로그램 폴더로 옮기고 다시 연 다음 \
                     설치하세요."
                )
            }
        })
    }
}

/// コマンドを置くところに、いまあるもの。
#[derive(Debug, PartialEq, Eq)]
enum Existing {
    Nothing,
    /// このアプリのコマンドが、もう入っている。
    Installed,
    /// 別のアプリへのリンク（移す前のこのアプリなど）。行き先を持つ。
    Link(PathBuf),
    /// リンクでないもの。
    Other,
}

fn existing(link: &Path, script: &Path) -> io::Result<Existing> {
    match fs::symlink_metadata(link) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Existing::Nothing),
        Err(error) => Err(error),
        Ok(metadata) if metadata.is_symlink() => {
            let target = fs::read_link(link)?;
            Ok(if target == script {
                Existing::Installed
            } else {
                Existing::Link(target)
            })
        }
        Ok(_) => Ok(Existing::Other),
    }
}

/// `link` を `script` へのシンボリックリンクにする。`replace` でなければ、すでにあるものには
/// 触れずに失敗する。
fn install(link: &Path, script: &Path, replace: bool) -> io::Result<()> {
    if let Some(dir) = link.parent() {
        fs::create_dir_all(dir)?;
    }
    if !replace {
        return symlink(script, link);
    }
    // 途中で失敗しても前のものが残るよう、隣に作ってから置き換える。
    let temporary = link.with_extension(format!("{}.tmp", std::process::id()));
    symlink(script, &temporary)?;
    fs::rename(&temporary, link).inspect_err(|_| {
        fs::remove_file(&temporary).ok();
    })
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// `PATH` に足す 1 行と、それを書くファイル。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PathLine {
    line: &'static str,
    /// 知らないシェルなら `None`。
    file: Option<&'static str>,
}

impl PathLine {
    fn for_shell(shell: &Path) -> Self {
        const EXPORT: &str = r#"export PATH="$HOME/.taso/bin:$PATH""#;
        let (line, file) = match shell.file_name().and_then(OsStr::to_str) {
            Some("zsh") => (EXPORT, Some("~/.zshrc")),
            // macOS のターミナルは、ログインシェルとして起動する。
            Some("bash") => (EXPORT, Some("~/.bash_profile")),
            Some("fish") => (
                "fish_add_path ~/.taso/bin",
                Some("~/.config/fish/config.fish"),
            ),
            _ => (EXPORT, None),
        };
        Self { line, file }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    use super::{Existing, PathLine, Setup, Unavailable, existing, install, symlink};

    /// `dir` に、スクリプトを同梱したアプリの形を作る。
    pub(super) fn bundle(dir: &Path) -> Setup {
        let contents = dir.join("Taso Code.app/Contents");
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        fs::create_dir_all(contents.join("Resources")).unwrap();
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("macos/taso"),
            contents.join("Resources/taso"),
        )
        .unwrap();
        let home = dir.join("home");
        fs::create_dir(&home).unwrap();
        Setup {
            executable: contents.join("MacOS/taso-code"),
            home,
            shell: "/bin/zsh".into(),
        }
    }

    fn temp() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap();
        (temp, path)
    }

    #[test]
    fn only_an_app_in_a_lasting_place_offers_the_script() {
        let (_temp, dir) = temp();
        let setup = bundle(&dir);
        assert_eq!(
            setup.script(),
            Ok(dir.join("Taso Code.app/Contents/Resources/taso"))
        );

        let development = Setup {
            executable: "/src/target/debug/taso-code".into(),
            ..setup
        };
        assert_eq!(development.script(), Err(Unavailable::NotBundled));

        let translocated = dir.join("AppTranslocation");
        fs::create_dir(&translocated).unwrap();
        assert_eq!(
            bundle(&translocated).script(),
            Err(Unavailable::Translocated)
        );
    }

    #[test]
    fn installing_replaces_other_things_only_when_told() {
        let (_temp, dir) = temp();
        let setup = bundle(&dir);
        let (link, script) = (setup.link(), setup.script().unwrap());
        assert_eq!(existing(&link, &script).unwrap(), Existing::Nothing);

        install(&link, &script, false).unwrap();
        assert_eq!(existing(&link, &script).unwrap(), Existing::Installed);

        fs::remove_file(&link).unwrap();
        fs::write(&link, "mine").unwrap();
        assert_eq!(existing(&link, &script).unwrap(), Existing::Other);
        assert!(install(&link, &script, false).is_err());
        assert_eq!(fs::read_to_string(&link).unwrap(), "mine");

        // 行き先のなくなったリンクも、あるものとして扱う。
        fs::remove_file(&link).unwrap();
        symlink(Path::new("/gone/taso"), &link).unwrap();
        assert_eq!(
            existing(&link, &script).unwrap(),
            Existing::Link("/gone/taso".into())
        );
        install(&link, &script, true).unwrap();
        assert_eq!(existing(&link, &script).unwrap(), Existing::Installed);
        // 作業用のリンクは残らない。
        assert_eq!(fs::read_dir(link.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn the_path_line_follows_the_shell() {
        let line = |shell: &str| PathLine::for_shell(Path::new(shell));
        assert_eq!(line("/bin/zsh").file, Some("~/.zshrc"));
        assert_eq!(line("/opt/homebrew/bin/bash").file, Some("~/.bash_profile"));
        assert_eq!(line("/bin/bash").line, line("/bin/zsh").line);
        assert_eq!(
            line("/opt/homebrew/bin/fish"),
            PathLine {
                line: "fish_add_path ~/.taso/bin",
                file: Some("~/.config/fish/config.fish"),
            }
        );
        assert_eq!(line("/bin/ksh").file, None);
    }

    /// 入れたコマンドを、`open` の代わりに引数を 1 行ずつ書き出すものを使って `cwd` で動かす。
    fn run(setup: &Setup, cwd: &Path, args: &[&str]) -> Output {
        let bin = setup.home.join("fake-bin");
        fs::create_dir_all(&bin).unwrap();
        // このプロセスで書いたファイルは、並行するテストの fork と重なると実行できないことがある
        // （ETXTBSY）ので、書くのも別のプロセスに任せる。
        let written = Command::new("/bin/sh")
            .args(["-c", r#"cat > "$1" && chmod +x "$1""#, "sh"])
            .arg(bin.join("open"))
            .stdin(fs::File::open(fake_open(&bin)).unwrap())
            .status()
            .unwrap();
        assert!(written.success());
        Command::new("/bin/sh")
            .arg(setup.link())
            .args(args)
            .current_dir(cwd)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .output()
            .unwrap()
    }

    /// `open` の代わりに動かすスクリプトの中身を置いたファイル。
    fn fake_open(dir: &Path) -> PathBuf {
        let source = dir.join("open.sh");
        fs::write(
            &source,
            "#!/bin/sh\nfor arg; do printf '%s\\n' \"$arg\"; done\n",
        )
        .unwrap();
        source
    }

    #[test]
    fn the_command_hands_absolute_paths_to_the_app() {
        let (_temp, dir) = temp();
        let setup = bundle(&dir);
        install(&setup.link(), &setup.script().unwrap(), false).unwrap();
        let work = dir.join("my work");
        fs::create_dir_all(work.join("sub")).unwrap();
        fs::write(work.join("a.txt"), "").unwrap();
        symlink(Path::new("a.txt"), &work.join("link.txt")).unwrap();
        let app = dir.join("Taso Code.app").display().to_string();
        let work_path = work.display().to_string();

        let opened = |args: &[&str]| {
            let output = run(&setup, &work, args);
            assert!(output.status.success(), "{output:?}");
            let text = String::from_utf8(output.stdout).unwrap();
            let lines: Vec<String> = text.lines().map(str::to_owned).collect();
            assert_eq!(lines[..2], ["-a".to_owned(), app.clone()]);
            lines[2..].to_vec()
        };

        assert_eq!(opened(&[]), std::slice::from_ref(&work_path));
        assert_eq!(
            opened(&["sub/..", "a.txt", "./link.txt", "/"]),
            [
                work_path.clone(),
                format!("{work_path}/a.txt"),
                // リンクは、プロジェクトの中のものとして開けるよう、名前を残す。
                format!("{work_path}/link.txt"),
                "/".to_owned(),
            ]
        );
    }

    #[test]
    fn the_command_opens_nothing_when_a_path_is_missing() {
        let (_temp, dir) = temp();
        let setup = bundle(&dir);
        install(&setup.link(), &setup.script().unwrap(), false).unwrap();
        fs::write(dir.join("a.txt"), "").unwrap();

        let output = run(&setup, &dir, &["a.txt", "gone.txt"]);

        assert_eq!(output.status.code(), Some(1));
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "");
        let error = String::from_utf8(output.stderr).unwrap();
        assert_eq!(error, "taso: gone.txt がありません\n");
    }
}
