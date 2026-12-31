//! Laravel のプロジェクトの見分け方と、Laravel LSP に知らせるファイルの変更。

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::languages;

/// `file` から `root` までさかのぼり、最初に見つかった Laravel のアプリのディレクトリ。
///
/// `artisan` は Laravel LSP が起動の条件にしている。ほかのツールにも同じ名前のものが
/// ありうるので、`composer.json` が Laravel を求めているかも確かめる。
pub fn app_dir(file: &Path, root: &Path) -> Option<PathBuf> {
    file.parent()?
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .find(|dir| dir.join("artisan").is_file() && requires_laravel(dir))
        .map(Path::to_path_buf)
}

fn requires_laravel(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("composer.json"))
        .ok()
        .and_then(|manifest| serde_json::from_str::<Value>(&manifest).ok())
        .is_some_and(|manifest| manifest["require"]["laravel/framework"].is_string())
}

/// Laravel LSP がアプリの情報を集めるときに使う、PHP のコマンド。`php` は手元の PHP。
///
/// 任せると、起動したときに 1 度だけ選び、Sail のコンテナが止まっていても Sail を使い続ける。
/// コンテナの状態を先に尋ねると、眠っている Docker の実行環境を起こすことがあるので、手元の PHP を
/// 先に使い、アプリを起動できなかったときだけ Sail を試す。
pub fn php_command(php: &Path) -> [String; 5] {
    [
        "/bin/sh".to_owned(),
        "-c".to_owned(),
        COLLECT.to_owned(),
        "sh".to_owned(),
        php.to_string_lossy().into_owned(),
    ]
}

/// 引数は、手元の PHP と、PHP に渡すもの。アプリのディレクトリで動く。失敗した PHP の書いたものが
/// Sail の答えに混ざらないよう、終わってから出す。
const COLLECT: &str = "php=$1; shift; \
    out=$(\"$php\" \"$@\") && { printf '%s\\n' \"$out\"; exit; }; s=$?; \
    [ -x vendor/bin/sail ] || exit \"$s\"; \
    exec ./vendor/bin/sail php \"$@\"";

/// Blade のテンプレートか。
pub fn is_blade(path: &Path) -> bool {
    languages::language_for(path) == "blade"
}

/// `path` の変更を、`app` のアプリの Laravel LSP に知らせるか。
///
/// 知らせるたびに、開いているファイルの診断をやり直す。集めた情報に関わらず、数も多い
/// ところは除く（`storage` には、Laravel LSP 自身も一時ファイルを書く）。
pub fn is_relevant(path: &Path, app: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(app) else {
        return false;
    };
    // アプリを起動するたびに書かれうる。知らせると、起動できないアプリを試し直し続けかねない。
    if relative.starts_with("bootstrap/cache") {
        return false;
    }
    match relative.components().next() {
        Some(Component::Normal(first)) => !["storage", "vendor", "node_modules", ".git"]
            .iter()
            .any(|excluded| first == OsStr::new(excluded)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;
    use std::process::{Command, Output};

    use super::{app_dir, is_blade, is_relevant, php_command};

    const LARAVEL: &str = r#"{"require":{"laravel/framework":"^12.0"}}"#;

    /// `dir` に `artisan` と、中身が `composer` の `composer.json` を置く。
    fn place(dir: &Path, artisan: bool, composer: Option<&str>) {
        fs::create_dir_all(dir).unwrap();
        if artisan {
            fs::write(dir.join("artisan"), "#!/usr/bin/env php\n").unwrap();
        }
        if let Some(composer) = composer {
            fs::write(dir.join("composer.json"), composer).unwrap();
        }
    }

    fn write_script(path: &Path, body: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// `app` の情報を、`php` が手元の PHP のときに集める。
    fn collect(app: &Path, php: &Path) -> Output {
        let command = php_command(php);
        Command::new(&command[0])
            .args(&command[1..])
            .args(["-d", "error_reporting=E_ALL & ~(E_WARNING)", "a b.php"])
            .current_dir(app)
            .output()
            .unwrap()
    }

    #[test]
    fn sail_is_tried_only_when_the_local_php_cannot_start_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path();
        // 名前に空白があってもよい。
        let php = app.join("local php");
        let sail = app.join("vendor/bin/sail");
        write_script(&sail, "touch used; echo \"sail:$1:$4\"");

        write_script(&php, "echo \"local:$3\"");
        let output = collect(app, &php);
        assert_eq!(output.stdout, b"local:a b.php\n");
        assert!(output.status.success());
        assert!(!app.join("used").exists());

        // 失敗した PHP の書いたものは、答えに混ざらない。
        write_script(&php, "echo broken; exit 3");
        let output = collect(app, &php);
        assert_eq!(output.stdout, b"sail:php:a b.php\n");
        assert!(output.status.success());

        fs::remove_file(&sail).unwrap();
        let output = collect(app, &php);
        assert_eq!(output.stdout, b"");
        assert_eq!(output.status.code(), Some(3));
    }

    #[test]
    fn an_app_needs_both_artisan_and_a_requirement_of_the_framework() {
        let cases = [
            (true, Some(LARAVEL), true),
            (false, Some(LARAVEL), false),
            (true, None, false),
            (true, Some("not json"), false),
            (true, Some(r#"{"require":{"php":"^8.3"}}"#), false),
            // パッケージの開発では `require-dev` に書くが、アプリではない。
            (
                true,
                Some(r#"{"require-dev":{"laravel/framework":"^12.0"}}"#),
                false,
            ),
        ];
        for (artisan, composer, expected) in cases {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            place(root, artisan, composer);
            assert_eq!(
                app_dir(&root.join("routes/web.php"), root).is_some(),
                expected,
                "artisan: {artisan}, composer.json: {composer:?}"
            );
        }
    }

    #[test]
    fn the_nearest_app_is_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        place(root, true, Some(LARAVEL));
        let nested = root.join("apps/admin");
        place(&nested, true, Some(LARAVEL));
        // Laravel でない `composer.json` のディレクトリは、通り過ぎる。
        let package = root.join("packages/tool");
        place(&package, true, Some(r#"{"require":{}}"#));

        assert_eq!(app_dir(&nested.join("app/User.php"), root), Some(nested));
        assert_eq!(
            app_dir(&package.join("src/Tool.php"), root),
            Some(root.to_path_buf())
        );
    }

    #[test]
    fn nothing_above_the_project_root_is_looked_at() {
        let dir = tempfile::tempdir().unwrap();
        place(dir.path(), true, Some(LARAVEL));
        let root = dir.path().join("public");
        fs::create_dir_all(&root).unwrap();

        assert_eq!(app_dir(&root.join("index.php"), &root), None);
    }

    #[test]
    fn blade_templates_are_recognized_by_their_name() {
        assert!(is_blade(Path::new("resources/views/home.blade.php")));
        assert!(is_blade(Path::new("Mail.Blade.PHP")));
        assert!(!is_blade(Path::new("app/User.php")));
        assert!(!is_blade(Path::new("blade.php")));
        assert!(!is_blade(Path::new("views.blade.php/User.php")));
    }

    #[test]
    fn changes_to_the_sources_of_the_app_are_relevant() {
        let app = Path::new("/project/backend");
        for path in [
            ".env",
            "composer.json",
            "routes/web.php",
            "resources/views/home.blade.php",
            "config/app.php",
            "bootstrap/app.php",
            "app/Models/storage.php",
            "resources/vendor/mail/header.blade.php",
        ] {
            assert!(is_relevant(&app.join(path), app), "{path}");
        }
    }

    #[test]
    fn generated_files_dependencies_and_files_outside_the_app_are_not_relevant() {
        let app = Path::new("/project/backend");
        for path in [
            "storage/framework/views/abc.php",
            "bootstrap/cache/services.php",
            "vendor/autoload.php",
            "node_modules/vite/index.js",
            ".git/HEAD",
        ] {
            assert!(!is_relevant(&app.join(path), app), "{path}");
        }
        assert!(!is_relevant(app, app));
        assert!(!is_relevant(Path::new("/project/frontend/.env"), app));
        assert!(!is_relevant(
            Path::new("/project/backend-old/routes/web.php"),
            app
        ));
    }
}
