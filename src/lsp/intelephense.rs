//! Intelephense に渡す設定・スタブと、知らせるファイルの変更。
//!
//! OSS ではなく、規約が改変を禁じている。不具合は、Phpactor のようにパッチを当てず、
//! スタブと設定で避ける。規約は、サーバーが送る知らせを隠すことも禁じている
//! （`window/showMessage` は `LanguageServers` が利用者に見せる）。

use std::io;
use std::path::{Path, PathBuf};

use lsp_types::{FileChangeType, FileEvent};
use serde_json::{Value, json};

use super::{phpactor_stubs, uri};

const MODEL_STUB: &str = include_str!("stubs/intelephense_model.php");
/// Model のスタブのファイルの名前。
const MODEL_FILE: &str = "model.php";
/// プロジェクトごとのスタブを置くディレクトリの名前。
const PROJECTS: &str = "intelephense-projects";

/// 尋ねられたときに返す設定。`stubs` は、索引に足すスタブのディレクトリ。
///
/// PHP のバージョンは渡さない（渡さなければ最新として扱う。`composer.json` の下限に合わせると、
/// 実際に使える新しい構文や関数にもエラーを出す）。
pub fn settings(stubs: Option<&Path>) -> Value {
    json!({"intelephense": {
        "telemetry": {"enabled": false},
        "environment": {"includePaths": stubs.as_slice()},
        // 既定の値を置き換えるので、既定のものも書く。最後の 2 つは、Laravel Idea が生成する
        // 中身のないクラスと、Laravel がテンプレートから作る PHP。
        "files": {"exclude": [
            "**/.git/**",
            "**/.svn/**",
            "**/.hg/**",
            "**/CVS/**",
            "**/.DS_Store/**",
            "**/node_modules/**",
            "**/bower_components/**",
            "**/vendor/**/{Tests,tests}/**",
            "**/.history/**",
            "**/vendor/**/vendor/**",
            "**/_laravel_idea/**",
            "**/storage/framework/**",
        ]},
    }})
}

/// 索引などの置き場所（`initializationOptions`）。渡さないと、一時ディレクトリとホームに書く。
pub fn storage(dir: &Path) -> Value {
    let storage = dir.join("storage");
    json!({"storagePath": storage, "globalStoragePath": storage})
}

/// Laravel のアプリ（`app`）のスタブを `servers_dir` の下に書き、そのディレクトリを返す。
pub fn write_stubs(app: &Path, servers_dir: &Path) -> io::Result<PathBuf> {
    let app = app.canonicalize()?;
    let dir = servers_dir
        .join(PROJECTS)
        .join(phpactor_stubs::directory_name(&app));
    std::fs::create_dir_all(&dir)?;
    let aliases = phpactor_stubs::alias_stub(&phpactor_stubs::aliases(&app));
    phpactor_stubs::write_if_changed(&dir.join("aliases.php"), &aliases)?;
    phpactor_stubs::write_if_changed(&dir.join(MODEL_FILE), MODEL_STUB)?;
    Ok(dir)
}

/// `path` が Model のスタブか。本物のメソッドではないので、定義としては Phpactor の答えを
/// 優先する。
pub fn is_model_stub(path: &Path, servers_dir: &Path) -> bool {
    path.file_name().is_some_and(|name| name == MODEL_FILE)
        && path
            .parent()
            .and_then(Path::parent)
            .is_some_and(|dir| dir == servers_dir.join(PROJECTS))
}

/// `root` の下の `path` の変更を知らせる形にする。索引に関わらないものは `None`。
///
/// 自分では見張らないので、知らせないと、作ったクラスも見つからないままになる。
pub fn file_event(path: &Path, root: &Path) -> Option<FileEvent> {
    let relative = path.strip_prefix(root).ok()?;
    let ignored = relative
        .components()
        .any(|part| part.as_os_str() == ".git" || part.as_os_str() == "node_modules")
        || relative
            .ancestors()
            .any(|dir| dir.ends_with("storage/framework"));
    let is_dir = path.is_dir();
    let concerns_index = match path.extension() {
        Some(extension) => extension == "php" || is_dir,
        // 消えたものは、もう種類を調べられないので、ディレクトリだったかもしれないものを含める。
        None => is_dir || !path.exists(),
    };
    if ignored || !concerns_index {
        return None;
    }
    let change = if is_dir {
        FileChangeType::CREATED
    } else if path.exists() {
        FileChangeType::CHANGED
    } else {
        FileChangeType::DELETED
    };
    Some(FileEvent::new(uri::from_path(path)?, change))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use lsp_types::FileChangeType;
    use serde_json::json;

    use super::{file_event, is_model_stub, settings, storage, write_stubs};
    use crate::lsp::uri;

    #[test]
    fn settings_turn_telemetry_off_and_leave_the_php_version_to_the_server() {
        let without = settings(None);
        assert_eq!(without["intelephense"]["telemetry"]["enabled"], false);
        assert_eq!(
            without["intelephense"]["environment"]["includePaths"],
            json!([])
        );
        assert!(
            without["intelephense"]["environment"]
                .get("phpVersion")
                .is_none()
        );
        let excluded = without["intelephense"]["files"]["exclude"]
            .as_array()
            .unwrap();
        for pattern in ["**/node_modules/**", "**/.git/**", "**/_laravel_idea/**"] {
            assert!(excluded.contains(&pattern.into()), "{pattern}");
        }

        let with = settings(Some(Path::new("/stubs/a")));
        assert_eq!(
            with["intelephense"]["environment"],
            json!({"includePaths": ["/stubs/a"]})
        );
        assert_eq!(with["intelephense"]["telemetry"]["enabled"], false);
    }

    #[test]
    fn the_index_is_kept_under_the_installation() {
        assert_eq!(
            storage(Path::new("/servers/intelephense/1")),
            json!({
                "storagePath": "/servers/intelephense/1/storage",
                "globalStoragePath": "/servers/intelephense/1/storage"
            })
        );
    }

    #[test]
    fn stubs_of_each_app_are_written_in_their_own_directory() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let servers = base.join("servers");
        let app = |name: &str| {
            let app = base.join(name);
            fs::create_dir_all(app.join("config")).unwrap();
            fs::write(
                app.join("config/app.php"),
                "<?php\nreturn [\n    'aliases' => [\n        'DB' => Illuminate\\Support\\Facades\\DB::class,\n    ],\n];\n",
            )
            .unwrap();
            app
        };
        let first = write_stubs(&app("first"), &servers).unwrap();
        let second = write_stubs(&app("second"), &servers).unwrap();

        assert_ne!(first, second);
        assert_eq!(write_stubs(&base.join("first"), &servers).unwrap(), first);
        assert_eq!(
            first.parent().unwrap(),
            servers.join("intelephense-projects")
        );
        let aliases = fs::read_to_string(first.join("aliases.php")).unwrap();
        assert!(
            aliases.contains("class DB extends \\Illuminate\\Support\\Facades\\DB {}"),
            "{aliases}"
        );
        assert!(is_model_stub(&first.join("model.php"), &servers));
        assert!(
            fs::read_to_string(first.join("model.php"))
                .unwrap()
                .contains("abstract class Model")
        );
        // 別名は本物のクラスを指す継承なので、定義の答えとして退けない。
        assert!(!is_model_stub(&first.join("aliases.php"), &servers));
    }

    #[test]
    fn only_the_model_stub_under_the_servers_directory_is_a_stub() {
        let servers = Path::new("/data/servers");
        assert!(is_model_stub(
            Path::new("/data/servers/intelephense-projects/abc/model.php"),
            servers
        ));
        for real in [
            "/project/app/Models/model.php",
            "/data/servers/intelephense-projects/model.php",
            "/data/servers/intelephense-projects/abc/deeper/model.php",
            "/data/servers/intelephense-projects/abc/Model.php.bak",
            "/data/servers/other/abc/model.php",
            "/elsewhere/intelephense-projects/abc/model.php",
        ] {
            assert!(!is_model_stub(Path::new(real), servers), "{real}");
        }
    }

    /// `root` の下に、`files` を置いたプロジェクト。
    fn project(files: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("project");
        fs::create_dir_all(&root).unwrap();
        for file in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        (dir, root)
    }

    #[test]
    fn a_change_is_told_as_created_directory_changed_file_or_deleted() {
        let (_dir, root) = project(&["app/User.php", "vendor/a/b/C.php"]);
        for (path, kind) in [
            ("app/User.php", FileChangeType::CHANGED),
            ("vendor/a/b/C.php", FileChangeType::CHANGED),
            ("app", FileChangeType::CREATED),
            ("app/Gone.php", FileChangeType::DELETED),
            // 消えたものは、ディレクトリだったかを調べられない。
            ("app/Removed", FileChangeType::DELETED),
        ] {
            let event = file_event(&root.join(path), &root).expect(path);
            assert_eq!(event.typ, kind, "{path}");
            assert_eq!(
                event.uri,
                uri::from_path(&root.join(path)).unwrap(),
                "{path}"
            );
        }
    }

    #[test]
    fn changes_that_cannot_matter_to_the_index_are_not_told() {
        let files = [
            ".git/hooks/a.php",
            "node_modules/a/b.php",
            "front/node_modules/a.php",
            "storage/framework/views/a.php",
            "backend/storage/framework/views/a.php",
            "public/app.js",
            "composer.lock",
        ];
        let (dir, root) = project(&files);
        for path in files {
            assert!(file_event(&root.join(path), &root).is_none(), "{path}");
        }
        let outside = dir.path().canonicalize().unwrap().join("outside.php");
        assert!(file_event(&outside, &root).is_none());
    }

    #[test]
    fn existing_files_without_an_extension_that_are_not_php_are_not_told() {
        let files = [".env", "LICENSE", ".gitignore", "Dockerfile"];
        let (_dir, root) = project(&files);
        let told: Vec<_> = files
            .iter()
            .filter(|path| file_event(&root.join(path), &root).is_some())
            .collect();
        assert!(told.is_empty(), "{told:?}");
    }
}
