//! Laravel のプロジェクトの見分け方と、Laravel LSP に知らせるファイルの変更。

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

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

/// Blade のテンプレートか。
pub fn is_blade(path: &Path) -> bool {
    path.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.to_ascii_lowercase().ends_with(".blade.php"))
}

/// `path` の変更を、`app` のアプリの Laravel LSP に知らせるか。
///
/// 知らせるたびに、開いているファイルの診断をやり直す。集めた情報に関わらず、数も多い
/// ところは除く（`storage` には、Laravel LSP 自身も一時ファイルを書く）。
pub fn is_relevant(path: &Path, app: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(app) else {
        return false;
    };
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
    use std::path::Path;

    use super::{app_dir, is_blade, is_relevant};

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
