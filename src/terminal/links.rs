//! ターミナルの出力の中の、URL とパスを探す。
//!
//! 出力は信頼できない文字列なので、開くのは `http`・`https`・`mailto` の URL だけにし、パスは
//! 実在するものを見せるだけにする。

use std::ops::Range;
use std::path::Path;

use percent_encoding::percent_decode_str;

use crate::path_location::PathLocation;

/// 開いてよい URL の始まり。
const SCHEMES: [&str; 3] = ["https://", "http://", "mailto:"];
/// パスの始まり・終わりの候補の数の上限。組み合わせの数だけ、ディスクを確かめることになる。
const MAX_ENDS: usize = 8;

/// 出力の中の位置に書かれているもの。範囲は、渡した文字列の中の位置（バイト）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Written {
    Url(String, Range<usize>),
    /// パスかもしれないもの。長い順で、最初に実在したものを採る。
    Paths(Vec<(String, Range<usize>)>),
}

/// たどる先。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    Url(String),
    Path(PathLocation),
}

impl Link {
    /// コピーする文字列。
    pub fn text(&self) -> String {
        match self {
            Self::Url(url) => url.clone(),
            Self::Path(location) => location.path().display().to_string(),
        }
    }
}

/// `text`（折り返しをつないだ 1 行）の `at` に書かれているもの。
pub fn find(text: &str, at: usize) -> Option<Written> {
    if let Some(range) = url_at(text, at) {
        return Some(Written::Url(text[range.clone()].to_owned(), range));
    }
    let paths = paths_at(text, at);
    (!paths.is_empty()).then_some(Written::Paths(paths))
}

/// プログラムが付けたリンク（OSC 8）の `uri` の先。`range` は、リンクの付いた範囲。
/// 開かないスキームなら `None`。
pub fn hyperlink(uri: &str, range: Range<usize>) -> Option<Written> {
    if is_openable(uri) {
        return Some(Written::Url(uri.to_owned(), range));
    }
    let path = local_file(uri)?;
    Some(Written::Paths(vec![(path, range)]))
}

/// 開いてよい URL か。
fn is_openable(url: &str) -> bool {
    let clean = !url.contains(|c: char| c.is_whitespace() || c.is_control());
    clean && scheme_len(url).is_some_and(|len| has_destination(url, len))
}

/// `text` が開いてよい URL の始まりなら、その長さ。
fn scheme_len(text: &str) -> Option<usize> {
    SCHEMES.iter().map(|scheme| scheme.len()).find(|len| {
        text.get(..*len).is_some_and(|head| {
            SCHEMES
                .iter()
                .any(|scheme| head.eq_ignore_ascii_case(scheme))
        })
    })
}

/// スキーム（長さ `scheme`）の後に、ホストか宛先があるか。
fn has_destination(url: &str, scheme: usize) -> bool {
    let (scheme, rest) = url.split_at(scheme);
    if scheme.ends_with('/') {
        rest.starts_with(|c: char| c.is_alphanumeric() || c == '[')
    } else {
        rest.split_once('@')
            .is_some_and(|(user, host)| !user.is_empty() && !host.is_empty())
    }
}

/// このコンピューターの `file:` の URL なら、パス。
fn local_file(uri: &str) -> Option<String> {
    let scheme = "file://";
    if !uri.get(..scheme.len())?.eq_ignore_ascii_case(scheme) {
        return None;
    }
    let rest = &uri[scheme.len()..];
    let (host, path) = rest.split_at(rest.find('/')?);
    // `ls --hyperlink` などは、ホストの名前を入れる。ほかのコンピューターのパスは、ここにはない。
    let system = rustix::system::uname();
    let is_here = host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || system
            .nodename()
            .to_str()
            .is_ok_and(|name| host.eq_ignore_ascii_case(name));
    let path = percent_decode_str(path).decode_utf8().ok()?;
    (is_here && !path.contains('\0')).then(|| path.into_owned())
}

/// `at` にかかる URL の範囲。
fn url_at(text: &str, at: usize) -> Option<Range<usize>> {
    let mut from = 0;
    while let Some(start) = (from..=at.min(text.len()))
        .find(|start| text.is_char_boundary(*start) && scheme_len(&text[*start..]).is_some())
    {
        let end = start + url_len(&text[start..]);
        let in_word = text[..start].ends_with(|c: char| c.is_ascii_alphanumeric());
        if !in_word && is_openable(&text[start..end]) {
            if at < end {
                return Some(start..end);
            }
            from = end;
        } else {
            from = start + 1;
        }
    }
    None
}

/// `text` の先頭の URL の長さ。
///
/// 日本語の文に続けて書かれることが多いので、ASCII でない文字で終わりとみなす（URL の中では、
/// ふつうは `%` の形で書かれる）。文の区切りと、対になっていない閉じ括弧は含めない。
fn url_len(text: &str) -> usize {
    let is_part = |c: char| {
        c.is_ascii_graphic() && !matches!(c, '"' | '<' | '>' | '`' | '\\' | '^' | '{' | '|' | '}')
    };
    let mut url = &text[..text.find(|c| !is_part(c)).unwrap_or(text.len())];
    while let Some(last) = url.chars().next_back() {
        let unpaired = |open: char| url.matches(last).count() > url.matches(open).count();
        let trims = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' => true,
            ')' => unpaired('('),
            ']' => unpaired('['),
            _ => false,
        };
        if !trims {
            break;
        }
        url = &url[..url.len() - 1];
    }
    url.len()
}

/// `at` にかかる、パスかもしれない文字列。長い順。
fn paths_at(text: &str, at: usize) -> Vec<(String, Range<usize>)> {
    let mut found = Vec::new();
    let mut add = |range: Range<usize>| {
        let path = &text[range.clone()];
        // `.` や `/` だけのものは、どこにでも実在する。
        let names_something = path.contains(|c| !matches!(c, '.' | '/' | '~'));
        let shown = range.start..range.end + position_len(&text[range.end..]);
        if names_something && shown.contains(&at) {
            found.push((path.to_owned(), shown));
        }
    };
    // 空白を含むパスは、引用符で囲まれていれば分かる。
    for quote in ['"', '\'', '`'] {
        if let Some(start) = text[..at].rfind(quote).map(|ix| ix + 1)
            && let Some(len) = text[at..].find(quote)
        {
            add(start..at + len);
        }
    }

    let separates = |c: char| {
        c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '|')
    };
    let start = text[..at]
        .char_indices()
        .rfind(|(_, c)| separates(*c))
        .map_or(0, |(ix, c)| ix + c.len_utf8());
    let end = text[at..]
        .find(separates)
        .map_or(text.len(), |len| at + len);
    let (starts, ends) = word_ends(&text[start..end], at - start);
    let mut words: Vec<_> = starts
        .iter()
        .flat_map(|from| ends.iter().map(move |to| start + from..start + to))
        .filter(|range| range.start < range.end)
        .collect();
    words.sort_by_key(|range| std::cmp::Reverse(range.len()));
    words.into_iter().for_each(&mut add);
    found
}

/// 空白を含まない `word` の中で、`at` にかかるパスの始まりと終わりになりうる位置。`at` に近い順に
/// 上限まで選び、両端は必ず含める。
fn word_ends(word: &str, at: usize) -> (Vec<usize>, Vec<usize>) {
    let mut starts = vec![0];
    let mut ends = vec![word.len()];
    let mut previous: Option<char> = None;
    for (ix, c) in word.char_indices() {
        let after_delimiter = previous.is_some_and(is_delimiter);
        // 「main.rsを開く」のように、日本語の文に続けて書かれたもの。
        let script_changes = previous.is_some_and(|previous| previous.is_ascii() != c.is_ascii());
        if after_delimiter || script_changes {
            starts.push(ix);
        }
        if is_delimiter(c) || script_changes {
            ends.push(ix);
        }
        previous = Some(c);
    }
    // 文の終わりの「.」など。
    ends.push(word.trim_end_matches(['.', '!', '?']).len());

    starts.retain(|start| *start <= at);
    let far = starts.len().saturating_sub(MAX_ENDS);
    if far > 0 {
        starts.drain(1..=far);
    }
    // 「:行:列」の上も、パスの続きとして扱う。
    ends.retain(|end| end + position_len(&word[*end..]) > at);
    ends.sort_unstable();
    ends.dedup();
    if ends.len() > MAX_ENDS {
        ends.drain(MAX_ENDS - 1..ends.len() - 1);
    }
    (starts, ends)
}

/// パスの前後に付くことの多い文字。
fn is_delimiter(c: char) -> bool {
    matches!(
        c,
        '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '=' | ':' | '@'
    ) || matches!(
        c,
        '、' | '。'
            | '，'
            | '．'
            | '：'
            | '；'
            | '（'
            | '）'
            | '「'
            | '」'
            | '『'
            | '』'
            | '【'
            | '】'
    )
}

/// `text` の先頭にある `:行` か `:行:列` の長さ。なければ 0。
fn position_len(text: &str) -> usize {
    let number = |text: &str| {
        let digits = text.strip_prefix(':')?;
        let len = digits
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(digits.len());
        (len > 0).then_some(len + 1)
    };
    let line = number(text).unwrap_or(0);
    let column = if line > 0 {
        number(&text[line..]).unwrap_or(0)
    } else {
        0
    };
    line + column
}

/// `written` のパスを、`directory` から解決する。ディスクを見るので、バックグラウンドで呼ぶ。
pub fn locate(written: &str, directory: &Path, root: &Path) -> Option<PathLocation> {
    let path = match written.strip_prefix("~/") {
        Some(rest) => std::env::home_dir()?.join(rest),
        None => directory.join(written),
    };
    PathLocation::find(&path, root)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// `text` の `needle` の 1 文字目で見つかる URL。
    fn url(text: &str, needle: &str) -> Option<String> {
        match find(text, text.find(needle).unwrap()) {
            Some(Written::Url(url, range)) => {
                assert_eq!(&text[range], url);
                Some(url)
            }
            _ => None,
        }
    }

    /// `text` の `needle` の 1 文字目で見つかる、パスの候補。
    fn paths(text: &str, needle: &str) -> Vec<String> {
        match find(text, text.find(needle).unwrap()) {
            Some(Written::Paths(paths)) => paths.into_iter().map(|(path, _)| path).collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn finds_the_url_under_the_position() {
        let text = "see https://a.example/x?y=1#z and http://localhost:5173/ now";
        assert_eq!(url(text, "a.ex").unwrap(), "https://a.example/x?y=1#z");
        assert_eq!(url(text, "5173").unwrap(), "http://localhost:5173/");
        assert_eq!(url(text, "now"), None);
        assert_eq!(url(text, " and"), None);
        assert_eq!(
            url("HTTPS://EXAMPLE.COM", "EXAMPLE").unwrap(),
            "HTTPS://EXAMPLE.COM"
        );
        assert_eq!(
            url("to mailto:a@b.example.", "a@b").unwrap(),
            "mailto:a@b.example"
        );
    }

    #[test]
    fn urls_do_not_include_the_text_around_them() {
        for (text, expected) in [
            ("(https://a.example/b)", "https://a.example/b"),
            ("https://a.example/b_(c)", "https://a.example/b_(c)"),
            ("[x](https://a.example/b).", "https://a.example/b"),
            ("\"https://a.example\",", "https://a.example"),
            (
                "詳細はhttps://a.example/docsを参照",
                "https://a.example/docs",
            ),
            ("https://a.example/b。次", "https://a.example/b"),
            ("https://a.example/b...", "https://a.example/b"),
            ("http://[::1]:80/", "http://[::1]:80/"),
        ] {
            assert_eq!(url(text, "ttp").as_deref(), Some(expected), "{text}");
        }
    }

    #[test]
    fn other_schemes_are_not_urls() {
        for text in [
            "javascript:alert(1)",
            "ssh://a.example/ttp",
            "vscode://file/ttp",
            "https:// ttp",
            "xhttp://a.example",
        ] {
            assert_eq!(url(text, "t"), None, "{text}");
        }
        for uri in [
            "javascript:alert(1)",
            "ssh://a.example",
            "file:relative",
            "file://other.example/etc/hosts",
            "https://a.example/\u{7}",
            "https://",
            "",
        ] {
            assert_eq!(hyperlink(uri, 0..1), None, "{uri}");
        }
        assert_eq!(
            hyperlink("https://a.example", 2..5),
            Some(Written::Url("https://a.example".into(), 2..5))
        );
        for uri in ["file:///tmp/a%20b", "file://localhost/tmp/a%20b"] {
            assert_eq!(
                hyperlink(uri, 2..5),
                Some(Written::Paths(vec![("/tmp/a b".into(), 2..5)]))
            );
        }
    }

    #[test]
    fn paths_are_tried_from_the_longest() {
        assert_eq!(paths("open src/main.rs now", "main"), ["src/main.rs"]);
        assert_eq!(
            paths("error: src/main.rs:12:5", "main"),
            ["src/main.rs:12:5", "src/main.rs:12", "src/main.rs"]
        );
        for (text, expected) in [
            ("(src/a.rs)", "src/a.rs"),
            ("--file=src/a.rs", "src/a.rs"),
            ("src/a.rs.", "src/a.rs"),
            ("\"my dir/src/a.rs\"", "my dir/src/a.rs"),
            ("「src/a.rs」を開く", "src/a.rs"),
            ("src/a.rsを開く", "src/a.rs"),
            ("日本語/src/a.rs", "日本語/src/a.rs"),
            ("/abs/src/a.rs", "/abs/src/a.rs"),
            ("~/src/a.rs", "~/src/a.rs"),
        ] {
            let found = paths(text, "src");
            assert!(
                found.iter().any(|path| path == expected),
                "{text}: {found:?}"
            );
        }
        for text in ["a . b", "a .. b", "a / b", "a   b"] {
            let at = 2;
            assert_eq!(find(text, at), None, "{text}");
        }
    }

    #[test]
    fn the_line_and_column_belong_to_the_path() {
        let text = "at src/a.rs:12:5: oops";
        let Some(Written::Paths(found)) = find(text, text.find("12").unwrap()) else {
            panic!("no path");
        };
        let (_, range) = found.iter().find(|(path, _)| path == "src/a.rs").unwrap();
        assert_eq!(&text[range.clone()], "src/a.rs:12:5");
        assert!(!paths(text, ": oops").contains(&"src/a.rs".to_owned()));
    }

    #[test]
    fn words_with_many_delimiters_are_limited() {
        let text = "a:".repeat(1000);
        let Some(Written::Paths(found)) = find(&text, 1000) else {
            panic!("no path");
        };
        assert!(found.len() <= MAX_ENDS * MAX_ENDS, "{}", found.len());
    }

    #[test]
    fn relative_paths_start_from_the_working_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub/a.txt"), "").unwrap();
        let found = PathLocation::InTree(root.join("sub/a.txt"));
        assert_eq!(locate("a.txt", &root.join("sub"), &root), Some(found));
        assert_eq!(locate("a.txt", &root, &root), None);
    }
}
