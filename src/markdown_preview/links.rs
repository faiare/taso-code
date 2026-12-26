//! プレビューのリンクと画像の行き先。文書に書かれた文字列は信用せず、開いてよいものだけを選ぶ。

use std::collections::HashMap;
use std::io;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};

use markdown::mdast::Node;
use markdown::{Constructs, ParseOptions};
use percent_encoding::percent_decode_str;

use crate::localization::tr;

/// リンクや画像の行き先。
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// `http(s)` の URL。
    Web(String),
    /// 同じ文書の見出し（`#` の後）。
    Anchor(String),
    /// 文書からの相対パスと、その中の見出し。
    Relative {
        path: String,
        anchor: Option<String>,
    },
    /// ほかのスキーム（`file:`・`javascript:` など）や絶対パス。
    Unsupported,
}

impl Target {
    pub fn of(url: &str) -> Self {
        let url = url.trim();
        if let Some(scheme) = scheme(url) {
            return if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
                Self::Web(url.to_owned())
            } else {
                Self::Unsupported
            };
        }
        let (path, anchor) = match url.split_once('#') {
            Some((path, anchor)) => (path, Some(decode(anchor))),
            None => (url, None),
        };
        let path = decode(path.split('?').next().unwrap_or_default());
        match (path.is_empty(), anchor) {
            (true, Some(anchor)) => Self::Anchor(anchor),
            (true, None) => Self::Unsupported,
            // `//host/path` もここで除く。
            (false, _) if path.starts_with(['/', '\\']) => Self::Unsupported,
            (false, anchor) => Self::Relative { path, anchor },
        }
    }
}

fn scheme(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once(':')?;
    let mut chars = scheme.chars();
    (chars.next()?.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
    .then_some(scheme)
}

fn decode(text: &str) -> String {
    percent_decode_str(text).decode_utf8_lossy().into_owned()
}

/// `document` に書かれた相対パス `relative` の指すパス。ファイルがあるかは確かめない。
pub fn join(document: &Path, relative: &str) -> PathBuf {
    let mut path = document.parent().unwrap_or(document).to_path_buf();
    for component in Path::new(relative).components() {
        match component {
            Component::ParentDir => {
                path.pop();
            }
            Component::Normal(name) => path.push(name),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    path
}

#[derive(Debug)]
pub enum ResolveError {
    Io(io::Error),
    /// プロジェクトか、単体で開いた文書のディレクトリの外にある（シンボリックリンクの先も含む）。
    Outside,
    /// ディレクトリや、名前付きパイプなど。
    NotFile,
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) if error.kind() == io::ErrorKind::NotFound => f.write_str(tr!(
                "ファイルが見つかりません",
                "File not found",
                "파일을 찾을 수 없습니다"
            )),
            Self::Io(error) => write!(f, "{error}"),
            Self::Outside => f.write_str(tr!(
                "プロジェクト（単体で開いた文書では、そのディレクトリ）の外のファイルは開きません",
                "Files outside the project (or, for a document opened on its own, outside its \
                 directory) are not opened",
                "프로젝트(단독으로 연 문서는 해당 디렉터리) 밖의 파일은 열지 않습니다"
            )),
            Self::NotFile => f.write_str(tr!(
                "ファイルではありません",
                "This is not a file",
                "파일이 아닙니다"
            )),
        }
    }
}

/// `path` が、`root` の中にあるファイルか確かめる。返すパスは、同じファイルを 2 つのタブで
/// 開かないよう、大文字・小文字とシンボリックリンクを実際のものに揃える。
pub fn resolve(root: &Path, path: &Path) -> Result<PathBuf, ResolveError> {
    let real_root = root.canonicalize().map_err(ResolveError::Io)?;
    let real = path.canonicalize().map_err(ResolveError::Io)?;
    let inside = real
        .strip_prefix(&real_root)
        .map_err(|_| ResolveError::Outside)?;
    if !real.metadata().map_err(ResolveError::Io)?.is_file() {
        return Err(ResolveError::NotFile);
    }
    Ok(root.join(inside))
}

/// 部品と同じ規則で `source` を解析する。
pub fn parse(source: &str) -> Option<Node> {
    let options = ParseOptions {
        // 部品の解析に合わせる。
        constructs: Constructs {
            frontmatter: true,
            math_text: true,
            math_flow: true,
            ..Constructs::gfm()
        },
        ..ParseOptions::gfm()
    };
    // この版のパーサーは、入力によっては panic する（wooorm/markdown-rs#275）。
    catch_unwind(AssertUnwindSafe(|| markdown::to_mdast(source, &options)))
        .ok()?
        .ok()
}

/// `source` の見出しのうち、`anchor` の指すものの範囲（バイト）。名前は GitHub と同じ規則で付ける。
pub fn heading_range(source: &str, anchor: &str) -> Option<Range<usize>> {
    let tree = parse(source)?;
    let mut headings = Vec::new();
    collect_headings(&tree, &mut headings);
    let wanted = anchor.to_lowercase();
    // 付けた名前と、それに次に付ける番号。
    let mut names: HashMap<String, usize> = HashMap::new();
    for (text, range) in headings {
        let base = slug(&text);
        // 同じ名前の見出しには、2 つ目から番号が付く。
        let mut name = base.clone();
        let mut number = names.get(&base).copied().unwrap_or_default();
        while names.contains_key(&name) {
            number += 1;
            name = format!("{base}-{number}");
        }
        if name == wanted {
            return Some(range);
        }
        names.insert(base, number);
        names.entry(name).or_default();
    }
    None
}

fn collect_headings(node: &Node, headings: &mut Vec<(String, Range<usize>)>) {
    if let Node::Heading(heading) = node {
        if let Some(position) = &heading.position {
            let mut text = String::new();
            collect_text(node, &mut text);
            headings.push((text, position.start.offset..position.end.offset));
        }
        return;
    }
    for child in node.children().into_iter().flatten() {
        collect_headings(child, headings);
    }
}

fn collect_text(node: &Node, text: &mut String) {
    match node {
        Node::Text(node) => text.push_str(&node.value),
        Node::InlineCode(node) => text.push_str(&node.value),
        Node::InlineMath(node) => text.push_str(&node.value),
        _ => {
            for child in node.children().into_iter().flatten() {
                collect_text(child, text);
            }
        }
    }
}

fn slug(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            _ => c.is_alphanumeric().then_some(c),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{ResolveError, Target, heading_range, join, resolve};

    fn relative(path: &str, anchor: Option<&str>) -> Target {
        Target::Relative {
            path: path.to_owned(),
            anchor: anchor.map(str::to_owned),
        }
    }

    #[test]
    fn only_web_urls_anchors_and_relative_paths_are_supported() {
        for url in ["https://example.com/a?b#c", "HTTP://example.com"] {
            assert_eq!(Target::of(url), Target::Web(url.to_owned()));
        }
        assert_eq!(
            Target::of("#%E4%BD%BF%E3%81%84%E6%96%B9"),
            Target::Anchor("使い方".to_owned())
        );
        assert_eq!(
            Target::of("docs/a%20b.md?x=1#top"),
            relative("docs/a b.md", Some("top"))
        );
        assert_eq!(Target::of("../a.md"), relative("../a.md", None));
        for url in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            " JavaScript:alert(1)",
            "data:image/png;base64,AAAA",
            "mailto:a@example.com",
            "vscode://file/a",
            "//example.com/a.png",
            "/etc/passwd",
            "%2Fetc/passwd",
            "",
            "?a",
        ] {
            assert_eq!(Target::of(url), Target::Unsupported, "{url}");
        }
    }

    #[test]
    fn relative_paths_start_from_the_directory_of_the_document() {
        let document = Path::new("/project/docs/guide.md");
        assert_eq!(join(document, "./a.md"), Path::new("/project/docs/a.md"));
        assert_eq!(join(document, "../b.md"), Path::new("/project/b.md"));
    }

    #[test]
    fn only_files_inside_the_project_are_resolved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("a.md"), "").unwrap();
        fs::write(dir.path().join("secret.md"), "").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret.md"), root.join("link.md")).unwrap();

        assert_eq!(
            resolve(&root, &root.join("a.md")).unwrap(),
            root.join("a.md")
        );
        for outside in ["../secret.md", "link.md"] {
            assert!(
                matches!(
                    resolve(&root, &root.join(outside)),
                    Err(ResolveError::Outside)
                ),
                "{outside}"
            );
        }
        assert!(matches!(
            resolve(&root, &root.join("docs")),
            Err(ResolveError::NotFile)
        ));
        assert!(matches!(
            resolve(&root, &root.join("missing.md")),
            Err(ResolveError::Io(_))
        ));
    }

    #[test]
    fn headings_are_found_by_the_names_github_gives_them() {
        let source = "---\ntitle: x\n---\n\n# Hello, *World*!\n\n## 使い方\n\ntext\n\n\
                      ```\n# not a heading\n```\n\n## 使い方\n\n> ### `code` & more\n";
        let line = |anchor: &str| heading_range(source, anchor).map(|range| &source[range]);
        assert_eq!(line("hello-world"), Some("# Hello, *World*!"));
        assert_eq!(line("Hello-World"), Some("# Hello, *World*!"));
        assert_eq!(line("code--more"), Some("### `code` & more"));
        assert_eq!(line("not-a-heading"), None);
        let start = |anchor: &str| heading_range(source, anchor).map(|range| range.start);
        assert_eq!(start("使い方"), source.find("## 使い方"));
        assert_eq!(start("使い方-1"), source.rfind("## 使い方"));
    }
}
