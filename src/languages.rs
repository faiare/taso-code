//! ファイルの名前から、ハイライトする言語と字下げの幅を決める。

pub mod comments;
pub mod grammars;
#[cfg(test)]
pub mod tests;

use std::ffi::OsStr;
use std::path::Path;

/// ハイライトしない言語の名前。
pub const PLAIN_TEXT: &str = "text";

/// ハイライトに使う言語の名前（gpui-component か [`grammars`] で登録した名前）。
/// 組み込んでいない言語は `"text"`。
///
/// 拡張子より先に名前で決める（`.env.local`・`Dockerfile.dev` の拡張子は、言語を表さない）。
pub fn language_for(path: &Path) -> &'static str {
    let lower = |part: Option<&OsStr>| part.and_then(OsStr::to_str).map(str::to_ascii_lowercase);
    let Some(name) = lower(path.file_name()) else {
        return "text";
    };
    if is_containerfile(path) {
        return "containerfile";
    }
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
        "makefile" | "gnumakefile" => "make",
        "cmakelists.txt" => "cmake",
        ".luacheckrc" => "lua",
        "cargo.lock" | "poetry.lock" | "uv.lock" | "pipfile" => "toml",
        "gemfile" | "rakefile" | "guardfile" | "capfile" | "vagrantfile" | "podfile"
        | "fastfile" | "appfile" | "brewfile" | "dangerfile" | ".irbrc" | ".pryrc" => "ruby",
        "composer.lock" | "package.resolved" | ".babelrc" | ".swcrc" => "json",
        // `.prettierrc` などは JSON でも YAML でも書ける（JSON は YAML としても読める）。
        ".prettierrc" | ".eslintrc" | ".stylelintrc" | ".clang-format" | ".clang-tidy"
        | ".clangd" | "podfile.lock" | "pubspec.lock" => "yaml",
        // Laravel のコマンド。
        "artisan" => "php",
        _ if name.ends_with(".blade.php") => "blade",
        _ if name.starts_with(".env.") => "dotenv",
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
        "astro" => "astro",
        "svelte" => "svelte",
        "html" | "htm" | "xhtml" => "html",
        "css" | "scss" | "less" => "css",
        "php" | "phtml" => "php",
        "py" | "pyi" => "python",
        "rb" | "rake" | "gemspec" | "podspec" | "ru" | "rbi" | "jbuilder" => "ruby",
        "erb" | "rhtml" => "erb",
        "ejs" => "ejs",
        "lua" | "rockspec" => "lua",
        "proto" => "proto",
        "cmake" => "cmake",
        "go" => "go",
        // `.h` は C のヘッダーとして読む。
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "ipp" => "cpp",
        "cs" | "csx" => "csharp",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        // `.swiftinterface` は、コンパイラの書き出すモジュールの宣言。Swift の構文で書かれている。
        "swift" | "swiftinterface" => "swift",
        "dart" => "dart",
        "sql" => "sql",
        "sh" | "bash" | "zsh" | "command" => "bash",
        "mk" => "make",
        "graphql" | "graphqls" | "gql" => "graphql",
        "tf" | "tfvars" | "hcl" => "hcl",
        // `Dockerfile` ごとの除外（`Dockerfile.dockerignore`・`dev.Dockerfile.dockerignore`）。
        "dockerignore" | "containerignore" => "gitignore",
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

/// 慣例の名前の Dockerfile か（`Dockerfile`・`Dockerfile.dev`・`Dockerfile-dev`・`dev.Dockerfile` と、
/// `Containerfile` の同じ形）。大文字と小文字は区別しない。
///
/// `Dockerfile.php` は PHP のイメージの、`dockerfile.py` は Dockerfile を扱うコードの名前なので、
/// コードの拡張子が付くものだけは、`Dockerfile` と書いてあるかで見分ける。
fn is_containerfile(path: &Path) -> bool {
    /// 後に付いていれば、Dockerfile についての文書やデータとみなす拡張子。
    const OTHER_KINDS: [&str; 24] = [
        "md", "markdown", "mdx", "txt", "rst", "adoc", "html", "htm", "pdf", "json", "jsonc",
        "yaml", "yml", "toml", "xml", "csv", "log", "diff", "patch", "sh", "png", "svg", "zip",
        "gz",
    ];
    const CODE: [&str; 26] = [
        "rs", "ts", "mts", "cts", "tsx", "js", "mjs", "cjs", "jsx", "vue", "astro", "svelte",
        "php", "py", "pyi", "go", "c", "h", "cpp", "rb", "java", "kt", "cs", "swift", "dart",
        "sql",
    ];
    let Some(name) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    let extension = lower.rsplit_once('.').map(|(_, extension)| extension);
    if matches!(extension, Some("dockerfile" | "containerfile")) {
        return true;
    }
    ["Dockerfile", "Containerfile"].into_iter().any(|base| {
        let Some(rest) = lower.strip_prefix(&base.to_ascii_lowercase()) else {
            return false;
        };
        match (rest.chars().next(), extension) {
            (None, _) => true,
            // `dockerfile-parser.js` などを巻き込まない。
            (Some('-' | '_'), extension) => extension.is_none(),
            (Some('.'), Some("dockerignore" | "containerignore")) => false,
            (Some('.'), Some(extension)) if CODE.contains(&extension) => name.starts_with(base),
            (Some('.'), Some(extension)) => !OTHER_KINDS.contains(&extension),
            _ => false,
        }
    })
}

/// コンパイラの書き出した、Swift のモジュールの宣言（`.swiftinterface`）か。
pub fn is_swift_interface(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("swiftinterface"))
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
        "rust" | "c" | "cpp" | "csharp" | "java" | "kotlin" | "swift" | "php" | "blade"
        | "python" | "go" | "make" | "nginx" => 4,
        _ => 2,
    }
}
