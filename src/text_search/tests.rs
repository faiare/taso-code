//! 置換の計画と、正規表現の照合。検索は本物の `git grep` で行う。

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use super::describe_replacement;
use super::plan::{Plan, Replacement, Target, Totals};
use super::replacement::{Change, Preview, Replacer};
use crate::exclusions::ExcludedDirs;
use crate::file_ops::run_each;
use crate::git::{GrepCancel, GrepQuery, GrepResult, grep};
use crate::localization::{self, Language};
use crate::settings::Settings;

fn query(text: &str) -> GrepQuery {
    GrepQuery {
        text: text.to_owned(),
        ..GrepQuery::default()
    }
}

fn regex(text: &str) -> GrepQuery {
    GrepQuery {
        regex: true,
        case_sensitive: true,
        ..query(text)
    }
}

fn search(root: &Path, query: &GrepQuery) -> Arc<GrepResult> {
    let excluded = ExcludedDirs::default();
    Arc::new(grep(root, query, &excluded, 1000, &GrepCancel::default()).expect("grep"))
}

fn replacement(root: &Path, query: &GrepQuery, new: &str, target: Target) -> Replacement {
    Replacement {
        result: search(root, query),
        replacer: Arc::new(Replacer::new(query, new).expect("replacer")),
        target,
    }
}

/// 計画した書き換えを行い、残したものの理由を返す。
fn write(plan: Plan) -> Vec<String> {
    let operations = plan.rewrites.into_iter().map(|(rewrite, _)| rewrite);
    let (_, failed) = run_each(operations.collect());
    assert!(failed.is_empty(), "{failed:?}");
    plan.left.into_iter().map(|(_, reason)| reason).collect()
}

/// 中身が `text` のファイルの一致をすべて置き換えた後の中身と、残したものの理由。
fn replaced(text: &str, query: &GrepQuery, new: &str) -> (String, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    fs::write(&path, text).unwrap();
    let left = write(replacement(dir.path(), query, new, Target::All).plan(&BTreeSet::new()));
    (fs::read_to_string(path).unwrap(), left)
}

/// 残すものなく置き換えた後の中身。
#[track_caller]
fn all_replaced(text: &str, query: &GrepQuery, new: &str) -> String {
    let (text, left) = replaced(text, query, new);
    assert_eq!(left, [] as [String; 0]);
    text
}

fn error(query: &GrepQuery, new: &str) -> Option<String> {
    Replacer::new(query, new)
        .err()
        .map(|error| error.to_string())
}

#[test]
fn every_match_is_replaced_and_line_endings_are_kept() {
    assert_eq!(
        all_replaced("\u{feff}Foo\r\nx foo foo\r\n\tfoo", &query("foo"), "日本$1"),
        "\u{feff}日本$1\r\nx 日本$1 日本$1\r\n\t日本$1"
    );
    // 空の文なら消す。
    assert_eq!(all_replaced("a foo\nfoo\n", &query("foo"), ""), "a \n\n");
    // `\s` は `\r` にも一致するが、改行は変えない。
    assert_eq!(
        all_replaced("a  \r\nb\r\n", &regex(r"\s+$"), ""),
        "a\r\nb\r\n"
    );
    assert_eq!(
        all_replaced("a: b\r\n", &regex("a(.*)"), "[$1]"),
        "[: b]\r\n"
    );
}

#[test]
fn matched_parts_are_used_in_the_replacement() {
    let text = "get(名前, x1);\n";
    let call = regex(r"(\w+)\((\w+), (\w+)\)");
    assert_eq!(
        all_replaced(text, &call, "$3.$1(${2}0)$$1 $x"),
        "x1.get(名前0)$1 $x;\n"
    );
    assert_eq!(all_replaced("ab", &regex("a|b"), "<$0>"), "<a><b>");
    // 使われなかった括弧は空になる。
    assert_eq!(all_replaced("ab", &regex("(a)|(b)"), "[$1$2]$1"), "[a]a[b]");
    let insensitive = GrepQuery {
        case_sensitive: false,
        ..regex("(foo)bar")
    };
    assert_eq!(all_replaced("FooBar", &insensitive, "$1"), "Foo");
}

#[test]
fn expressions_read_differently_by_git_cannot_use_matched_parts() {
    for (pattern, reason) in [
        ("(?<=a)(b)", "先読みか後読み"),
        ("(a)(?!b)", "先読みか後読み"),
        (r"(a)\1", "後方参照"),
        ("(a*)*", "繰り返している"),
        ("(?:a|)+(a*)", "繰り返している"),
        ("(a++)", "読み方"),
        ("(a)[b&&c]", "読み方"),
        ("(a)[[:alpha:]]", "読み方"),
        (r"(a)\<", "読み方"),
        (r"(a\v)", "読み方"),
        (r"(\p{Han})", "読み方"),
        ("a(?i)(b)", "読み方"),
    ] {
        let message = error(&regex(pattern), "$1").unwrap_or_default();
        assert!(message.contains(reason), "{pattern}: {message}");
        // 一致の全体なら使える。
        assert_eq!(error(&regex(pattern), "x$0"), None, "{pattern}");
    }
    let message = error(&regex("(a)"), "$2").unwrap_or_default();
    assert!(message.contains("$2 に当たる"), "{message}");
}

#[test]
fn expressions_only_git_understands_can_still_be_replaced() {
    assert_eq!(all_replaced("ab cb", &regex("(?<=a)b"), "[$0]"), "a[b] cb");
    assert_eq!(all_replaced("aa bb", &regex(r"(\w)\1"), "x"), "x x");
}

#[test]
fn matches_found_only_because_git_restarts_after_the_previous_one_are_left() {
    let reason = "1 か所は、正規表現の一致を確かめられません";
    // `git` は 2 つ目の foo も、行の先頭のものとして印を付ける。
    assert_eq!(
        replaced("foofoo foo", &regex(r"\bfoo"), "x"),
        ("xfoo x".to_owned(), vec![reason.to_owned()])
    );
    // 否定の後読みは手元で確かめられないので、行の最初の一致だけを置き換える。
    assert_eq!(
        replaced("aba", &regex("(?<!b)a|b"), "x"),
        (
            "xba".to_owned(),
            vec!["2 か所は、正規表現の一致を確かめられません".to_owned()]
        )
    );
}

#[test]
fn characters_whose_class_depends_on_the_version_are_not_split_into_parts() {
    let (text, left) = replaced("ab²c", &regex(r"(\w+?)(\w*)"), "$2$1");
    assert_eq!(text, "ab²c");
    assert_eq!(left.len(), 1);
}

#[test]
fn a_file_changed_after_the_search_is_left_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for name in [
        "changed.txt",
        "moved.txt",
        "other.txt",
        "same.txt",
        "short.txt",
        "unsaved.txt",
    ] {
        fs::write(root.join(name), "one\nfoo\n").unwrap();
    }
    let replacement = replacement(root, &query("foo"), "x", Target::All);
    fs::write(root.join("changed.txt"), "one\nfoo!\n").unwrap();
    fs::write(root.join("moved.txt"), "zero\none\nfoo\n").unwrap();
    // 対象の行が同じなら置き換える。
    fs::write(root.join("other.txt"), "ONE\nfoo\n").unwrap();
    fs::write(root.join("short.txt"), "one").unwrap();

    let plan = replacement.plan(&BTreeSet::from([root.join("unsaved.txt")]));

    let left: Vec<_> = plan
        .left
        .iter()
        .map(|(path, reason)| (path.file_name().unwrap().to_str().unwrap(), &reason[..]))
        .collect();
    let changed = "検索した後に中身が変わっています";
    assert_eq!(
        left,
        [
            ("changed.txt", changed),
            ("moved.txt", changed),
            ("short.txt", changed),
            ("unsaved.txt", "保存できていない変更があります"),
        ]
    );
    write(plan);
    let read = |name: &str| fs::read_to_string(root.join(name)).unwrap();
    assert_eq!(read("changed.txt"), "one\nfoo!\n");
    assert_eq!(read("moved.txt"), "zero\none\nfoo\n");
    assert_eq!(read("other.txt"), "ONE\nx\n");
    assert_eq!(read("same.txt"), "one\nx\n");
}

#[test]
fn cut_lines_and_files_that_are_not_utf8_are_left() {
    let long = format!("foo{}\nfoo\n", "x".repeat(1000));
    let (text, left) = replaced(&long, &query("foo"), "y");
    assert_eq!(text, format!("foo{}\ny\n", "x".repeat(1000)));
    assert_eq!(left, ["1 か所は、行が長すぎるか、UTF-8 ではありません"]);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("latin.txt");
    let latin = b"caf\xe9\nfoo\n";
    fs::write(&path, latin).unwrap();
    let left =
        write(replacement(dir.path(), &query("foo"), "y", Target::All).plan(&BTreeSet::new()));
    assert_eq!(left, ["UTF-8 ではないファイルは開けません"]);
    assert_eq!(fs::read(&path).unwrap(), latin);
}

#[test]
fn only_the_chosen_file_or_line_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let text = "foo foo\n-\nfoo\n";
    let write_files = || {
        for name in ["a.txt", "b.txt"] {
            fs::write(root.join(name), text).unwrap();
        }
    };
    let contents = || ["a.txt", "b.txt"].map(|name| fs::read_to_string(root.join(name)).unwrap());
    for (target, places, expected) in [
        (Target::All, 6, ["x x\n-\nx\n"; 2]),
        (Target::File(1), 3, [text, "x x\n-\nx\n"]),
        (
            Target::Line { file: 0, line: 0 },
            2,
            ["x x\n-\nfoo\n", text],
        ),
        (
            Target::Line { file: 1, line: 1 },
            1,
            [text, "foo foo\n-\nx\n"],
        ),
    ] {
        write_files();
        let replacement = replacement(root, &query("foo"), "x", target);
        let files = if target == Target::All { 2 } else { 1 };
        assert_eq!(
            replacement.totals(),
            Totals {
                places,
                files,
                refused: 0
            }
        );
        assert_eq!(write(replacement.plan(&BTreeSet::new())), [] as [String; 0]);
        assert_eq!(contents(), expected, "{target:?}");
    }
}

#[test]
fn nothing_is_written_when_the_replacement_is_the_same() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), "foo\n").unwrap();
    let replacement = replacement(dir.path(), &query("foo"), "foo", Target::All);
    assert_eq!(replacement.totals(), Totals::default());
    let plan = replacement.plan(&BTreeSet::new());
    assert!(plan.rewrites.is_empty() && plan.left.is_empty());
}

#[test]
fn the_preview_shows_the_match_and_its_replacement() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), "\tfoo, foofoo;\n").unwrap();
    let query = regex(r"\bfoo");
    let result = search(dir.path(), &query);
    let line = &result.files[0].lines[0];
    let preview = |new: &str| {
        let changes = Replacer::new(&query, new).unwrap().changes(line);
        assert!(matches!(changes[2], Change::Refused(_)));
        Preview::new(line, &changes)
    };

    let shown = preview("日");
    assert_eq!(shown.text, "foo日, foo日foo;");
    let marked = |ranges: &[std::ops::Range<usize>]| -> Vec<String> {
        ranges
            .iter()
            .map(|range| shown.text[range.clone()].to_owned())
            .collect()
    };
    assert_eq!(marked(&shown.removed), ["foo", "foo"]);
    assert_eq!(marked(&shown.added), ["日", "日"]);
    assert_eq!(marked(&shown.kept), ["foo"]);
    assert_eq!(shown.after, "日, 日foo;");
    assert!(shown.refused.is_some());

    let deleted = preview("");
    assert_eq!(deleted.text, "foo, foofoo;");
    assert_eq!(marked(&deleted.added), [] as [String; 0]);
}

#[gpui_kit::test]
fn the_text_before_replacing_all_fits_the_numbers(cx: &mut gpui_kit::TestAppContext) {
    let totals = |places, files, refused| Totals {
        places,
        files,
        refused,
    };
    assert_eq!(
        describe_replacement(&totals(3, 2, 1), "x"),
        "3 か所（2 ファイル）を「x」に置き換えます。\
         ほかの 1 か所は、置き換えられないので残します。"
    );
    cx.update(|cx| {
        Settings::init_with_file(None, cx);
        Settings::set_language(Some(Language::English), cx);
        localization::follow_settings(cx);
    });
    assert_eq!(
        describe_replacement(&totals(1, 1, 0), ""),
        "1 match in 1 file will be deleted."
    );
    assert_eq!(
        describe_replacement(&totals(3, 2, 1), "x"),
        "3 matches in 2 files will be replaced with “x”. \
         1 other match cannot be replaced and will be left as is."
    );
    // ほかのテストのために、元に戻しておく。
    cx.update(|cx| Settings::set_language(None, cx));
}
