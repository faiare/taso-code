//! 計測に使うプロジェクト。毎回同じ中身を一時ディレクトリに作る。

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const COMMITS: usize = 3_000;

/// ツリーが 1 つのディレクトリから持つ上限（5,000 件）を超える数。
const MANY_FILES: usize = 6_000;

pub struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    /// 信頼済みのプロジェクト `project` と、アプリのデータを置く `home`。
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("create a directory");
        let fixture = Self { dir };
        let project = fixture.path("project");
        fs::create_dir_all(project.join("many")).unwrap();
        import_history(&project);
        for ix in 0..MANY_FILES {
            fs::write(project.join(format!("many/file-{ix:05}.txt")), "").unwrap();
        }
        let data = fixture.home().join("Library/Application Support/taso-code");
        fs::create_dir_all(&data).unwrap();
        // 初めての起動の案内を出さない。
        fs::write(data.join("settings.json"), "{}").unwrap();
        fs::write(
            data.join("trusted-projects"),
            format!("{}\n", fixture.project().display()),
        )
        .unwrap();
        fixture
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    pub fn home(&self) -> PathBuf {
        self.path("home")
    }

    pub fn project(&self) -> PathBuf {
        self.path("project")
    }
}

/// `COMMITS` 件のコミットを、1 つずつ `git commit` せずにまとめて作る。
fn import_history(project: &Path) {
    let git = |args: &[&str]| {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(project)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        command
    };
    let run = |args: &[&str]| assert!(git(args).status().expect("run git").success(), "{args:?}");
    run(&["init", "-q", "-b", "main"]);

    let mut stream = String::new();
    for ix in 0..COMMITS {
        let message = format!("Commit number {ix}");
        let contents = if ix == 0 { manifest() } else { String::new() };
        let _ = write!(
            stream,
            "commit refs/heads/main\ncommitter Tester <tester@example.com> {} +0900\n\
             data {}\n{message}\n",
            1_700_000_000 + ix * 60,
            message.len(),
        );
        if ix == 0 {
            for (name, contents) in [
                ("large.toml", contents.as_str()),
                (".gitignore", "many/\n"),
                ("small.toml", "[package]\nname = \"small\"\n"),
            ] {
                let _ = write!(
                    stream,
                    "M 100644 inline {name}\ndata {}\n{contents}\n",
                    contents.len()
                );
            }
        }
    }
    let mut import = git(&["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .expect("run git fast-import");
    import
        .stdin
        .take()
        .unwrap()
        .write_all(stream.as_bytes())
        .unwrap();
    assert!(import.wait().unwrap().success());
    run(&["reset", "-q", "--hard"]);
}

/// 約 1 MB の TOML。ハイライトはするが、言語サーバーは使わない。
fn manifest() -> String {
    let mut text = String::new();
    for ix in 0..8_000 {
        let _ = write!(
            text,
            "[section-{ix:05}]\nname = \"value {ix}\" # comment\nnumbers = [1, 2, 3]\nenabled = true\n\n",
        );
    }
    text
}
