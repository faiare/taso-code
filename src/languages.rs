//! ファイルの名前から、ハイライトする言語と字下げの幅を決める。

pub mod comments;
pub mod grammars;
#[cfg(test)]
mod tests;

use std::ffi::OsStr;
use std::path::Path;

/// ハイライトに使う言語の名前（gpui-component か [`grammars`] で登録した名前）。
/// 組み込んでいない言語は `"text"`。
///
/// 拡張子より先に名前で決める（`.env.local`・`Dockerfile.dev` の拡張子は、言語を表さない）。
pub fn language_for(path: &Path) -> &'static str {
    let lower = |part: Option<&OsStr>| part.and_then(OsStr::to_str).map(str::to_ascii_lowercase);
    let Some(name) = lower(path.file_name()) else {
        return "text";
    };
    if let Some(language) = language_for_name(&name) {
        return language;
    }
    match lower(path.extension()).as_deref() {
        Some("conf") if is_nginx(&name, path) => "nginx",
        Some(extension) => language_for_extension(extension),
        None => "text",
    }
}

fn language_for_name(name: &str) -> Option<&'static str> {
    let language = match name {
        ".envrc" | ".bashrc" | ".bash_profile" | ".bash_aliases" | ".profile" | ".zshrc"
        | ".zprofile" | ".zshenv" => "bash",
        ".env" => "dotenv",
        ".gitattributes" | "codeowners" => "gitattributes",
        ".editorconfig" | ".gitconfig" | ".gitmodules" | ".npmrc" => "ini",
        ".htaccess" => "properties",
        "dockerfile" | "containerfile" => "containerfile",
        "makefile" | "gnumakefile" => "make",
        "cargo.lock" | "poetry.lock" | "uv.lock" | "pipfile" => "toml",
        "composer.lock" | "package.resolved" | ".babelrc" | ".swcrc" => "json",
        // `.prettierrc` などは JSON でも YAML でも書ける（JSON は YAML としても読める）。
        ".prettierrc" | ".eslintrc" | ".stylelintrc" | ".clang-format" | ".clang-tidy"
        | "podfile.lock" | "pubspec.lock" => "yaml",
        // Laravel のコマンド。
        "artisan" => "php",
        _ if name.ends_with(".blade.php") => "blade",
        _ if name.starts_with(".env.") => "dotenv",
        _ if name.starts_with("dockerfile.") || name.starts_with("containerfile.") => {
            "containerfile"
        }
        _ if name.starts_with('.') && name.ends_with("ignore") => "gitignore",
        _ => return None,
    };
    Some(language)
}

fn language_for_extension(extension: &str) -> &'static str {
    match extension {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "vue" => "vue",
        "html" | "htm" | "xhtml" => "html",
        "css" | "scss" | "less" => "css",
        "php" | "phtml" => "php",
        "py" | "pyi" => "python",
        "go" => "go",
        "sh" | "bash" | "zsh" | "command" => "bash",
        "mk" => "make",
        "graphql" | "gql" => "graphql",
        "tf" | "tfvars" | "hcl" => "hcl",
        "dockerfile" => "containerfile",
        "json" | "jsonc" | "webmanifest" | "geojson" | "code-workspace" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "xml" | "plist" | "entitlements" | "storyboard" | "xib" | "svg" | "xsd" | "xsl"
        | "xslt" | "iml" | "csproj" | "props" | "targets" | "resx" | "xaml" | "config" => "xml",
        "ini" | "cfg" | "cnf" | "service" => "ini",
        "env" => "dotenv",
        // `.conf` の書式はまちまちなので、「# のコメントと、語と残り」として緩く読む。
        "properties" | "conf" => "properties",
        "md" | "markdown" | "mdx" => "markdown",
        "diff" | "patch" => "diff",
        _ => "text",
    }
}

/// `.conf` のうち、nginx の設定か。名前か、置いてあるディレクトリで見分ける。
fn is_nginx(name: &str, path: &Path) -> bool {
    name == "nginx.conf"
        || path.parent().is_some_and(|parent| {
            parent.components().any(|component| {
                ["nginx", "sites-available", "sites-enabled"]
                    .iter()
                    .any(|directory| component.as_os_str().eq_ignore_ascii_case(directory))
            })
        })
}

/// 新しく字下げするときの幅。
pub fn indent_width(language: &str) -> usize {
    match language {
        "rust" | "php" | "blade" | "python" | "go" | "make" | "nginx" => 4,
        _ => 2,
    }
}
