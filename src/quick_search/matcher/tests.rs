//! あいまい検索の、絞り込みと並び順。

use super::rank;

const NOTHING: [&str; 0] = [];

/// `query` で `paths` を探した結果を、合い方のよい順のパスで返す。
fn found<'a>(query: &str, paths: &[&'a str]) -> Vec<&'a str> {
    rank(query, paths.iter().copied())
        .into_iter()
        .map(|ix| paths[ix])
        .collect()
}

/// `better` が `worse` より上に来る。長さや渡す順で決まらないことを、両方の順で確かめる。
#[track_caller]
fn assert_above(query: &str, better: &str, worse: &str) {
    for paths in [[better, worse], [worse, better]] {
        assert_eq!(found(query, &paths), [better, worse], "検索 {query:?}");
    }
}

#[test]
fn only_paths_containing_the_characters_in_order_are_returned() {
    let paths = ["abc.rs", "a_b_c.rs", "cba.rs", "ab.rs", "a/b/c.txt"];
    let mut hits = found("abc", &paths);
    hits.sort_unstable();
    assert_eq!(hits, ["a/b/c.txt", "a_b_c.rs", "abc.rs"]);
}

#[test]
fn nothing_is_returned_when_no_path_matches() {
    assert_eq!(found("xyz", &["abc.rs", "x.rs", "yz"]), NOTHING);
    assert_eq!(found("abc", &[]), NOTHING);
    assert_eq!(found("abcdefgh", &["abc"]), NOTHING);
}

#[test]
fn a_repeated_character_must_appear_as_often_as_typed() {
    assert_eq!(found("ss", &["as.c", "ass.c"]), ["ass.c"]);
}

#[test]
fn the_case_of_the_query_and_the_path_is_ignored() {
    assert_eq!(found("readme", &["README.md"]), ["README.md"]);
    assert_eq!(found("README", &["readme.md"]), ["readme.md"]);
    assert_eq!(found("ÄB", &["äb.txt"]), ["äb.txt"]);
}

#[test]
fn whitespace_in_the_query_is_ignored() {
    let paths = ["status_bar.rs", "other.rs"];
    assert_eq!(found(" status  bar ", &paths), ["status_bar.rs"]);
    assert_eq!(found("status\u{3000}bar", &paths), ["status_bar.rs"]);
}

#[test]
fn japanese_names_can_be_searched() {
    let paths = ["docs/設計メモ.md", "docs/readme.md", "日記/a.txt"];
    assert_eq!(found("設計", &paths), ["docs/設計メモ.md"]);
    assert_eq!(found("設メ", &paths), ["docs/設計メモ.md"]);
    assert_eq!(found("日記", &paths), ["日記/a.txt"]);
    assert_eq!(found("計設", &paths), NOTHING);
}

#[test]
fn a_match_in_the_file_name_ranks_above_a_match_in_the_directories() {
    assert_above("git", "src/components/deeply/nested/git.rs", "git/a.rs");
    // 名前に飛び飛びで含むものも、ディレクトリに続けて含むものより上。
    assert_above("git", "src/graph_list.rs", "git/a.rs");
}

#[test]
fn consecutive_characters_rank_above_scattered_ones() {
    assert_above("tree", "src/file_tree.rs", "t_r_e_e.rs");
}

#[test]
fn a_match_at_the_start_of_a_word_ranks_above_one_inside_a_word() {
    assert_above("bar", "status_bar.rs", "crossbar_x.rs");
    assert_above("bar", "statusBar.ts", "crowbarxx.ts");
    assert_above("sb", "status_bar.rs", "subscribe.rs");
}

#[test]
fn a_later_word_start_is_found_even_if_the_letter_also_appears_earlier_inside_a_word() {
    // `editor_tabs` の `t` は、`editor` の中にもあるが、`tabs` の語の始まりで合う。
    assert_above("et", "editor_tabs.rs", "editor.rs");
}

#[test]
fn an_exact_name_ranks_above_a_name_that_only_starts_with_the_query() {
    assert_above("makefile", "a/very/deep/directory/Makefile", "Makefile.in");
}

#[test]
fn among_equally_good_matches_the_shorter_path_comes_first() {
    assert_above("mod", "a/mod.rs", "a/long/directory/mod.rs");
    assert_eq!(
        found("lib", &["ccc/lib.rs", "a/lib.rs", "bb/lib.rs"]),
        ["a/lib.rs", "bb/lib.rs", "ccc/lib.rs"]
    );
}

#[test]
fn a_query_with_a_slash_matches_against_the_whole_path() {
    let paths = ["src/git.rs", "src/git/log.rs", "srcgit.rs", "docs/log.rs"];
    let mut hits = found("git/log", &paths);
    hits.sort_unstable();
    assert_eq!(hits, ["src/git/log.rs"]);
    assert_eq!(found("docs/", &paths), ["docs/log.rs"]);
    // ディレクトリ名と名前の一部を、区切って打てる。
    assert_eq!(found("s/g/l", &paths), ["src/git/log.rs"]);
}
