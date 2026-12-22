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
