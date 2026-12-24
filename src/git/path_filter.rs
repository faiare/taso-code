//! 検索の対象を絞る規則（`*.rs, !*.test.ts, src/` など）を読み、`git` の pathspec にする。

use std::collections::BTreeSet;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use icu_normalizer::DecomposingNormalizerBorrowed;

use super::compose;
use crate::exclusions::ExcludedDirs;
use crate::localization::{tr, tr_format};

/// 対象にするものと、除くもの。対象が空なら、除くもののほかのすべてを対象にする。
///
/// 規則はカンマで区切り、`!` で始めれば除く。`/` を含まなければ名前だけで、含めばプロジェクトからの
/// パスで照らす。`/` で終われば、そのディレクトリの中を指す。`*`・`**`・`?` のほかは文字どおりに
/// 読み、`\` を前に付ければこれらも文字どおりになる。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathFilter {
    include: Vec<Pattern>,
    exclude: Vec<Pattern>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Pattern {
    /// `text` を、`*` などを含む形として読ませるか。
    glob: bool,
    text: String,
    /// プロジェクトから続く、`*` などを含まないディレクトリかファイルの名前。
    leading: Vec<String>,
}

/// 規則の 1 文字。
#[derive(Clone, Copy)]
struct Letter {
    ch: char,
    /// `\` が前に付いていて、特別な意味を持たない。
    escaped: bool,
}

impl Letter {
    fn is(self, ch: char) -> bool {
        self.ch == ch && !self.escaped
    }

    fn is_wildcard(self) -> bool {
        self.is('*') || self.is('?')
    }
}

impl PathFilter {
    /// 正しくなければ、理由を返す。
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut filter = Self::default();
        let letters = letters(text)?;
        for rule in letters.split(|letter| letter.is(',')) {
            let rule = trim(rule);
            match rule {
                [] => {}
                [first, rest @ ..] if first.is('!') => {
                    let rest = trim(rest);
                    if rest.is_empty() {
                        return Err(tr!(
                            "! の後に、除くものがありません",
                            "There is nothing to exclude after !",
                            "! 뒤에 제외할 항목이 없습니다"
                        )
                        .to_owned());
                    }
                    filter.exclude.push(Pattern::parse(rest)?);
                }
                _ => filter.include.push(Pattern::parse(rule)?),
            }
        }
        Ok(filter)
    }

    /// プロジェクトからのパスが `dir` のディレクトリの中だけを指す規則。ルートなら空。
    pub fn text_for_dir(dir: &Path) -> String {
        let mut text = String::new();
        for chunk in dir.as_os_str().as_bytes().utf8_chunks() {
            for ch in chunk.valid().chars() {
                if ch.is_control() {
                    // 改行などは入力欄に入らない。`?` は 1 バイトに一致する。
                    text.extend(std::iter::repeat_n('?', ch.len_utf8()));
                    continue;
                }
                let first = text.is_empty();
                if r"*?,\{}".contains(ch) || (first && (ch == '!' || ch.is_whitespace())) {
                    text.push('\\');
                }
                text.push(ch);
            }
            text.extend(chunk.invalid().iter().map(|_| '?'));
        }
        if !text.is_empty() {
            text.push('/');
        }
        text
    }

    /// 何も絞っていないか。
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }

    /// `git` に渡す引数。
    pub(super) fn pathspecs(&self) -> Vec<String> {
        let mut specs = Vec::new();
        if self.include.is_empty() {
            specs.push(".".to_owned());
        }
        for pattern in &self.include {
            pattern.push_pathspecs("", &mut specs);
        }
        for pattern in &self.exclude {
            pattern.push_pathspecs("exclude,", &mut specs);
        }
        specs
    }

    /// 対象にするはずが `excluded` の中にあって探せないものがあれば、その除外しているディレクトリの、
    /// `root` からのパス。
    pub fn excluded_target(&self, root: &Path, excluded: &ExcludedDirs) -> Option<String> {
        if self
            .include
            .iter()
            .all(|pattern| pattern.leading.is_empty())
        {
            return None;
        }
        excluded
            .dirs()
            .filter_map(|dir| dir.strip_prefix(root).ok())
            .find(|dir| {
                let dir: Vec<String> = dir
                    .iter()
                    .map(|name| fold(&name.to_string_lossy()))
                    .collect();
                self.include
                    .iter()
                    .any(|pattern| pattern.leading.starts_with(&dir))
            })
            .map(|dir| dir.display().to_string())
    }
}

impl Pattern {
    fn parse(rule: &[Letter]) -> Result<Self, String> {
        let count = |ch| rule.iter().filter(|letter| letter.is(ch)).count();
        // `*.{ts,tsx}` は、カンマで分かれて届く。
        if count('{') != count('}') {
            return Err(tr_format!(
                "{{ }} でまとめる書き方は使えません。*.ts, *.tsx のように分けてください",
                "Grouping with {{ }} is not supported. List each pattern, as in *.ts, *.tsx",
                "{{ }}로 묶는 표기는 사용할 수 없습니다. *.ts, *.tsx처럼 나누어 입력하세요"
            ));
        }
        let in_dir = rule.last().is_some_and(|letter| letter.ch == '/');
        let by_name = rule.iter().all(|letter| letter.ch != '/');
        let mut parts = Vec::new();
        for part in rule.split(|letter| letter.ch == '/') {
            match plain(part).as_str() {
                "" | "." => {}
                ".." => {
                    return Err(tr!(
                        ".. は使えません。プロジェクトからのパスで書いてください",
                        ".. is not supported. Use a path from the project root",
                        "..은 사용할 수 없습니다. 프로젝트 기준 경로로 입력하세요"
                    )
                    .to_owned());
                }
                _ => parts.push(part),
            }
        }
        if parts.is_empty() {
            // `/` か `.` だけなら、プロジェクト全体。
            return Ok(Self {
                glob: true,
                text: "**".to_owned(),
                leading: Vec::new(),
            });
        }
        let is_plain = |part: &&[Letter]| !part.iter().any(|letter| letter.is_wildcard());
        if !by_name && parts.iter().all(is_plain) {
            let leading: Vec<String> = parts.iter().map(|part| plain(part)).collect();
            let end = if in_dir { "/" } else { "" };
            return Ok(Self {
                glob: false,
                text: leading.join("/") + end,
                leading: leading.iter().map(|name| fold(name)).collect(),
            });
        }
        let globs: Vec<String> = parts.iter().map(|part| glob(part)).collect();
        let start = if by_name { "**/" } else { "" };
        let end = if in_dir { "/**" } else { "" };
        Ok(Self {
            glob: true,
            text: format!("{start}{}{end}", globs.join("/")),
            leading: if by_name {
                Vec::new()
            } else {
                let leading = parts.iter().take_while(|part| is_plain(part));
                leading.map(|part| fold(&plain(part))).collect()
            },
        })
    }

    /// `)` の後は、`git` も特別な記法として読まない。
    fn push_pathspecs(&self, magic: &str, specs: &mut Vec<String>) {
        let kind = if self.glob { "glob" } else { "literal" };
        // ディスクの名前は、濁点などを合成した形のことも、分けた形のこともある。
        let forms = BTreeSet::from([
            self.text.clone(),
            compose(&self.text).into_owned(),
            DecomposingNormalizerBorrowed::new_nfd()
                .normalize(&self.text)
                .into_owned(),
        ]);
        specs.extend(
            forms
                .into_iter()
                .map(|text| format!(":({magic}icase,{kind}){text}")),
        );
    }
}

fn letters(text: &str) -> Result<Vec<Letter>, String> {
    let mut letters = Vec::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        let escaped = ch == '\\';
        let ch = if escaped {
            chars.next().ok_or_else(|| {
                tr!(
                    "末尾の \\ の後に文字がありません",
                    "There is no character after the final \\",
                    "마지막 \\ 뒤에 문자가 없습니다"
                )
                .to_owned()
            })?
        } else {
            ch
        };
        letters.push(Letter { ch, escaped });
    }
    Ok(letters)
}

fn trim(mut rule: &[Letter]) -> &[Letter] {
    let is_space = |letter: &Letter| letter.ch.is_whitespace() && !letter.escaped;
    while let [first, rest @ ..] = rule
        && is_space(first)
    {
        rule = rest;
    }
    while let [rest @ .., last] = rule
        && is_space(last)
    {
        rule = rest;
    }
    rule
}

fn plain(part: &[Letter]) -> String {
    part.iter().map(|letter| letter.ch).collect()
}

/// `git` の `glob` の書き方にする。
fn glob(part: &[Letter]) -> String {
    let mut text = String::new();
    for letter in part {
        if !letter.is_wildcard() && r"*?[]\".contains(letter.ch) {
            text.push('\\');
        }
        text.push(letter.ch);
    }
    text
}

/// 名前を比べるときの形。`git` と同じく、区別しない大文字と小文字は ASCII だけ。
fn fold(name: &str) -> String {
    compose(name).to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::Path;

    use super::PathFilter;
    use crate::exclusions::ExcludedDirs;

    fn specs(text: &str) -> Vec<String> {
        PathFilter::parse(text).unwrap().pathspecs()
    }

    #[test]
    fn rules_become_pathspecs() {
        for nothing in ["", " , ,"] {
            assert!(PathFilter::parse(nothing).unwrap().is_empty());
            assert_eq!(specs(nothing), ["."]);
        }
        assert_eq!(
            specs(" *.rs,*.blade.php , ! *.test.ts"),
            [
                ":(icase,glob)**/*.rs",
                ":(icase,glob)**/*.blade.php",
                ":(exclude,icase,glob)**/*.test.ts"
            ]
        );
        assert_eq!(specs("!old/"), [".", ":(exclude,icase,literal)old/"]);
        assert_eq!(
            specs("src/, /./src//a.rs, src/**/*.ts, **/tests/, /, Makefile"),
            [
                ":(icase,literal)src/",
                ":(icase,literal)src/a.rs",
                ":(icase,glob)src/**/*.ts",
                ":(icase,glob)**/tests/**",
                ":(icase,glob)**",
                ":(icase,glob)**/Makefile"
            ]
        );
    }

    #[test]
    fn only_wildcards_are_special_and_backslashes_take_that_away() {
        assert_eq!(
            specs(r"[id].tsx, a\,b\*\!.rs, \!x, app/[id]/*.ts, :(top)x, :!/x"),
            [
                r":(icase,glob)**/\[id\].tsx",
                r":(icase,glob)**/a,b\*!.rs",
                ":(icase,glob)**/!x",
                r":(icase,glob)app/\[id\]/*.ts",
                ":(icase,glob)**/:(top)x",
                ":(icase,literal):!/x"
            ]
        );
    }

    #[test]
    fn both_forms_of_accented_names_are_searched() {
        assert_eq!(
            specs("ガ/"),
            [
                ":(icase,literal)\u{30ab}\u{3099}/",
                ":(icase,literal)\u{30ac}/"
            ]
        );
    }

    #[test]
    fn mistakes_are_explained() {
        let reason = |text| PathFilter::parse(text).unwrap_err();
        assert!(reason("*.rs, !").starts_with("! の後に"));
        assert!(reason("../a").starts_with(".. は"));
        assert!(reason("*.{ts,tsx}").starts_with("{ } で"));
        assert!(reason(r"a\").starts_with("末尾の \\"));
        assert_eq!(specs("{a}.rs"), [":(icase,glob)**/{a}.rs"]);
    }

    #[test]
    fn a_directory_becomes_a_rule_for_only_itself() {
        let text = |dir: &str| PathFilter::text_for_dir(Path::new(dir));
        assert_eq!(text(""), "");
        assert_eq!(text("src/deep"), "src/deep/");
        assert_eq!(specs(&text("src/deep")), [":(icase,literal)src/deep/"]);
        let odd = r" a*b, !c?\{d/[x] ";
        assert_eq!(specs(&text(odd)), [format!(":(icase,literal){odd}/")]);
        assert_eq!(specs(&text("!a")), [":(icase,literal)!a/"]);
        assert_eq!(specs(&text("\u{3000}a")), [":(icase,literal)\u{3000}a/"]);
        // 入力欄に入らない文字は、1 バイトずつ何にでも一致させる。
        assert_eq!(text("a\nb"), "a?b/");
        let broken = Path::new(OsStr::from_bytes(b"a\xffb"));
        assert_eq!(PathFilter::text_for_dir(broken), "a?b/");
    }

    #[test]
    fn targets_in_excluded_directories_are_told() {
        let root = Path::new("/project");
        let excluded = ExcludedDirs::of([root.join("target"), root.join("web/node_modules")]);
        let target = |text: &str| {
            PathFilter::parse(text)
                .unwrap()
                .excluded_target(root, &excluded)
        };
        assert_eq!(target("Target/debug/"), Some("target".to_owned()));
        assert_eq!(
            target("src/, web/node_modules/**/*.js"),
            Some("web/node_modules".to_owned())
        );
        for searched in [
            "",
            "web/",
            "targets/",
            "target",
            "*.rs",
            "!target/",
            "*/target/",
        ] {
            assert_eq!(target(searched), None, "{searched}");
        }
    }
}
