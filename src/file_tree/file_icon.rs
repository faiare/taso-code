//! ファイルの種類ごとのアイコン。
//!
//! ここで使うアイコンは、`crate::assets` に埋め込んだものに限る。

use std::path::Path;

use gpui_kit::assets::IconName;

pub fn directory_icon(expanded: bool) -> IconName {
    if expanded {
        IconName::FolderOpen
    } else {
        IconName::Folder
    }
}

/// ファイル名 `name` から決めたアイコン。分からなければ無地のファイル。
pub fn file_icon(name: &str) -> IconName {
    let lower = name.to_ascii_lowercase();
    if let Some(icon) = icon_for_name(&lower) {
        return icon;
    }
    Path::new(&lower)
        .extension()
        .and_then(|extension| icon_for_extension(extension.to_str()?))
        .unwrap_or(IconName::File)
}

/// 拡張子では決まらない、名前で決まるファイル。`name` は小文字にしたもの。
fn icon_for_name(name: &str) -> Option<IconName> {
    let icon = match name {
        "package-lock.json" | "pnpm-lock.yaml" | "bun.lockb" | "npm-shrinkwrap.json" => {
            IconName::FileLock
        }
        "dockerfile" | "makefile" | "justfile" | "procfile" | ".gitignore" | ".gitattributes"
        | ".gitmodules" | ".editorconfig" | ".npmrc" | ".nvmrc" | ".prettierrc" | ".eslintrc"
        | ".dockerignore" | ".env" => IconName::FileCog,
        "license" | "licence" | "readme" | "changelog" | "authors" | "notice" => IconName::FileText,
        _ if name.starts_with(".env.") => IconName::FileCog,
        _ => return None,
    };
    Some(icon)
}

/// 拡張子 `extension`（小文字）から決まるアイコン。
fn icon_for_extension(extension: &str) -> Option<IconName> {
    let icon = match extension {
        "rs" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" | "py" | "rb" | "go"
        | "java" | "kt" | "kts" | "swift" | "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "m"
        | "mm" | "cs" | "php" | "vue" | "svelte" | "html" | "htm" | "css" | "scss" | "sass"
        | "less" | "lua" | "dart" | "scala" | "ex" | "exs" | "zig" | "sql" | "wasm" | "wat" => {
            IconName::FileCode
        }
        "json" | "jsonc" | "json5" => IconName::FileBraces,
        "toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "xml" | "plist" | "properties" => {
            IconName::FileCog
        }
        "lock" => IconName::FileLock,
        "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" => IconName::FileTerminal,
        "md" | "mdx" | "markdown" | "txt" | "rst" | "adoc" | "org" | "pdf" => IconName::FileText,
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "ico" | "icns" | "bmp" | "avif"
        | "heic" | "tif" | "tiff" => IconName::FileImage,
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" | "jar" | "dmg" => {
            IconName::FileArchive
        }
        "csv" | "tsv" | "xls" | "xlsx" | "numbers" => IconName::FileSpreadsheet,
        "mp4" | "mov" | "webm" | "mkv" | "avi" | "m4v" => IconName::FileVideoCamera,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => IconName::FileMusic,
        "ttf" | "otf" | "woff" | "woff2" => IconName::FileType,
        _ => return None,
    };
    Some(icon)
}
