//! `Formatter::find` の選び方。

use std::ffi::OsString;
use std::path::PathBuf;

use tempfile::TempDir;

use super::write;
use crate::formatter::{Formatter, Input};

/// プロジェクト（`project`）と、rustfmt のある `bin` を持つ一時ディレクトリ。
struct Project {
    temp: TempDir,
}

impl Project {
    fn new(files: &[&str]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        write(temp.path(), "bin/rustfmt", "");
        let project = Self { temp };
        std::fs::create_dir_all(project.root()).unwrap();
        for file in files {
            write(&project.root(), file, "");
        }
        project
    }

    fn root(&self) -> PathBuf {
        self.temp.path().join("project")
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root().join(relative)
    }

    fn find(&self, relative: &str, language: &str) -> Option<Formatter> {
        Formatter::find(
            &self.path(relative),
            &self.root(),
            language,
            &[self.temp.path().join("bin")],
        )
    }
}

fn edition_of(formatter: &Formatter) -> Option<&OsString> {
    let ix = formatter.args.iter().position(|arg| arg == "--edition")?;
    formatter.args.get(ix + 1)
}

#[test]
fn rust_without_a_cargo_manifest_has_no_formatter() {
    assert_eq!(Project::new(&[]).find("src/a.rs", "rust"), None);
}

#[test]
fn rust_in_a_cargo_project_uses_rustfmt_with_its_edition() {
    let project = Project::new(&[]);
    write(
        &project.root(),
        "Cargo.toml",
        "[package]\nedition = \"2021\"\n",
    );
    let formatter = project.find("src/a.rs", "rust").unwrap();
    assert_eq!(formatter.name, "rustfmt");
    assert_eq!(formatter.program, project.temp.path().join("bin/rustfmt"));
    assert_eq!(edition_of(&formatter).unwrap(), "2021");
    assert_eq!(formatter.input, Input::Stdin);
}

#[test]
fn the_workspace_edition_is_used_when_the_nearest_manifest_has_none() {
    let project = Project::new(&[]);
    write(
        &project.root(),
        "Cargo.toml",
        "[workspace.package]\nedition = \"2024\"\n",
    );
    write(
        &project.root(),
        "member/Cargo.toml",
        "[package]\nedition.workspace = true\n",
    );
    let formatter = project.find("member/src/a.rs", "rust").unwrap();
    assert_eq!(edition_of(&formatter).unwrap(), "2024");
}

#[test]
fn rust_without_rustfmt_on_the_search_path_has_no_formatter() {
    let project = Project::new(&["Cargo.toml"]);
    assert_eq!(
        Formatter::find(&project.path("a.rs"), &project.root(), "rust", &[]),
        None
    );
}

#[test]
fn nothing_outside_the_project_root_is_used() {
    let project = Project::new(&[]);
    for file in [
        "Cargo.toml",
        "node_modules/.bin/prettier",
        "vendor/bin/pint",
    ] {
        write(project.temp.path(), file, "");
    }
    for (file, language) in [("a.rs", "rust"), ("a.ts", "typescript"), ("a.php", "php")] {
        assert_eq!(project.find(file, language), None, "{language}");
    }
}

#[test]
fn the_nearest_node_modules_wins() {
    let project = Project::new(&[
        "node_modules/.bin/prettier",
        "packages/a/node_modules/.bin/prettier",
    ]);
    let near = project.find("packages/a/src/x.ts", "typescript").unwrap();
    assert_eq!(
        near.program,
        project.path("packages/a/node_modules/.bin/prettier")
    );
    let far = project.find("packages/b/x.ts", "typescript").unwrap();
    assert_eq!(far.program, project.path("node_modules/.bin/prettier"));
}

#[test]
fn biome_wins_over_prettier_only_when_configured() {
    let files = ["node_modules/.bin/biome", "node_modules/.bin/prettier"];
    let project = Project::new(&files);
    assert_eq!(project.find("a.ts", "typescript").unwrap().name, "Prettier");
    for config in ["biome.json", "biome.jsonc"] {
        let project = Project::new(&files);
        write(&project.root(), config, "{}");
        assert_eq!(
            project.find("src/a.ts", "typescript").unwrap().name,
            "Biome",
            "{config}"
        );
    }
}

#[test]
fn biome_is_found_when_its_configuration_is_in_another_directory() {
    // パッケージごとに入れて、設定をルートにまとめたモノレポと、その逆。
    for (program, config) in [
        ("packages/a/node_modules/.bin/biome", "biome.json"),
        ("node_modules/.bin/biome", "packages/a/biome.json"),
    ] {
        let project = Project::new(&[program]);
        write(&project.root(), config, "{}");
        assert_eq!(
            project
                .find("packages/a/x.ts", "typescript")
                .map(|formatter| formatter.name),
            Some("Biome"),
            "{program}"
        );
    }
}

#[test]
fn a_language_no_node_formatter_handles_has_none() {
    let project = Project::new(&["node_modules/.bin/prettier"]);
    assert_eq!(project.find("a.py", "python"), None);
}

#[test]
fn php_prefers_pint_over_php_cs_fixer() {
    let project = Project::new(&[
        "vendor/bin/pint",
        "vendor/bin/php-cs-fixer",
        ".php-cs-fixer.php",
    ]);
    let formatter = project.find("app/a.php", "php").unwrap();
    assert_eq!(formatter.name, "Pint");
    assert_eq!(formatter.program, project.path("vendor/bin/pint"));
    assert_eq!(formatter.input, Input::File);
}

#[test]
fn php_cs_fixer_is_used_only_with_a_config() {
    let project = Project::new(&["vendor/bin/php-cs-fixer"]);
    assert_eq!(project.find("a.php", "php"), None);
    for config in [".php-cs-fixer.php", ".php-cs-fixer.dist.php"] {
        let project = Project::new(&["vendor/bin/php-cs-fixer", config]);
        let formatter = project.find("app/a.php", "php").unwrap();
        assert_eq!(formatter.name, "PHP CS Fixer", "{config}");
        assert_eq!(formatter.input, Input::File);
    }
}
