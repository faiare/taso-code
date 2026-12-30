use std::collections::{BTreeSet, HashSet};

use lsp_types::Position;

use super::{
    LibraryKind, LibraryName, StaticMember, csharp, import_edit, is_shadowed, java, keywords,
    kotlin, library, packages, static_members,
};
use crate::assist::AssistLanguage::{self, CSharp, Java, Kotlin};
use crate::assist::outline::{Declaration, DeclarationKind, Import, Outline};

const LANGUAGES: [AssistLanguage; 3] = [Java, Kotlin, CSharp];

/// 行の先頭の `import`・`using`・`package`・`namespace` だけを読む、テスト用の読み方。
fn outline(source: &str) -> Outline {
    let mut outline = Outline::default();
    let mut start = 0;
    for line in source.split_inclusive('\n') {
        let text = line.trim();
        let from = start + line.find(text).unwrap_or(0);
        let code = text
            .split("//")
            .next()
            .unwrap_or_default()
            .split("/*")
            .next();
        let code = code.unwrap_or_default().trim_end();
        let statement = code.trim_end_matches(';');
        let words: Vec<&str> = statement.split_whitespace().collect();
        match words.as_slice() {
            ["package" | "namespace", name, ..] => {
                outline.package = Some((*name).to_owned());
                outline.import_position = start + line.len();
            }
            ["import" | "using" | "global", rest @ ..] => {
                let ([path, "as", _] | [.., path]) = rest else {
                    continue;
                };
                outline.imports.push(Import {
                    path: (*path).to_owned(),
                    range: from..from + code.len(),
                });
            }
            _ => {}
        }
        start += line.len();
    }
    outline
}

fn find(language: AssistLanguage, package: &str, name: &str) -> LibraryName {
    library(language)
        .find(|it| it.package == package && it.name == name)
        .unwrap_or_else(|| panic!("{package}.{name}"))
}

/// `full_name` の `import` を足した本文。足さなければ `None`。
fn imported(language: AssistLanguage, source: &str, full_name: &str) -> Option<String> {
    let (package, name) = full_name.rsplit_once('.').unwrap();
    let name = find(language, package, name);
    let edit = import_edit(language, source, &outline(source), &name)?;
    assert_eq!(edit.range.start, edit.range.end);
    let mut offset = 0;
    for _ in 0..edit.range.start.line {
        offset += source[offset..].find('\n').unwrap() + 1;
    }
    offset += source[offset..]
        .chars()
        .take(edit.range.start.character as usize)
        .map(char::len_utf8)
        .sum::<usize>();
    let mut text = source.to_owned();
    text.insert_str(offset, &edit.new_text);
    Some(text)
}

#[track_caller]
fn assert_imported(language: AssistLanguage, source: &str, name: &str, expected: &str) {
    assert_eq!(imported(language, source, name).as_deref(), Some(expected));
}

#[test]
fn keywords_match_the_words_highlighted_as_keywords() {
    // 予約されているだけの語と、モジュールの宣言（`module-info.java`）の語は補わない。
    for (language, query, omitted) in [
        (
            Java,
            include_str!("../../languages/queries/java.scm"),
            "const exports goto module open opens provides requires",
        ),
        (
            Kotlin,
            include_str!("../../languages/queries/kotlin.scm"),
            "typeof",
        ),
        (
            CSharp,
            include_str!("../../languages/queries/csharp.scm"),
            "",
        ),
    ] {
        let mut highlighted: BTreeSet<&str> = query
            .lines()
            .filter(|line| !line.starts_with(';'))
            .flat_map(|line| line.split('"').skip(1).step_by(2))
            .filter(|word| !word.is_empty() && word.bytes().all(|it| it.is_ascii_lowercase()))
            .collect();
        highlighted.extend(["false", "true"]);
        for word in omitted.split_whitespace() {
            assert!(highlighted.remove(word), "{language:?}: {word}");
        }
        let words: Vec<&str> = keywords(language).collect();
        let unique: BTreeSet<&str> = words.iter().copied().collect();
        assert_eq!(words.len(), unique.len(), "{language:?}");
        assert_eq!(unique, highlighted, "{language:?}");
    }
}

#[test]
fn the_library_has_no_duplicates_and_only_plain_names() {
    for language in LANGUAGES {
        let mut seen = HashSet::new();
        for name in library(language) {
            assert!(seen.insert((name.package, name.name)), "{name:?}");
            assert!(
                name.name.bytes().all(|it| it.is_ascii_alphanumeric()),
                "{name:?}"
            );
        }
        let mut seen = HashSet::new();
        for package in packages(language) {
            assert!(seen.insert(package.name), "{}", package.name);
        }
    }
}

#[test]
fn static_members_belong_to_exactly_one_type_of_the_library() {
    for (language, table) in [
        (Java, java::STATICS),
        (Kotlin, kotlin::STATICS),
        (CSharp, csharp::STATICS),
    ] {
        let mut seen = HashSet::new();
        for statics in table {
            let name = statics.type_name;
            assert!(seen.insert(name), "{language:?}: {name}");
            let types = library(language)
                .filter(|it| it.name == name && it.kind == LibraryKind::Type)
                .count();
            assert_eq!(types, 1, "{language:?}: {name}");
            let mut members = HashSet::new();
            for member in static_members(language, name) {
                assert!(members.insert(member.name), "{name}.{}", member.name);
                assert!(
                    member
                        .name
                        .bytes()
                        .all(|it| it.is_ascii_alphanumeric() || it == b'_'),
                    "{name}.{}",
                    member.name
                );
            }
            assert!(!members.is_empty(), "{language:?}: {name}");
        }
    }
    for (keyword, name) in csharp::TYPE_KEYWORDS {
        assert!(keywords(CSharp).any(|it| it == *keyword), "{keyword}");
        assert!(static_members(CSharp, keyword).eq(static_members(CSharp, name)));
        assert!(
            static_members(CSharp, keyword).next().is_some(),
            "{keyword}"
        );
    }
}

#[test]
fn members_tell_functions_properties_and_types_apart() {
    let member = |language, type_name: &str, name: &str| -> Option<LibraryKind> {
        static_members(language, type_name)
            .find(|it: &StaticMember| it.name == name)
            .map(|it| it.kind)
    };
    let function = |takes_arguments| Some(LibraryKind::Function { takes_arguments });
    assert_eq!(member(Java, "Math", "max"), function(true));
    assert_eq!(member(Java, "Math", "PI"), Some(LibraryKind::Property));
    assert_eq!(member(Java, "LocalDate", "now"), function(false));
    assert_eq!(member(Java, "Map", "Entry"), Some(LibraryKind::Type));
    assert_eq!(member(CSharp, "Guid", "NewGuid"), function(false));
    assert_eq!(member(CSharp, "string", "Join"), function(true));
    assert_eq!(member(Java, "Unknown", "x"), None);
    assert_eq!(
        find(Kotlin, "kotlin.collections", "listOf").kind,
        LibraryKind::Function {
            takes_arguments: true
        }
    );
    assert_eq!(
        find(Kotlin, "kotlin", "run").kind,
        LibraryKind::LambdaFunction
    );
    assert_eq!(
        find(Kotlin, "kotlin", "repeat").kind,
        LibraryKind::Function {
            takes_arguments: true
        }
    );
    assert_eq!(
        find(Kotlin, "kotlin.math", "PI").kind,
        LibraryKind::Property
    );
}

#[test]
fn kotlin_offers_the_static_members_of_java_types() {
    let names = |type_name| -> Vec<&str> {
        static_members(Kotlin, type_name)
            .map(|it| it.name)
            .collect()
    };
    assert!(names("LocalDate").contains(&"now"));
    assert!(names("System").contains(&"currentTimeMillis"));
    // `` ` `` で囲まないと書けない。
    assert!(!names("System").contains(&"in"));
    assert!(!names("Thread").contains(&"yield"));
    // Kotlin の型には、同じ名前の Java の型のメンバーを出さない。
    assert_eq!(names("List"), Vec::<&str>::new());
    assert!(!names("Duration").contains(&"ofSeconds"));
    assert_eq!(names("Integer"), Vec::<&str>::new());
}

#[test]
fn names_already_usable_need_no_import() {
    for (language, source, name) in [
        (Java, "class A {}\n", "java.lang.String"),
        (Java, "import java.util.List;\n", "java.util.List"),
        (Java, "import java.util.*;\n", "java.util.List"),
        (Java, "package java.util;\n", "java.util.List"),
        (Kotlin, "", "kotlin.collections.listOf"),
        (Kotlin, "", "java.lang.Thread"),
        (Kotlin, "import kotlin.math.*\n", "kotlin.math.max"),
        (Kotlin, "import kotlin.math.max\n", "kotlin.math.max"),
        (CSharp, "using System.Text;\n", "System.Text.StringBuilder"),
        (
            CSharp,
            "global using System.Text;\n",
            "System.Text.StringBuilder",
        ),
        (
            CSharp,
            "namespace System.Text.Json;\n",
            "System.Text.StringBuilder",
        ),
        (
            CSharp,
            "using Path = System.IO.Path;\nusing System;\n",
            "System.IO.Path",
        ),
    ] {
        assert_eq!(imported(language, source, name), None, "{source}{name}");
        let (package, short) = name.rsplit_once('.').unwrap();
        let name = find(language, package, short);
        assert!(!is_shadowed(language, source, &outline(source), &name));
    }
}

#[test]
fn a_wildcard_does_not_cover_nested_packages_or_static_imports() {
    for source in [
        "import java.util.*;\n",
        "import static java.util.function.*;\n",
        "import java.util.function.Supplier;\n",
    ] {
        assert!(
            imported(Java, source, "java.util.function.Function").is_some(),
            "{source}"
        );
    }
    let source = "namespace System.Texting;\n";
    assert!(imported(CSharp, source, "System.Text.StringBuilder").is_some());
}

#[test]
fn a_name_meaning_something_else_is_shadowed() {
    for (language, source, name) in [
        (Java, "import java.awt.List;\n", "java.util.List"),
        (Java, "import com.example.Record;\n", "java.lang.Record"),
        (Kotlin, "import com.example.max\n", "kotlin.math.max"),
        (Kotlin, "import com.example.Day as Date\n", "java.util.Date"),
        (Kotlin, "import java.util.Random\n", "kotlin.random.Random"),
        (CSharp, "using Path = My.Path;\n", "System.IO.Path"),
    ] {
        let (package, short) = name.rsplit_once('.').unwrap();
        let library = find(language, package, short);
        assert!(
            is_shadowed(language, source, &outline(source), &library),
            "{source}"
        );
        assert_eq!(imported(language, source, name), None, "{source}");
    }
    // 別名で使っているだけなら、元の名前は空いている。
    let source = "import com.example.Date as Day\n";
    assert!(imported(Kotlin, source, "java.util.Date").is_some());
}

#[test]
fn a_type_declared_in_the_file_shadows_the_library() {
    let source = "class Date {}\n";
    let declaration = |kind| Declaration {
        name: "Date".to_owned(),
        range: 6..10,
        kind,
        scope: 0..source.len(),
        end: 10,
        takes_arguments: false,
    };
    let date = find(Java, "java.util", "Date");
    let mut outline = Outline {
        declarations: vec![declaration(DeclarationKind::Type)],
        ..Outline::default()
    };
    assert!(is_shadowed(Java, source, &outline, &date));
    assert_eq!(import_edit(Java, source, &outline, &date), None);
    outline.declarations = vec![declaration(DeclarationKind::Function)];
    assert!(!is_shadowed(Java, source, &outline, &date));
}

#[test]
fn an_import_goes_where_the_order_puts_it() {
    let source = "package a;\n\nimport java.io.File;\nimport java.util.List;\n\nclass A {}\n";
    assert_imported(
        Java,
        source,
        "java.time.LocalDate",
        "package a;\n\nimport java.io.File;\nimport java.time.LocalDate;\nimport java.util.List;\n\nclass A {}\n",
    );
    assert_imported(
        Java,
        source,
        "java.util.Map",
        "package a;\n\nimport java.io.File;\nimport java.util.List;\nimport java.util.Map;\n\nclass A {}\n",
    );
    assert_imported(
        Java,
        "import java.util.List;\n",
        "java.io.File",
        "import java.io.File;\nimport java.util.List;\n",
    );
}

#[test]
fn an_import_joins_the_nearest_group() {
    // IntelliJ IDEA の並べ方。
    assert_imported(
        Java,
        "import com.b.B;\nimport org.c.C;\n\nimport java.util.List;\n\nimport static a.A.a;\n",
        "java.io.File",
        "import com.b.B;\nimport org.c.C;\n\nimport java.io.File;\nimport java.util.List;\n\nimport static a.A.a;\n",
    );
    assert_imported(
        Kotlin,
        "import org.c.C\nimport java.util.Date\nimport kotlin.math.max\n",
        "java.util.UUID",
        "import org.c.C\nimport java.util.Date\nimport java.util.UUID\nimport kotlin.math.max\n",
    );
    // 全体の並びは決まっていないが、`java` の中はそろっている。
    assert_imported(
        Java,
        "import org.c.C;\nimport java.io.File;\nimport java.util.List;\nimport com.b.B;\n",
        "java.time.Instant",
        "import org.c.C;\nimport java.io.File;\nimport java.time.Instant;\nimport java.util.List;\nimport com.b.B;\n",
    );
    // 何もそろっていなければ、近いものの最後。
    assert_imported(
        Java,
        "import java.util.List;\nimport java.io.File;\nimport com.b.B;\nimport a.A;\n",
        "java.time.Instant",
        "import java.util.List;\nimport java.io.File;\nimport java.time.Instant;\nimport com.b.B;\nimport a.A;\n",
    );
}

#[test]
fn the_first_import_is_set_off_by_blank_lines() {
    for (source, expected) in [
        ("", "import java.io.File;\n"),
        ("class A {}\n", "import java.io.File;\n\nclass A {}\n"),
        ("package a;", "package a;\n\nimport java.io.File;\n"),
        (
            "package a;\n\nclass A {}\n",
            "package a;\n\nimport java.io.File;\n\nclass A {}\n",
        ),
        (
            "package a;\nclass A {}\n",
            "package a;\n\nimport java.io.File;\n\nclass A {}\n",
        ),
        (
            "package a;\r\n\r\nclass A {}\r\n",
            "package a;\r\n\r\nimport java.io.File;\r\n\r\nclass A {}\r\n",
        ),
    ] {
        assert_imported(Java, source, "java.io.File", expected);
    }
    // 足せる行が、空行の後のとき。
    let source = "package a\n\nclass A\n";
    let outline = Outline {
        package: Some("a".to_owned()),
        import_position: "package a\n\n".len(),
        ..Outline::default()
    };
    let edit = import_edit(
        Kotlin,
        source,
        &outline,
        &find(Kotlin, "kotlin.math", "max"),
    );
    let edit = edit.unwrap();
    assert_eq!(edit.range.start, Position::new(2, 0));
    assert_eq!(edit.new_text, "import kotlin.math.max\n\n");
}

#[test]
fn whatever_shares_the_line_of_an_import_is_kept() {
    for (source, expected) in [
        (
            "import java.io.File; // あ\nclass A {}\n",
            "import java.io.File; // あ\nimport java.util.List;\nclass A {}\n",
        ),
        (
            "import java.io.File; // あ",
            "import java.io.File; // あ\nimport java.util.List;",
        ),
        (
            "import java.io.File; /* a\nb */\n",
            "import java.io.File;\nimport java.util.List; /* a\nb */\n",
        ),
        (
            "import java.io.File;\r\nclass A {}\r\n",
            "import java.io.File;\r\nimport java.util.List;\r\nclass A {}\r\n",
        ),
    ] {
        assert_imported(Java, source, "java.util.List", expected);
    }
}

#[test]
fn columns_are_counted_in_characters() {
    let source = "/* 😀あ */ import java.util.List;\n";
    let start = source.find("import").unwrap();
    let outline = Outline {
        imports: vec![Import {
            path: "java.util.List".to_owned(),
            range: start..source.len() - 1,
        }],
        ..Outline::default()
    };
    let edit = import_edit(Java, source, &outline, &find(Java, "java.io", "File")).unwrap();
    assert_eq!(edit.range.start, Position::new(0, 9));
    assert_eq!(edit.new_text, "import java.io.File;\n");
}

#[test]
fn implicit_usings_are_added_only_where_they_are_written_out() {
    assert_eq!(imported(CSharp, "class A {}\n", "System.IO.File"), None);
    assert_eq!(
        imported(CSharp, "using System.Text;\n", "System.IO.File"),
        None
    );
    assert_imported(
        CSharp,
        "using System;\nusing System.Text;\nusing Acme;\n",
        "System.IO.File",
        "using System;\nusing System.IO;\nusing System.Text;\nusing Acme;\n",
    );
    // 暗黙の using にない名前空間。
    assert_imported(
        CSharp,
        "namespace A;\n\nclass B {}\n",
        "System.Text.StringBuilder",
        "namespace A;\n\nusing System.Text;\n\nclass B {}\n",
    );
}

#[test]
fn usings_keep_the_rules_of_the_language() {
    // `System` を先にする並びと、字下げ。
    assert_imported(
        CSharp,
        "namespace A\n{\n    using Acme;\n    using Zeta;\n}\n",
        "System.Text.StringBuilder",
        "namespace A\n{\n    using System.Text;\n    using Acme;\n    using Zeta;\n}\n",
    );
    // `global using` は、ほかの `using` より前でなければならない。
    assert_imported(
        CSharp,
        "global using Acme;\n",
        "System.Text.StringBuilder",
        "global using Acme;\nusing System.Text;\n",
    );
    // `#if` の中には入れない。
    assert_imported(
        CSharp,
        "using Acme;\n#if DEBUG\nusing System.Diagnostics;\n#endif\n",
        "System.Text.StringBuilder",
        "using System.Text;\nusing Acme;\n#if DEBUG\nusing System.Diagnostics;\n#endif\n",
    );
}

#[test]
fn an_outline_that_does_not_fit_the_text_is_ignored() {
    let name = find(Java, "java.io", "File");
    for import_position in [1, 100] {
        let outline = Outline {
            import_position,
            ..Outline::default()
        };
        assert_eq!(import_edit(Java, "あ", &outline, &name), None);
    }
    for range in [1..2, 50..100] {
        let outline = Outline {
            imports: vec![Import {
                path: "java.util.List".to_owned(),
                range,
            }],
            ..Outline::default()
        };
        assert_eq!(import_edit(Java, "あ", &outline, &name), None);
    }
}
