use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;

use super::{Candidate, MAX_CANDIDATES, MAX_FILE_BYTES, MAX_PER_SOURCE, Source, detect, matching};
use crate::exclusions::ExcludedDirs;

fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, contents) in files {
        write(dir.path(), name, contents);
    }
    dir
}

fn write(root: &Path, name: &str, contents: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn make_executable(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn found(root: &Path) -> Vec<Candidate> {
    detect(root, &ExcludedDirs::default()).commands
}

/// 見つけたものの、コマンドと作業ディレクトリ。
fn commands(root: &Path) -> Vec<String> {
    found(root).iter().map(Candidate::label).collect()
}

#[test]
fn package_scripts_use_the_nearest_package_manager() {
    let scripts = r#"{"scripts":{"//":"note","dev":"x","a b":"y","-x":"z","n":1}}"#;
    let dir = project(&[
        (
            "package.json",
            r#"{"packageManager":"pnpm@9.1.0+sha","scripts":{"build":"x"}}"#,
        ),
        // `packageManager` が、ロックファイルより優先する。
        ("yarn.lock", ""),
        ("web/package.json", scripts),
        ("api/bun.lock", ""),
        ("api/package.json", r#"{"scripts":{"dev":"x"}}"#),
        ("npm/package-lock.json", ""),
        ("npm/package.json", r#"{"scripts":{"dev":"x"}}"#),
    ]);
    assert_eq!(
        commands(dir.path()),
        [
            "pnpm run build",
            "bun run dev (api)",
            "npm run dev (npm)",
            "pnpm run dev (web)",
            "pnpm run 'a b' (web)",
            "pnpm run n (web)",
        ]
    );
    let web = &found(dir.path())[3];
    assert_eq!(
        (&*web.name, &*web.directory, &*web.source.label()),
        ("dev (web)", "web", "web/package.json")
    );
}

#[test]
fn laravel_projects_offer_composer_scripts_and_artisan() {
    let dir = project(&[
        ("artisan", "#!/usr/bin/env php"),
        (
            "composer.json",
            r#"{"scripts":{"dev":["a"],"post-autoload-dump":[],"post-update-cmd":[],"pre-commit":"x"}}"#,
        ),
    ]);
    let commands = commands(dir.path());
    assert_eq!(
        commands[..3],
        [
            "composer run dev",
            "composer run pre-commit",
            "php artisan serve"
        ]
    );
    assert!(commands.contains(&"php artisan queue:work".to_owned()));
}

#[test]
fn cargo_offers_binaries_and_examples() {
    let dir = project(&[
        ("Cargo.toml", "[workspace]\nmembers = [\"one\", \"many\"]"),
        ("one/Cargo.toml", "[package]\nname = \"one\""),
        ("one/src/main.rs", ""),
        ("one/examples/demo.rs", ""),
        ("one/examples/big/main.rs", ""),
        ("one/examples/data/a.txt", ""),
        (
            "many/Cargo.toml",
            "[package]\nname = \"many\"\n[[bin]]\nname = \"renamed\"\npath = \"src/bin/b.rs\"",
        ),
        ("many/src/main.rs", ""),
        ("many/src/bin/a.rs", ""),
        ("many/src/bin/b.rs", ""),
        ("lib/Cargo.toml", "[package]\nname = \"lib\""),
    ]);
    assert_eq!(
        commands(dir.path()),
        [
            "cargo build",
            "cargo test",
            "cargo build (lib)",
            "cargo test (lib)",
            "cargo run --bin many (many)",
            "cargo run --bin a (many)",
            "cargo run --bin renamed (many)",
            "cargo build (many)",
            "cargo test (many)",
            "cargo run (one)",
            "cargo run --example big (one)",
            "cargo run --example demo (one)",
            "cargo build (one)",
            "cargo test (one)",
        ]
    );
}

#[test]
fn only_executable_shell_scripts_are_offered() {
    let dir = project(&[
        ("Makefile", "up:\n\ttrue"),
        ("run me.sh", ""),
        ("not-executable.sh", ""),
        ("scripts/deploy", "#!/usr/bin/env bash\n"),
        ("scripts/tool", "#!/usr/bin/env python3\n"),
        ("bin/console.sh", "#!/usr/bin/php\n"),
        ("app/bin/start", "#!/bin/sh\n"),
        ("app/other.sh", ""),
    ]);
    let root = dir.path();
    for name in [
        "run me.sh",
        "scripts/deploy",
        "scripts/tool",
        "bin/console.sh",
        "app/bin/start",
        "app/other.sh",
    ] {
        make_executable(&root.join(name));
    }
    assert_eq!(
        commands(root),
        [
            "make up",
            "'./run me.sh'",
            "./scripts/deploy",
            "./bin/start (app)"
        ]
    );
}

#[test]
fn excluded_hidden_and_deep_directories_are_not_searched() {
    let makefile = "x:";
    let dir = project(&[
        ("a/b/c/d/Makefile", makefile),
        ("a/b/c/d/e/Makefile", makefile),
        (".git/Makefile", makefile),
        ("vendor/x/Makefile", makefile),
        ("scripts/a.sh", ""),
    ]);
    let root = dir.path();
    make_executable(&root.join("scripts/a.sh"));
    let excluded = ExcludedDirs::of([root.join("vendor"), root.join("scripts")]);
    let found: Vec<_> = detect(root, &excluded)
        .commands
        .iter()
        .map(Candidate::label)
        .collect();
    assert_eq!(found, ["make x (a/b/c/d)"]);
}

#[test]
fn broken_large_and_special_files_do_not_get_in_the_way() {
    let dir = project(&[
        ("Makefile", "ok:"),
        ("broken/package.json", "{\"scripts\":"),
        ("odd/package.json", "{\"scripts\":[1]}"),
        ("bytes/target.txt", ""),
    ]);
    let root = dir.path();
    symlink(root, root.join("broken/loop")).unwrap();
    symlink(root.join("missing"), root.join("composer.json")).unwrap();
    fs::write(root.join("bytes/Makefile"), b"a\xff:\nb:\n").unwrap();
    fs::create_dir_all(root.join("large")).unwrap();
    let large = fs::File::create(root.join("large/Makefile")).unwrap();
    large.set_len(MAX_FILE_BYTES + 1).unwrap();
    // 書き手のいない名前付きパイプは、開くと待たされる。
    fs::create_dir_all(root.join("pipe/scripts")).unwrap();
    for name in ["pipe/Cargo.toml", "pipe/artisan", "pipe/scripts/a.sh"] {
        let made = std::process::Command::new("mkfifo")
            .args(["-m", "755"])
            .arg(root.join(name))
            .status()
            .unwrap();
        assert!(made.success());
    }
    // リンクの先のファイルは読む。
    fs::create_dir_all(root.join("linked")).unwrap();
    symlink(root.join("Makefile"), root.join("linked/Makefile")).unwrap();

    assert_eq!(
        commands(root),
        ["make ok", "make b (bytes)", "make ok (linked)"]
    );
}

#[test]
fn the_number_of_candidates_is_limited() {
    use std::fmt::Write as _;
    let mut makefile = String::new();
    for ix in 0..=MAX_PER_SOURCE {
        writeln!(makefile, "t{ix}:").unwrap();
    }
    let dir = project(&[("Makefile", &makefile)]);
    assert_eq!(found(dir.path()).len(), MAX_PER_SOURCE);
    for name in ["a", "b", "c"] {
        write(dir.path(), &format!("{name}/Makefile"), &makefile);
    }
    assert_eq!(found(dir.path()).len(), MAX_CANDIDATES);
}

#[test]
fn commands_starting_with_the_text_come_first() {
    let candidates: Vec<Candidate> = ["pnpm run dev", "npm run build", "npm run dev"]
        .map(|command| Candidate {
            name: String::new(),
            command: command.to_owned(),
            directory: String::new(),
            source: Source::ShellScripts,
        })
        .into();
    assert_eq!(matching(&candidates, "npm run "), [1, 2, 0]);
    assert_eq!(matching(&candidates, "DEV"), [0, 2]);
    assert_eq!(matching(&candidates, "dev npm"), [0, 2]);
    assert_eq!(matching(&candidates, "npm run dev --port"), [0; 0]);
    assert_eq!(matching(&candidates, ""), [0, 1, 2]);
}

/// 見つけたデバッグの構成の、言語・名前・作業ディレクトリ・欄の値。
fn debug(root: &Path) -> Vec<(String, String, String, String)> {
    detect(root, &ExcludedDirs::default())
        .debug
        .into_iter()
        .map(|found| {
            let values: Vec<_> = found
                .target
                .values
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect();
            (
                found.target.language,
                found.name,
                found.directory,
                values.join("; "),
            )
        })
        .collect()
}

fn owned(items: &[(&str, &str, &str, &str)]) -> Vec<(String, String, String, String)> {
    items
        .iter()
        .map(|(a, b, c, d)| {
            (
                (*a).to_owned(),
                (*b).to_owned(),
                (*c).to_owned(),
                (*d).to_owned(),
            )
        })
        .collect()
}

#[test]
fn cargo_targets_and_scripts_can_be_debugged() {
    let dir = project(&[
        ("Cargo.toml", "[package]\nname = \"app\"\n"),
        ("src/main.rs", ""),
        ("src/bin/tool.rs", ""),
        ("web/package.json", r#"{"scripts":{"dev":"vite"}}"#),
    ]);
    assert_eq!(
        debug(dir.path()),
        owned(&[
            ("rust", "app", "", "cargo-args=--bin app"),
            ("rust", "tool", "", "cargo-args=--bin tool"),
            ("rust", "cargo test", "", "build=test"),
            (
                "node",
                "dev (web)",
                "web",
                "command=npm run dev; mode=command"
            ),
            (
                "chrome",
                "Chrome localhost:5173 (web)",
                "web",
                "mode=launch; url=http://localhost:5173"
            ),
        ])
    );
}

#[test]
fn dart_programs_and_flutter_apps_can_be_debugged() {
    let flutter = "dependencies:\n  flutter:\n    sdk: flutter\n";
    let dir = project(&[
        ("pubspec.yaml", "name: tools\n"),
        ("bin/serve.dart", ""),
        ("bin/build.dart", ""),
        ("bin/README.md", ""),
        ("lib/main.dart", ""),
        ("apps/shop/pubspec.yaml", flutter),
        ("apps/shop/lib/main.dart", ""),
        ("packages/ui/pubspec.yaml", flutter),
        ("packages/ui/lib/ui.dart", ""),
        ("scripts/bin/loose.dart", ""),
    ]);
    assert_eq!(
        debug(dir.path()),
        owned(&[
            ("dart", "build", "", "program=bin/build.dart"),
            ("dart", "serve", "", "program=bin/serve.dart"),
            (
                "dart",
                "flutter run (apps/shop)",
                "apps/shop",
                "mode=flutter"
            ),
        ])
    );
}

#[test]
fn go_commands_can_be_debugged() {
    let main = "package main\n";
    let dir = project(&[
        ("go.mod", "module example.com/app\n"),
        ("app.go", main),
        ("cmd/tool/tool.go", main),
        ("cmd/internal/lib.go", "package internal\n"),
        ("lib/lib.go", "package lib\n"),
        ("lib/gen.go", "//go:build ignore\n\npackage main\n"),
        ("services/api/main.go", main),
        ("services/api/main_test.go", main),
    ]);
    assert_eq!(
        debug(dir.path()),
        owned(&[
            ("go", "go run", "", ""),
            ("go", "tool", "", "package=./cmd/tool"),
            ("go", "go run (services/api)", "services/api", ""),
        ])
    );
}

#[test]
fn csharp_programs_can_be_debugged() {
    let program = "<Project Sdk=\"Microsoft.NET.Sdk\"><OutputType>Exe</OutputType></Project>";
    let dir = project(&[
        ("tool.csproj", program),
        (
            "src/Api/Api.csproj",
            "<Project Sdk=\"Microsoft.NET.Sdk.Web\" />",
        ),
        (
            "src/Lib/Lib.csproj",
            "<Project Sdk=\"Microsoft.NET.Sdk\" />",
        ),
    ]);
    assert_eq!(
        debug(dir.path()),
        owned(&[
            ("csharp", "tool", "", "project=tool.csproj"),
            ("csharp", "Api (src/Api)", "src/Api", "project=Api.csproj"),
        ])
    );
}

#[test]
fn compose_volumes_with_php_become_path_mappings() {
    let compose = "\
services:
  app:
    volumes:
      - '.:/var/www/html'
      - ./mysql:/docker-entrypoint-initdb.d
      - ./packages/api/:/srv/api:ro
      - ../outside:/outside
  worker:
    volumes: ['.:/var/www/html']
";
    let dir = project(&[
        ("compose.yaml", compose),
        ("composer.json", "{}"),
        ("mysql/init.sql", ""),
        ("packages/api/public/index.php", ""),
    ]);
    // 見つけたパスと、Compose のファイルから決めたパスを比べる。
    let root = dir.path().canonicalize().unwrap();
    assert_eq!(
        debug(&root),
        owned(&[(
            "php",
            "Xdebug",
            "",
            "mappings=/var/www/html=.\n/srv/api=packages/api; mode=listen"
        )])
    );
    let other = project(&[("api/composer.json", "{}"), ("compose.yaml", compose)]);
    assert_eq!(
        debug(&other.path().canonicalize().unwrap()),
        owned(&[("php", "Xdebug (api)", "api", "mode=listen")])
    );
}
