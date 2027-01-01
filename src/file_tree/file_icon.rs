//! ファイルの種類ごとのアイコン。
//!
//! ここで使うアイコンは、`crate::assets` に埋め込んだものに限る。

use std::path::Path;

use gpui_kit::assets::IconName;

use crate::languages;

pub fn directory_icon(expanded: bool) -> IconName {
    if expanded {
        IconName::FolderOpen
    } else {
        IconName::Folder
    }
}

/// ファイル名 `name` から決めたアイコン。分からなければ無地のファイル。
pub fn file_icon(name: &str) -> IconName {
    // 名前の形が多く、大文字と小文字で変わるものもあるので、判定を 1 か所に任せる。
    if languages::language_for(Path::new(name)) == "containerfile" {
        return IconName::FileCog;
    }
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
        "makefile" | "cmakelists.txt" | "justfile" | "procfile" | ".gitignore"
        | ".gitattributes" | ".gitmodules" | ".editorconfig" | ".npmrc" | ".nvmrc"
        | ".prettierrc" | ".eslintrc" | ".dockerignore" | ".env" => IconName::FileCog,
        "license" | "licence" | "readme" | "changelog" | "authors" | "notice" => IconName::FileText,
        _ if name.starts_with(".env.") => IconName::FileCog,
        _ => return None,
    };
    Some(icon)
}

/// 拡張子 `extension`（小文字）から決まるアイコン。
fn icon_for_extension(extension: &str) -> Option<IconName> {
    let icon = match extension {
        "rs" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" | "py" | "rb"
        | "rake" | "gemspec" | "go" | "java" | "kt" | "kts" | "swift" | "swiftinterface" | "c"
        | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" | "ipp" | "csx" | "m" | "mm" | "cs"
        | "php" | "vue" | "astro" | "svelte" | "html" | "htm" | "css" | "scss" | "sass"
        | "less" | "lua" | "dart" | "scala" | "ex" | "exs" | "erb" | "ejs" | "proto" | "zig"
        | "sql" | "wasm" | "wat" => IconName::FileCode,
        "json" | "jsonc" | "json5" => IconName::FileBraces,
        "toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "xml" | "plist" | "properties"
        | "dockerignore" | "containerignore" | "cmake" => IconName::FileCog,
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

#[cfg(test)]
mod tests {
    use super::{directory_icon, file_icon};

    /// `IconName` は比較できないので、アセットのパスで比べる。
    fn path(icon: gpui_kit::assets::IconName) -> String {
        icon.path().to_string()
    }

    #[test]
    fn directory_icon_follows_expansion() {
        assert_eq!(
            path(directory_icon(true)),
            path(gpui_kit::assets::IconName::FolderOpen)
        );
        assert_eq!(
            path(directory_icon(false)),
            path(gpui_kit::assets::IconName::Folder)
        );
    }

    #[test]
    fn file_icon_maps_names_and_extensions() {
        use gpui_kit::assets::IconName as I;
        let cases = [
            ("package-lock.json", I::FileLock),
            ("pnpm-lock.yaml", I::FileLock),
            ("Dockerfile", I::FileCog),
            ("Dockerfile.dev", I::FileCog),
            ("dev.Dockerfile", I::FileCog),
            ("Containerfile", I::FileCog),
            ("Dockerfile.php", I::FileCog),
            ("Dockerfile.dockerignore", I::FileCog),
            ("Dockerfile.md", I::FileText),
            ("dockerfile.py", I::FileCode),
            ("Makefile", I::FileCog),
            (".gitignore", I::FileCog),
            (".env", I::FileCog),
            (".env.local", I::FileCog),
            ("LICENSE", I::FileText),
            ("README", I::FileText),
            ("main.rs", I::FileCode),
            ("app.tsx", I::FileCode),
            ("a.py", I::FileCode),
            ("a.hxx", I::FileCode),
            ("a.csx", I::FileCode),
            ("a.sql", I::FileCode),
            ("page.astro", I::FileCode),
            ("Foundation.swiftinterface", I::FileCode),
            ("style.css", I::FileCode),
            ("data.json", I::FileBraces),
            ("Cargo.toml", I::FileCog),
            ("ci.yaml", I::FileCog),
            ("Cargo.lock", I::FileLock),
            ("run.sh", I::FileTerminal),
            ("notes.md", I::FileText),
            ("a.txt", I::FileText),
            ("logo.png", I::FileImage),
            ("icon.svg", I::FileImage),
            ("a.zip", I::FileArchive),
            ("a.tar.gz", I::FileArchive),
            ("t.csv", I::FileSpreadsheet),
            ("m.mp4", I::FileVideoCamera),
            ("s.mp3", I::FileMusic),
            ("f.woff2", I::FileType),
        ];
        for (name, expected) in cases {
            assert_eq!(path(file_icon(name)), path(expected), "{name}");
        }
    }

    #[test]
    fn file_icon_maps_the_build_schema_and_template_files() {
        use gpui_kit::assets::IconName;

        for name in ["a.erb", "a.ejs", "a.proto", "a.lua"] {
            assert_eq!(path(file_icon(name)), path(IconName::FileCode), "{name}");
        }
        for name in ["a.cmake", "CMakeLists.txt"] {
            assert_eq!(path(file_icon(name)), path(IconName::FileCog), "{name}");
        }
    }

    #[test]
    fn file_icon_is_case_insensitive() {
        assert_eq!(path(file_icon("MAIN.RS")), path(file_icon("main.rs")));
        assert_eq!(path(file_icon("DOCKERFILE")), path(file_icon("Dockerfile")));
        assert_ne!(
            path(file_icon("MAIN.RS")),
            path(gpui_kit::assets::IconName::File)
        );
    }

    #[test]
    fn file_icon_falls_back_to_plain_file() {
        for name in ["unknown.xyz", "noextension", ""] {
            assert_eq!(
                path(file_icon(name)),
                path(gpui_kit::assets::IconName::File),
                "{name}"
            );
        }
    }

    #[test]
    fn name_rules_win_over_extensions() {
        // `package-lock.json` は拡張子なら json だが、名前の規則でロックになる。
        assert_ne!(
            path(file_icon("package-lock.json")),
            path(file_icon("other.json"))
        );
    }

    /// 返しうるアイコンが埋め込まれていないと、描かれず空白になる。
    #[test]
    fn every_returned_icon_is_embedded_in_assets() {
        use gpui_kit::AssetSource as _;
        use gpui_kit::assets::IconName as I;

        let names = [
            "a.rs",
            "a.json",
            "a.toml",
            "a.lock",
            "a.sh",
            "a.md",
            "a.png",
            "a.zip",
            "a.csv",
            "a.mp4",
            "a.mp3",
            "a.woff2",
            "a.unknown",
            "Dockerfile",
            "LICENSE",
            "package-lock.json",
        ];
        let icons = names
            .into_iter()
            .map(file_icon)
            .chain([directory_icon(true), directory_icon(false)])
            .chain([I::ChevronRight, I::ChevronDown]);
        for icon in icons {
            let path = icon.path();
            assert!(
                matches!(crate::assets::Assets.load(&path), Ok(Some(_))),
                "アイコンが埋め込まれていない: {path}"
            );
        }
    }
}
