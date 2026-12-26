//! サーバーが `client/registerCapability` で頼んできた、ファイルの見張り。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use lsp_types::notification::{DidChangeWatchedFiles, Notification as _};
use lsp_types::{
    FileChangeType, FileSystemWatcher, GlobPattern, OneOf, RegistrationParams,
    UnregistrationParams, WatchKind,
};
use regex::{Regex, RegexBuilder};
use serde_json::Value;

use super::uri;

/// 受け付ける glob の長さ（バイト）。
const MAX_PATTERN: usize = 4 * 1024;

/// 1 つの glob を直した正規表現の、大きさの上限（バイト）。
const MAX_COMPILED: usize = 1024 * 1024;

/// いま頼まれている見張り。
pub struct Registrations {
    /// 文字列の glob の基準にする、プロジェクトのディレクトリ。
    root: PathBuf,
    by_id: HashMap<String, Vec<FileSystemWatcher>>,
    rules: Vec<Rule>,
}

/// 同じ glob と種類の見張り。rust-analyzer はクレートごとに同じ glob を頼むので、まとめて持つ。
struct Rule {
    glob: Regex,
    kind: WatchKind,
    bases: HashSet<PathBuf>,
}

impl Registrations {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            by_id: HashMap::new(),
            rules: Vec::new(),
        }
    }

    /// 登録を足す。同じ ID のものは置き換える（rust-analyzer は、外さずに登録し直す）。
    /// 見張りが変わったら真。
    pub fn register(&mut self, params: RegistrationParams) -> bool {
        let mut is_changed = false;
        for registration in params.registrations {
            if registration.method != DidChangeWatchedFiles::METHOD {
                continue;
            }
            let options = registration.register_options.unwrap_or_default();
            let watchers = watchers(&options);
            if self.by_id.get(&registration.id) != Some(&watchers) {
                self.by_id.insert(registration.id, watchers);
                is_changed = true;
            }
        }
        if is_changed {
            self.compile();
        }
        is_changed
    }

    /// 登録を外す。見張りが変わったら真。
    pub fn unregister(&mut self, params: UnregistrationParams) -> bool {
        let mut is_changed = false;
        for removed in params.unregisterations {
            is_changed |= removed.method == DidChangeWatchedFiles::METHOD
                && self.by_id.remove(&removed.id).is_some();
        }
        if is_changed {
            self.compile();
        }
        is_changed
    }

    fn compile(&mut self) {
        let mut bases: HashMap<(&str, u8), HashSet<PathBuf>> = HashMap::new();
        for watcher in self.by_id.values().flatten() {
            let (base, pattern) = match &watcher.glob_pattern {
                GlobPattern::String(pattern) => match pattern.strip_prefix('/') {
                    Some(rest) => (Some(PathBuf::from("/")), rest),
                    None => (Some(self.root.clone()), pattern.as_str()),
                },
                GlobPattern::Relative(relative) => {
                    let base = match &relative.base_uri {
                        OneOf::Left(folder) => &folder.uri,
                        OneOf::Right(uri) => uri,
                    };
                    (uri::to_path(base), relative.pattern.as_str())
                }
            };
            let Some(base) = base else {
                continue;
            };
            let kind = watcher.kind.unwrap_or(WatchKind::all());
            bases
                .entry((pattern, kind.bits()))
                .or_default()
                .insert(base);
        }
        self.rules = bases
            .into_iter()
            .filter_map(|((pattern, kind), bases)| {
                let Some(glob) = compile_glob(pattern) else {
                    let shown: String = pattern.chars().take(100).collect();
                    eprintln!("言語サーバーの求める見張りの glob を読めません: {shown}");
                    return None;
                };
                Some(Rule {
                    glob,
                    kind: WatchKind::from_bits_truncate(kind),
                    bases,
                })
            })
            .collect();
    }

    /// `path` の `change` を知らせるよう頼まれているか。
    pub fn wants(&self, path: &Path, change: FileChangeType) -> bool {
        let kind = match change {
            FileChangeType::CREATED => WatchKind::Create,
            FileChangeType::DELETED => WatchKind::Delete,
            _ => WatchKind::Change,
        };
        self.matches(path, kind)
    }

    /// `path` の変更のどれかを頼まれているか。
    pub fn watches(&self, path: &Path) -> bool {
        self.matches(path, WatchKind::all())
    }

    fn matches(&self, path: &Path, kinds: WatchKind) -> bool {
        self.rules
            .iter()
            .filter(|rule| rule.kind.intersects(kinds))
            .any(|rule| {
                path.ancestors()
                    .skip(1)
                    .filter(|base| rule.bases.contains(*base))
                    .filter_map(|base| path.strip_prefix(base).ok()?.to_str())
                    .any(|relative| rule.glob.is_match(relative))
            })
    }

    /// 作成と変更の片方だけを頼まれている見張りがあるか。
    pub fn tells_creation_from_change(&self) -> bool {
        self.rules.iter().any(|rule| {
            rule.kind.contains(WatchKind::Create) != rule.kind.contains(WatchKind::Change)
        })
    }
}

/// 登録の `watchers`。読めないものは、それだけを飛ばす。
fn watchers(options: &Value) -> Vec<FileSystemWatcher> {
    options["watchers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|watcher| match serde_json::from_value(watcher.clone()) {
            Ok(watcher) => Some(watcher),
            Err(error) => {
                eprintln!("言語サーバーの求める見張りを読めません: {error}");
                None
            }
        })
        .collect()
}

/// LSP の glob を正規表現にする。閉じていない括弧など、壊れたものや大きすぎるものは `None`。
///
/// 正規表現の照合は後戻りしないので、どんな glob でも、かかる時間はパスの長さに比例する。
fn compile_glob(pattern: &str) -> Option<Regex> {
    if pattern.len() > MAX_PATTERN {
        return None;
    }
    let regex = glob_to_regex(&pattern.chars().collect::<Vec<_>>())?;
    RegexBuilder::new(&regex)
        .size_limit(MAX_COMPILED)
        .build()
        .ok()
}

fn glob_to_regex(glob: &[char]) -> Option<String> {
    let mut regex = String::from(r"(?s)\A");
    // 開いている `{` ごとに、その直前が区切りだったか。
    let mut groups: Vec<bool> = Vec::new();
    let mut starts_segment = true;
    let mut at = 0;
    while let Some(&char) = glob.get(at) {
        let rest = &glob[at..];
        let ends_at = |ix: usize| match rest.get(ix) {
            None => true,
            Some(',' | '}') => !groups.is_empty(),
            Some(_) => false,
        };
        let mut taken = 1;
        let mut starts_next = false;
        match char {
            '*' => {
                taken = rest.iter().take_while(|char| **char == '*').count();
                if taken == 2 && starts_segment && rest.get(2) == Some(&'/') {
                    regex.push_str("(?:[^/]+/)*");
                    taken = 3;
                    starts_next = true;
                } else if taken == 2 && starts_segment && ends_at(2) {
                    regex.push_str(".*");
                } else {
                    regex.push_str("[^/]*");
                }
            }
            // 末尾の `/**` は、中のものに加えて、そのディレクトリ自身にも合う。
            '/' if rest.starts_with(&['/', '*', '*']) && ends_at(3) => {
                regex.push_str("(?:/.*)?");
                taken = 3;
            }
            '/' => {
                regex.push('/');
                starts_next = true;
            }
            '?' => regex.push_str("[^/]"),
            '[' => taken = push_class(rest, &mut regex)?,
            '{' => {
                groups.push(starts_segment);
                regex.push_str("(?:");
                starts_next = starts_segment;
            }
            ',' if !groups.is_empty() => {
                regex.push('|');
                starts_next = groups.last() == Some(&true);
            }
            '}' if groups.pop().is_some() => regex.push(')'),
            _ => regex.push_str(&regex::escape(char.encode_utf8(&mut [0; 4]))),
        }
        at += taken;
        starts_segment = starts_next;
    }
    regex.push_str(r"\z");
    groups.is_empty().then_some(regex)
}

/// `[` で始まる `glob` の文字の範囲を `regex` に足し、読んだ長さを返す。
fn push_class(glob: &[char], regex: &mut String) -> Option<usize> {
    let negated = matches!(glob.get(1), Some('!' | '^'));
    let start = if negated { 2 } else { 1 };
    // 先頭の `]` は、閉じる括弧でなく文字とみなす。
    let end = start
        + 1
        + glob
            .get(start + 1..)?
            .iter()
            .position(|char| *char == ']')?;
    regex.push_str(if negated { "[[^" } else { "[[" });
    for (ix, char) in glob[start..end].iter().enumerate() {
        let is_range = *char == '-' && ix > 0 && start + ix + 1 < end;
        if is_range {
            regex.push('-');
        } else {
            regex.push_str(&regex::escape(char.encode_utf8(&mut [0; 4])));
        }
    }
    // 範囲や否定に含まれていても、ディレクトリの区切りには合わせない。
    regex.push_str("]&&[^/]]");
    Some(end + 1)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use serde_json::json;

    use super::*;

    const ROOT: &str = "/proj";

    fn matches(glob: &str, path: &str) -> bool {
        compile_glob(glob).expect(glob).is_match(path)
    }

    fn registered(id: &str, watchers: &Value) -> Registrations {
        let mut registrations = Registrations::new(ROOT.into());
        assert!(registrations.register(registration(id, watchers)));
        registrations
    }

    fn registration(id: &str, watchers: &Value) -> RegistrationParams {
        serde_json::from_value(json!({"registrations": [{
            "id": id,
            "method": "workspace/didChangeWatchedFiles",
            "registerOptions": {"watchers": watchers},
        }]}))
        .unwrap()
    }

    fn unregistration(id: &str) -> UnregistrationParams {
        serde_json::from_value(json!({"unregisterations": [{
            "id": id,
            "method": "workspace/didChangeWatchedFiles",
        }]}))
        .unwrap()
    }

    #[test]
    fn globs_follow_the_specification() {
        for (glob, matching, others) in [
            ("*.php", &["a.php", ".php"][..], &["a/b.php", "a.phpx"][..]),
            (
                "**/*.php",
                &["a.php", "a/b.php", "a/b/c.php", "a/.b/c.php"],
                &["a.js", "a.php/b"],
            ),
            ("**", &["a", "a/b", "a/b/.c"], &[]),
            (
                "app/**",
                &["app", "app/a", "app/a/b"],
                &["application", "b/app"],
            ),
            ("a/**/b", &["a/b", "a/x/b", "a/x/y/b"], &["ab", "a/xb"]),
            ("a?c", &["abc", "aあc"], &["ac", "a/c", "abbc"]),
            ("**.php", &["a.php"], &["a/b.php"]),
            (
                "**/database/schema/*-schema.{sql,dump}",
                &[
                    "database/schema/a-schema.sql",
                    "x/database/schema/b-schema.dump",
                ],
                &["database/schema/a.sql", "database/schema/x/a-schema.sql"],
            ),
            (
                "{**/*.rs,**/Cargo.{toml,lock}}",
                &["a.rs", "x/a.rs", "Cargo.toml", "x/y/Cargo.lock"],
                &["Cargo.rsx", "x/Cargo.md"],
            ),
            ("{src/**,b}", &["src", "src/a/b", "b"], &["srcs", "a/b"]),
            ("a.[0-9]", &["a.0", "a.9"], &["a.a", "a.", "a.10"]),
            ("a.[!0-9]", &["a.a", "a.あ"], &["a.0", "a./"]),
            ("a[+-9]b", &["a5b", "a.b"], &["a/b"]),
            ("a[]-]b", &["a]b", "a-b"], &["ab", "acb"]),
            ("a[^&~]b", &["acb"], &["a&b", "a~b"]),
            // ほかの記号は、そのままの文字。
            ("a+(b),}.$", &["a+(b),}.$"], &["aa(b),}.$"]),
        ] {
            for path in matching {
                assert!(matches(glob, path), "{glob} は {path} に合う");
            }
            for path in others {
                assert!(!matches(glob, path), "{glob} は {path} に合わない");
            }
        }
    }

    #[test]
    fn broken_or_huge_globs_are_refused_and_hard_ones_do_not_hang() {
        let started = Instant::now();
        for glob in [
            "{a,b".to_owned(),
            "[a".to_owned(),
            "[".to_owned(),
            "[!]".to_owned(),
            "[z-a]".to_owned(),
            "{".repeat(2_000) + &"}".repeat(2_000),
            "a".repeat(MAX_PATTERN + 1),
        ] {
            assert!(compile_glob(&glob).is_none(), "{glob:.20}");
        }
        // 後戻りする照合では終わらないもの。
        let path = "a".repeat(200);
        assert!(!matches(&("*a".repeat(100) + "b"), &path));
        assert!(!matches(&("**/".repeat(100) + "b"), &"a/".repeat(500)));
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn strings_start_from_the_project_and_relative_patterns_from_their_base() {
        let registrations = registered(
            "a",
            &json!([
                {"globPattern": "app/*.php"},
                {"globPattern": "/abs/*.txt"},
                {"globPattern": {"baseUri": "file:///proj/a%20b", "pattern": "*.rs"}},
                {"globPattern": {
                    "baseUri": {"uri": "file:///proj/folder", "name": "folder"},
                    "pattern": "**/*.md"
                }},
            ]),
        );
        for (path, watched) in [
            ("/proj/app/a.php", true),
            ("/proj/x/app/a.php", false),
            ("/app/a.php", false),
            ("/abs/a.txt", true),
            ("/proj/abs/a.txt", false),
            ("/proj/a b/a.rs", true),
            ("/proj/a.rs", false),
            ("/proj/folder/x/a.md", true),
            ("/proj/a.md", false),
        ] {
            assert_eq!(registrations.watches(path.as_ref()), watched, "{path}");
        }
    }

    #[test]
    fn only_the_kinds_asked_for_are_wanted() {
        let registrations = registered(
            "a",
            &json!([
                {"globPattern": "*.php"},
                {"globPattern": "*.new", "kind": 1},
                {"globPattern": "*.edit", "kind": 2},
                {"globPattern": "**", "kind": 4},
            ]),
        );
        let wanted = |path: &str| {
            [
                FileChangeType::CREATED,
                FileChangeType::CHANGED,
                FileChangeType::DELETED,
            ]
            .map(|change| registrations.wants(&Path::new(ROOT).join(path), change))
        };
        assert_eq!(wanted("a.php"), [true, true, true]);
        assert_eq!(wanted("a.new"), [true, false, true]);
        assert_eq!(wanted("a.edit"), [false, true, true]);
        assert_eq!(wanted("dir/a"), [false, false, true]);
        assert!(registrations.tells_creation_from_change());

        let both = registered(
            "a",
            &json!([{"globPattern": "*.php"}, {"globPattern": "**", "kind": 4}]),
        );
        assert!(!both.tells_creation_from_change());
    }

    #[test]
    fn registrations_are_replaced_and_removed_by_their_id() {
        let php = json!([{"globPattern": "*.php"}]);
        let js = json!([{"globPattern": "*.js"}]);
        let mut registrations = registered("a", &php);
        let watched = |registrations: &Registrations| {
            ["/proj/a.php", "/proj/a.js"].map(|path| registrations.watches(path.as_ref()))
        };

        // 同じものなら、変わっていない。
        assert!(!registrations.register(registration("a", &php)));
        assert!(registrations.register(registration("b", &js)));
        assert_eq!(watched(&registrations), [true, true]);
        assert!(registrations.register(registration("a", &js)));
        assert_eq!(watched(&registrations), [false, true]);

        assert!(!registrations.unregister(unregistration("unknown")));
        assert!(registrations.unregister(unregistration("a")));
        assert_eq!(watched(&registrations), [false, true]);
        assert!(registrations.unregister(unregistration("b")));
        assert_eq!(watched(&registrations), [false, false]);
    }

    #[test]
    fn unreadable_watchers_do_not_affect_the_others() {
        let registrations = registered(
            "a",
            &json!([
                {"globPattern": 1},
                {"globPattern": "{broken"},
                {"globPattern": {"baseUri": "untitled:a", "pattern": "**"}},
                {"globPattern": "*.php"},
            ]),
        );
        assert!(registrations.watches("/proj/a.php".as_ref()));
        assert!(!registrations.watches("/proj/a.js".as_ref()));
    }
}
