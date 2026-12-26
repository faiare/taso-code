//! 字句だけの文法（`crates/tree-sitter-tokens`）で読む言語の色。
//!
//! `samples/` に、言語ごとの代表的な書き方（`java.txt`）と、書きかけの壊れた書き方（`java.broken.txt`）を、
//! 色を付けた結果（`*.expected`）と並べて置く。結果は文法の節でなく色の名前で書くので、文法を書き直しても、
//! 同じ色になるかを比べられる。色を変えたら、`UPDATE_SAMPLES=1 cargo test every_sample` で書き直し、差分を
//! 確かめる。

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use super::{THEME, assert_highlights, assert_uncolored, highlighted, name_of};

const LANGUAGES: [&str; 7] = ["java", "kotlin", "swift", "csharp", "cpp", "dart", "sql"];

/// 色の付いた範囲を、`行:桁 色の名前 本文` の形で 1 行ずつ並べる。桁は文字で数える。
fn describe(language: &str, code: &str) -> String {
    let highlighter = highlighted(language, code);
    // 節の分け方によらないよう、行ごとに分けて、続いた同じ色をつなぐ。
    let mut runs: Vec<(usize, usize, &str)> = Vec::new();
    for (range, style) in highlighter.styles(&(0..code.len()), &*THEME) {
        let name = name_of(style.color);
        let mut start = range.start;
        for part in code[range].split_inclusive('\n') {
            let end = start + part.trim_end_matches('\n').len();
            match runs.last_mut() {
                Some(last) if last.1 == start && last.2 == name => last.1 = end,
                _ if start < end => runs.push((start, end, name)),
                _ => {}
            }
            start += part.len();
        }
    }
    let mut described = String::new();
    for (start, end, name) in runs {
        if name == "-" {
            continue;
        }
        let line_start = code[..start].rfind('\n').map_or(0, |ix| ix + 1);
        let line = code[..start].matches('\n').count() + 1;
        let column = code[line_start..start].chars().count() + 1;
        writeln!(described, "{line}:{column} {name} {}", &code[start..end]).unwrap();
    }
    described
}

#[test]
fn every_sample_is_colored_as_expected() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/languages/tests/samples");
    let mut differences = Vec::new();
    for language in LANGUAGES {
        for name in [language.to_owned(), format!("{language}.broken")] {
            let code = fs::read_to_string(samples.join(format!("{name}.txt"))).unwrap();
            let actual = describe(language, &code);
            let expected = samples.join(format!("{name}.expected"));
            if std::env::var_os("UPDATE_SAMPLES").is_some() {
                fs::write(&expected, &actual).unwrap();
            }
            let expected = fs::read_to_string(&expected).unwrap_or_default();
            differences.extend(
                similar::TextDiff::from_lines(&expected, &actual)
                    .iter_all_changes()
                    .filter(|change| change.tag() != similar::ChangeTag::Equal)
                    .map(|change| format!("{name}: {}{}", change.tag(), change.value().trim_end())),
            );
        }
    }
    assert!(differences.is_empty(), "{differences:#?}");
}

/// 途中のどこで切れたコードも、少しずつ直しても、はじめから読んだときと同じ色になる。
#[test]
fn editing_gives_the_same_colors_as_reading_again() {
    use gpui_kit::component::Rope;
    use gpui_kit::component::highlighter::SyntaxHighlighter;
    use tree_sitter::{InputEdit, Point};

    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/languages/tests/samples");
    let point = |text: &str| {
        let line_start = text.rfind('\n').map_or(0, |ix| ix + 1);
        Point::new(text.matches('\n').count(), text.len() - line_start)
    };
    let names = |highlighter: &SyntaxHighlighter, length: usize| {
        let mut runs: Vec<(usize, usize, &str)> = Vec::new();
        for (range, style) in highlighter.styles(&(0..length), &*THEME) {
            let name = name_of(style.color);
            match runs.last_mut() {
                Some(last) if last.2 == name => last.1 = range.end,
                _ => runs.push((range.start, range.end, name)),
            }
        }
        runs
    };
    for language in LANGUAGES {
        let code = fs::read_to_string(samples.join(format!("{language}.txt"))).unwrap();
        let mut highlighter = highlighted(language, &code);
        let mut text = code.clone();
        // 引用符や括弧を 1 つずつ消しては戻す。
        let marks: Vec<usize> = code
            .match_indices(['"', '\'', '{', '}', '(', '/'])
            .map(|(at, _)| at)
            .step_by(7)
            .collect();
        for at in marks {
            for is_removed in [true, false] {
                let (old, new) = if is_removed { (1, 0) } else { (0, 1) };
                let mut edited = code.clone();
                if is_removed {
                    edited.remove(at);
                }
                let edit = InputEdit {
                    start_byte: at,
                    old_end_byte: at + old,
                    new_end_byte: at + new,
                    start_position: point(&code[..at]),
                    old_end_position: point(&text[..at + old]),
                    new_end_position: point(&edited[..at + new]),
                };
                highlighter.update(Some(edit), &Rope::from(edited.as_str()), None);
                text = edited;
                let again = highlighted(language, &text);
                assert_eq!(
                    names(&highlighter, text.len()),
                    names(&again, text.len()),
                    "{language}: {at} の {:?}",
                    &code[at..=at]
                );
            }
        }
    }
}

/// 見本のコードを読んで、選んだ所の色を確かめる。
fn assert_sample(name: &str, expected: &[(&str, &str, &str)], plain: &[(&str, &str)]) {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/languages/tests/samples");
    let code = fs::read_to_string(samples.join(format!("{name}.txt"))).unwrap();
    let language = name.split('.').next().unwrap();
    assert_highlights(language, &code, expected);
    assert_uncolored(language, &code, plain);
}

#[test]
fn java() {
    assert_sample(
        "java",
        &[
            (
                "/* 入れ子にならない /* コメント */",
                "/* 入れ子にならない /* コメント */",
                "comment",
            ),
            ("@Entity", "@Entity", "attribute"),
            ("sealed class", "sealed", "keyword"),
            ("class User<", "User", "type"),
            ("GREEN(1)", "GREEN", "constant"),
            ("half = .5f", ".5f", "number"),
            ("MAX_SIZE = ", "MAX_SIZE", "constant"),
            ("0x1F_FF", "0x1F_FF", "number"),
            ("1.5e-3", "1.5e-3", "number"),
            (r"'\''", r"\'", "string.escape"),
            ("this.name", "name", "property"),
            ("<R> R accept(", "accept", "function"),
            ("text = \"it's", "text", "variable"),
            (
                "<a href=\"x\">/* text */</a>",
                "<a href=\"x\">/* text */</a>",
                "string",
            ),
            ("i < items.size()", "size", "function"),
            ("User::new", "new", "keyword"),
            ("User.class", "class", "keyword"),
            ("new HashMap<>", "HashMap", "type"),
            ("int record = 1", "record", "variable"),
        ],
        &[("0; i < items", " < "), ("i++)", "++)")],
    );
}

#[test]
fn kotlin() {
    assert_sample(
        "kotlin",
        &[
            (
                "/* 外 /* 入れ子 */ まだコメント */",
                "/* 外 /* 入れ子 */ まだコメント */",
                "comment",
            ),
            ("data class", "data", "keyword"),
            ("val data =", "data", "variable"),
            ("fun area(", "area", "function"),
            ("plain $name and", "$name", "variable"),
            ("${user.name.map", "user", "variable"),
            ("${user.name.map", "map", "function"),
            ("in ${it", "in ", "string"),
            ("} end\\n", " end", "string"),
            ("a \\n $name", "a \\n ", "string"),
            ("$${count}", "count", "variable"),
            ("\"$ref\": ", "\"$ref\": ", "string"),
            ("$5 and $", "$5 and $", "string"),
            ("0..<10", "0", "number"),
            ("lazy { user", "lazy", "function"),
            ("block: suspend () ->", "suspend", "keyword"),
            ("`quoted name`(", "`quoted name`", "function"),
        ],
        &[("${user.name", "${"), ("0..<10", "..<")],
    );
}

#[test]
fn swift() {
    assert_sample(
        "swift",
        &[
            ("#if os", "#if", "keyword"),
            ("@State", "@State", "attribute"),
            ("struct ContentView", "ContentView", "type"),
            ("some View", "some", "keyword"),
            ("let get = value", "get", "variable"),
            ("url: URL", "URL", "type"),
            ("var some =", "some", "variable"),
            ("\\(user.name)", "user", "variable"),
            (" end\\n", " end", "string"),
            ("raw \\n \\(no) ", "raw \\n \\(no) ", "string"),
            ("\\#(count)", "count", "variable"),
            ("a \"# b", "a \"# b", "string"),
            ("multi \"quoted\" \\(", "multi \"quoted\" ", "string"),
            (".sorted {", "sorted", "function"),
            ("$0 < $1", "$0", "variable"),
            ("super.init", "init", "keyword"),
            ("#/a\"b+/#", "#/a\"b+/#", "string"),
        ],
        &[("$0 < $1", " < ")],
    );
}

#[test]
fn csharp() {
    assert_sample(
        "csharp",
        &[
            ("#region it's a title", "it's a title", "string"),
            (", Serializable]", "Serializable", "type"),
            ("string? Name {", "Name", "property"),
            ("User Parent", "Parent", "property"),
            ("partial class", "partial", "keyword"),
            ("LoadAsync(", "LoadAsync", "function"),
            (r#"@"C:\dir\""#, r#"@"C:\dir\""#, "string"),
            (r#"@"say ""hi"" \""#, r#"@"say ""hi"" \""#, "string"),
            ("items.Count:N2", "Count", "property"),
            ("items.Count:N2", ":N2", "string"),
            ("{{literal}}", "{{literal}}", "string"),
            ("a ? \"x\"", "a", "variable"),
            ("{\"id\": {{id}}", "{\"id\": ", "string"),
            ("{{id}}", "id", "variable"),
            ("from x in", "from", "keyword"),
            ("new User<T>(name)", "User", "type"),
            ("{ Name = \"a\"", "Name", "property"),
            ("Point(int X", "X", "property"),
            ("not 5", "not", "keyword"),
            ("[Obsolete(", "Obsolete", "type"),
        ],
        &[("x > 1", " > ")],
    );
}

#[test]
fn cpp() {
    assert_sample(
        "cpp",
        &[
            ("#include <vector>", "#include", "keyword"),
            ("#include <vector>", "<vector>", "string"),
            ("class Point", "Point", "type"),
            ("std::string& name", "std", "type"),
            ("struct node", "node", "type"),
            ("const std::string& name", "string", "type"),
            ("std::cout << v", "cout", "variable"),
            ("-> double", "double", "type"),
            ("[[nodiscard]]", "nodiscard", "attribute"),
            ("this->x_", "x_", "property"),
            ("1'000'000", "1'000'000", "number"),
            ("R\"x(b )\" c)x\"", "R\"x(b )\" c)x\"", "string"),
            ("continued \\\nline", "line", "string"),
            ("function<void(int)>", "function", "type"),
            ("argc < 2 && argc", "argc", "variable"),
            ("static_cast<int>(value)", "static_cast", "keyword"),
            (
                "make_unique<shapes::Point<int>>(",
                "make_unique",
                "function",
            ),
        ],
        &[("a < b, other", " < ")],
    );
}

#[test]
fn dart() {
    assert_sample(
        "dart",
        &[
            ("class HomePage", "HomePage", "type"),
            ("late final", "late", "keyword"),
            ("$title and", "$title", "variable"),
            ("'${e.name}", "name", "property"),
            (" end\\n", " end", "string"),
            (r"r'raw $name \'", r"r'raw $name \'", "string"),
            ("it's $title \"quoted\"", "it's ", "string"),
            ("..color", "color", "property"),
            ("whereType<int>()", "whereType", "function"),
        ],
        &[("value == null", " == ")],
    );
}

#[test]
fn sql() {
    assert_sample(
        "sql",
        &[
            ("CREATE TABLE", "CREATE", "keyword"),
            ("select u.name", "select", "keyword"),
            ("select u.name", "u", "variable"),
            ("select u.name", "name", "property"),
            ("BIGINT", "BIGINT", "type"),
            ("[group name] int", "[group name]", "variable"),
            ("COUNT(*)", "COUNT", "function"),
            ("'it''s'", "'it''s'", "string"),
            ("escape '\\' and", "and", "keyword"),
            ("'it\\'s'", "'it\\'s'", "string"),
            ("-- trailing", "-- trailing", "comment"),
            ("$body$\nBEGIN", "BEGIN", "keyword"),
            ("left(name", "left", "function"),
            ("left join", "left", "keyword"),
            ("# mysql", "# mysql", "comment"),
            ("FROM 表", "表", "variable"),
        ],
        &[("COUNT(*)", "(*)")],
    );
}

/// 閉じていない文字列や式があっても、次の行の色は崩れない。
#[test]
fn broken_lines_do_not_spill_over() {
    for (name, contexts) in [
        (
            "java.broken",
            &[("int after = 1", "after"), ("void next()", "void")][..],
        ),
        (
            "kotlin.broken",
            &[
                ("val b = 1", "b"),
                ("val e =", "e"),
                ("val g =", "g"),
                ("val h =", "h"),
            ],
        ),
        (
            "swift.broken",
            &[
                ("let b = 1", "b"),
                ("e = \"", "e"),
                ("let g =", "g"),
                ("let h =", "h"),
            ],
        ),
        (
            "csharp.broken",
            &[
                ("int after = 1", "after"),
                ("int c = 1", "c"),
                ("int h = 3", "h"),
            ],
        ),
        (
            "cpp.broken",
            &[
                ("int b = 1", "b"),
                ("int d = 2", "d"),
                ("int e = 3", "e"),
                ("int f = 4", "f"),
            ],
        ),
        (
            "dart.broken",
            &[
                ("var b = 1", "b"),
                ("var e =", "e"),
                ("var g =", "g"),
                ("var h = 3", "h"),
            ],
        ),
    ] {
        let style = |token| if token == "void" { "type" } else { "variable" };
        let expected: Vec<_> = contexts
            .iter()
            .map(|(context, token)| (*context, *token, style(*token)))
            .collect();
        assert_sample(name, &expected, &[]);
    }
    assert_sample(
        "sql.broken",
        &[
            ("u. from", "from", "keyword"),
            ("select \"not", "select", "keyword"),
            ("insert into", "into", "keyword"),
            ("update t", "update", "keyword"),
        ],
        &[],
    );
}
