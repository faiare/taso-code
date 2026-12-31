//! 字句だけの文法（`crates/tree-sitter-tokens`）で読む言語の色。
//!
//! `samples/` に、言語ごとの代表的な書き方（`java.txt`）と、書きかけの壊れた書き方（`java.broken.txt`）を、
//! 色を付けた結果（`*.expected`）と並べて置く。結果は文法の節でなく色の名前で書くので、文法を書き直しても、
//! 同じ色になるかを比べられる。色を変えたら、`UPDATE_SAMPLES=1 cargo test every_sample` で書き直し、差分を
//! 確かめる。

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use super::{THEME, assert_highlights, assert_uncolored, highlighted, name_of};

const LANGUAGES: [&str; 8] = [
    "java", "kotlin", "swift", "csharp", "cpp", "dart", "sql", "ruby",
];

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

#[test]
fn ruby() {
    assert_sample(
        "ruby",
        &[
            ("=begin\nblock", "block", "comment"),
            ("require \"json\"", "require", "function"),
            ("class User <", "class", "keyword"),
            ("class User <", "User", "type"),
            ("MAX_SIZE = ", "MAX_SIZE", "constant"),
            ("attr_reader :name", ":name", "constant"),
            ("def self.build(", "self", "keyword"),
            ("def self.build(", "build", "function"),
            ("def name=(", "name=", "function"),
            ("def ==(other)", "==", "function"),
            ("def class_name", "class_name", "function"),
            ("@name = name", "@name", "property"),
            ("if: :ready?", "if", "property"),
            ("if: :ready?", ":ready?", "constant"),
            ("total / count", "count", "variable"),
            ("split(/,\\s*/i)", "*/i", "string"),
            ("#{user.name.map", "user", "variable"),
            (" end\\n", " end", "string"),
            ("'raw #{no} \\''", "'raw #{no} \\''", "string"),
            ("%w[a [b] c]", "%w[a [b] c]", "string"),
            ("%r{^/a/#{id}}x", "id", "variable"),
            ("where id = #{id}", "where id = ", "string"),
            ("<<~ONE, <<~'TWO'", "<<~'TWO'", "string"),
            ("two #{raw}", "two #{raw}", "string"),
            ("after_heredoc = 1", "after_heredoc", "variable"),
            ("list << item", "item", "variable"),
            ("x.nil? ? 1 : 2", "nil?", "property"),
            ("== ?a", "?a", "string"),
            ("items.each do", "each", "function"),
            ("puts value unless", "unless", "keyword"),
            ("it's (\\d+) # \"comment", "+) # \"comment", "string"),
            ("it's #@name and", "#@name", "property"),
            ("at #home", "at #home", "string"),
            ("[:-@, :`, ?\\C-a", ":-@", "constant"),
            ("[:-@, :`, ?\\C-a", "?\\C-a", "string"),
            ("data after end", "data after end", "comment"),
        ],
        &[("total / count", " / "), ("list << item", " << ")],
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

/// 演算子にも文字列の始まりにもなる記号や、変わった区切りの文字列の後ろの行に、色が及ばない。
#[test]
fn ruby_literals_do_not_spill_over() {
    for code in [
        "x = a./(b)",
        "x = a.%(b)",
        "x = a / b / c",
        "x = b \\\n  / 2",
        "x = b ?\"\":\"c\"",
        "x = [?\", ?', ?/, ?\\\"]",
        "def `(command) = 1",
        "def /(other) = 1",
        "class <<self; end",
        "x = %r#a/\"b#",
        "x = %=a\"=",
        "x = /a\n  it's \"/x",
        "if /a\n  it's \"/x =~ b then end",
        "x = /\"/ =~ a && !/'/.match(b)",
        "x = <<a\nit's\na",
        "puts <<-a, 1\n  it's\n  a",
        // 文字列の途中に、前に書いたヒアドキュメントの中身が入る。
        "puts <<~A, \"b\n  it's\nA\n c\"",
        "x = <<~A\n  #{<<~B}\n    it's\n  B\nA",
        "x = <<~A\n  #{\"}\"} it's\n  AB\nA",
    ] {
        assert_highlights(
            "ruby",
            &format!("{code}\nafter = nil # end\n"),
            &[
                ("after = nil", "after", "variable"),
                ("after = nil", "nil", "constant"),
                ("# end", "# end", "comment"),
            ],
        );
    }
}

#[test]
fn literals_followed_by_a_word_keep_their_color() {
    let code = "x = if (b) true else c;\ny = if (b) false else d;\n";
    for language in ["kotlin", "java", "swift", "cpp", "dart", "csharp"] {
        assert_highlights(
            language,
            code,
            &[
                ("true else", "true", "boolean"),
                ("false else", "false", "boolean"),
            ],
        );
    }
    for (language, code) in [
        ("java", "boolean x = null instanceof String;"),
        ("dart", "var y = null as String;"),
        ("cpp", "bool z = nullptr or x;"),
    ] {
        let token = if language == "cpp" { "nullptr" } else { "null" };
        assert_highlights(language, code, &[(code, token, "constant")]);
    }
}

#[test]
fn a_lowercase_name_after_a_scope_in_a_struct_definition_is_a_type() {
    assert_highlights(
        "cpp",
        "struct A::type {\n};\n",
        &[("A::type {", "type", "type")],
    );
}

#[test]
fn a_non_ascii_name_before_a_quote_is_not_part_of_the_string() {
    assert_highlights(
        "cpp",
        "auto s = é\"abc\";",
        &[("é", "é", "variable"), ("\"abc\"", "\"abc\"", "string")],
    );
}

#[test]
fn a_directive_word_followed_by_a_non_ascii_letter_is_another_word() {
    for language in ["cpp", "csharp"] {
        assert_uncolored(
            language,
            "#includeé <a b>\n",
            &[("<a b>", "<"), ("<a b>", ">")],
        );
    }
    assert_highlights("csharp", "#regioné a + 1\n", &[("+ 1", "1", "number")]);
}

/// 1 行に同じ書きかけが何万回も続いても、長さの二乗の時間はかからない。
#[test]
fn repeating_an_unfinished_piece_on_one_line_is_read_in_linear_time() {
    // 負荷の高い CI でも超えず、二乗のとき（デバッグビルドで 20 秒前後）は超える。
    const LIMIT: Duration = Duration::from_secs(5);
    let mut slow = Vec::new();
    for (language, piece) in [
        ("swift", "f { "),
        ("sql", "[a "),
        ("csharp", "@$"),
        ("ruby", "a /b "),
        ("ruby", "a <<\"b "),
        ("ruby", "a <<A "),
        ("blade", "{{-- "),
        ("blade", "<!-- "),
        ("blade", "<!a "),
    ] {
        let code = piece.repeat(40_000);
        let start = Instant::now();
        highlighted(language, &code);
        let elapsed = start.elapsed();
        if elapsed > LIMIT {
            slow.push(format!("{language} の {piece:?}: {elapsed:?}"));
        }
    }
    assert!(slow.is_empty(), "{slow:#?}");
}

/// 親のない隣り合う節のパターン（`(a) . (b)`）があると、tree-sitter は、見えている範囲の色を求めるたびに
/// ファイル全体の木をたどり、大きいファイルのスクロールが重くなる。
#[test]
fn no_query_has_a_pattern_that_walks_the_whole_tree() {
    let mut non_local = Vec::new();
    for (name, grammar, source) in crate::languages::grammars::token_languages() {
        let query = tree_sitter::Query::new(&grammar.into(), &source).unwrap();
        non_local.extend(
            (0..query.pattern_count())
                .filter(|&ix| query.is_pattern_non_local(ix))
                .map(|ix| {
                    let pattern = query.start_byte_for_pattern(ix)..query.end_byte_for_pattern(ix);
                    format!("{name}: {}", &source[pattern])
                }),
        );
    }
    assert!(non_local.is_empty(), "{non_local:#?}");
}

/// `let`・`var` の直後の、キーワードと同じ綴りの名前。
#[test]
fn swift_binding_names_are_not_keywords() {
    assert_highlights(
        "swift",
        "let get = 1\nvar set: Int\nlet self = this\nlet URL = 1\nvar letter = get\n",
        &[
            ("let get", "get", "variable"),
            ("var set", "set", "variable"),
            ("let self", "self", "keyword"),
            ("let URL", "URL", "type"),
            ("= get", "get", "keyword"),
        ],
    );
}

/// C++ の `struct` などの後の名前と、C#・Java の `new` の後の名前。
#[test]
fn names_after_a_type_keyword_are_types() {
    assert_highlights(
        "cpp",
        "struct node;\nenum color : int {};\nnode next;\nstruct\nother;\n",
        &[
            ("struct node", "node", "type"),
            ("enum color", "color", "type"),
            ("node next", "next", "variable"),
            ("other;", "other", "variable"),
        ],
    );
    for language in ["csharp", "java"] {
        assert_highlights(
            language,
            "a = new user(1);\nb = user(2);\n",
            &[
                ("new user(1)", "user", "type"),
                ("= user(2)", "user", "function"),
            ],
        );
    }
}

/// C# の、型や属性の後の名前。
#[test]
fn csharp_names_after_a_type_are_properties() {
    assert_highlights(
        "csharp",
        "enum Color {\n    [Key]\n    Red,\n}\nList<int> Items;\nint? Count;\nint X;\nint MAX_SIZE;\n\
         var y = a ? T : b;\n[\nObsolete(1)]\n[lower(2)]\n",
        &[
            ("Red,", "Red", "property"),
            ("> Items", "Items", "property"),
            ("? Count", "Count", "property"),
            ("int X", "X", "property"),
            ("int MAX_SIZE", "MAX_SIZE", "constant"),
            ("? T", "T", "type"),
            ("Obsolete(1)", "Obsolete", "type"),
            ("lower(2)", "lower", "function"),
        ],
    );
}
