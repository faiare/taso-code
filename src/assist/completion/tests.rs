//! 候補の選び方・並べ方と、入れる文字のテスト。`Outline` は、手で組み立てて渡す。

use gpui_kit::component::input::Rope;
use lsp_types::{CompletionItemKind, CompletionTextEdit, Position, Range, TextEdit};

use super::{Call, Candidate, arranged, members, names, suggestions};
use crate::assist::AssistLanguage;
use crate::assist::outline::{Declaration, DeclarationKind, Import, Outline};
use crate::assist::vocabulary::{LibraryKind, LibraryName};

const LIST: LibraryName = LibraryName {
    name: "List",
    package: "java.util",
    kind: LibraryKind::Type,
};

fn declaration(name: &str, kind: DeclarationKind) -> Declaration {
    Declaration {
        name: name.into(),
        range: 1000..1001,
        kind,
        scope: 0..2000,
        end: 1001,
        takes_arguments: false,
    }
}

fn outline(declarations: Vec<Declaration>, imports: &[&str]) -> Outline {
    Outline {
        declarations,
        imports: imports
            .iter()
            .map(|path| Import {
                path: (*path).into(),
                range: 0..0,
            })
            .collect(),
        ..Outline::default()
    }
}

fn offered<'a>(outline: &'a Outline, keywords: &[&'static str]) -> Vec<Candidate<'a>> {
    let visible: Vec<_> = outline.declarations.iter().collect();
    names(
        &visible,
        outline,
        keywords.iter().copied(),
        [LIST].into_iter(),
        0,
    )
}

fn labels<'a>(candidates: &[Candidate<'a>]) -> Vec<&'a str> {
    candidates.iter().map(|it| it.name).collect()
}

/// `source` の `|` で `candidates` から選んで確定した本文。確定した後のカーソルを `|` で示す。
fn accepted(source: &str, candidates: &[Candidate], language: AssistLanguage) -> String {
    let offset = source.find('|').unwrap();
    let source = source.replace('|', "");
    let text = Rope::from(source.as_str());
    let items = arranged(candidates, &source, &text, offset, language, |_| None);
    let Some(CompletionTextEdit::Edit(edit)) = &items[0].text_edit else {
        panic!("edit");
    };
    // 例は 1 行の ASCII だけなので、列がそのままバイトの位置になる。
    let (start, end) = (edit.range.start.character, edit.range.end.character);
    let tail = items[0].additional_text_edits.iter().flatten();
    let tail: String = tail.map(|edit| edit.new_text.as_str()).collect();
    format!(
        "{}{}|{tail}{}",
        &source[..start as usize],
        edit.new_text,
        &source[end as usize..]
    )
}

fn function(name: &str, takes_arguments: bool) -> Candidate<'_> {
    Candidate::of_library(name, LibraryKind::Function { takes_arguments })
}

#[test]
fn declarations_come_before_keywords_and_the_library() {
    let outline = outline(vec![declaration("limit", DeclarationKind::Variable)], &[]);
    assert_eq!(
        labels(&offered(&outline, &["long", "limit"])),
        ["limit", "long", "List"]
    );
}

/// `source` の `import` を 1 つだけ読んだもの。
fn importing(source: &str, path: &str) -> Outline {
    let mut outline = outline(vec![], &[path]);
    outline.imports[0].range = 0..source.find('\n').unwrap();
    outline
}

#[test]
fn a_library_name_that_means_something_else_here_is_not_offered() {
    let found = |source: &str, outline: &Outline| {
        let text = Rope::from(source);
        let language = AssistLanguage::Java;
        let items = suggestions(source, &text, source.len(), None, outline, language);
        items
            .iter()
            .any(|it| it.label == "List" && it.detail.as_deref() == Some("java.util"))
    };
    let declared = outline(vec![declaration("List", DeclarationKind::Type)], &[]);
    assert!(!found("Lis", &declared));
    let source = "import java.awt.List;\nLis";
    assert!(!found(source, &importing(source, "java.awt.List")));
    let source = "import java.util.List;\nLis";
    assert!(found(source, &importing(source, "java.util.List")));
}

#[test]
fn the_word_being_typed_is_not_offered_as_a_declaration() {
    let outline = outline(vec![declaration("tot", DeclarationKind::Variable)], &[]);
    let visible: Vec<_> = outline.declarations.iter().collect();
    let found = names(
        &visible,
        &outline,
        std::iter::empty(),
        std::iter::empty(),
        1001,
    );
    assert_eq!(labels(&found), [""; 0]);
}

#[test]
fn constructors_are_offered_as_types_and_overloads_take_arguments_if_any_does() {
    let mut overload = declaration("add", DeclarationKind::Function);
    overload.takes_arguments = true;
    let outline = outline(
        vec![
            declaration("Foo", DeclarationKind::Function),
            declaration("Foo", DeclarationKind::Type),
            declaration("add", DeclarationKind::Function),
            overload,
        ],
        &[],
    );
    let candidates = offered(&outline, &[]);
    assert_eq!(labels(&candidates), ["Foo", "add", "List"]);
    assert_eq!(candidates[0].kind, CompletionItemKind::CLASS);
    assert_eq!(candidates[0].call, None);
    assert_eq!(
        candidates[1].call,
        Some(Call::Parentheses {
            takes_arguments: true
        })
    );
}

#[test]
fn static_members_are_offered_only_for_the_library_type() {
    let offers = |source: &str, qualifier: &str, outline: &Outline| {
        let visible: Vec<_> = outline.declarations.iter().collect();
        !members(source, qualifier, &visible, outline, AssistLanguage::Java).is_empty()
    };
    let source = "import java.util.List;\n";
    assert!(offers(source, "List", &importing(source, "java.util.List")));
    let source = "import java.awt.List;\n";
    assert!(!offers(source, "List", &importing(source, "java.awt.List")));
    // `import` は、ほかの名前には関わらない。
    assert!(offers(source, "Math", &importing(source, "java.awt.List")));
    for kind in [DeclarationKind::Type, DeclarationKind::Variable] {
        assert!(!offers(
            "",
            "List",
            &outline(vec![declaration("List", kind)], &[])
        ));
    }
}

#[test]
fn a_function_taking_only_a_lambda_is_completed_with_braces() {
    let run = [Candidate::of_library("run", LibraryKind::LambdaFunction)];
    for (source, expected) in [
        ("ru|", "run { | }"),
        ("val x = ru|", "val x = run { | }"),
        ("run { |", "run { run { | }"),
        // すでに続きがある所と、名前だけを書く所。
        ("ru| { }", "run| { }"),
        ("ru|(block)", "run|(block)"),
        ("f(::ru|)", "f(::run|)"),
    ] {
        assert_eq!(
            accepted(source, &run, AssistLanguage::Kotlin),
            expected,
            "{source}"
        );
    }
}

#[test]
fn a_call_is_completed_with_the_cursor_where_typing_continues() {
    use AssistLanguage::{CSharp, Java, Kotlin};
    for (source, takes_arguments, language, expected) in [
        ("x = ma|;", true, Java, "x = max(|);"),
        ("x = ma|;", false, Java, "x = max()|;"),
        ("Math.ma|", true, Java, "Math.max(|)"),
        // すでに括弧が続く所と、語の途中。
        ("ma|(1)", true, Java, "max|(1)"),
        ("ma| (1)", true, CSharp, "max| (1)"),
        ("ma|<Int>()", true, Kotlin, "max|<Int>()"),
        ("ma| { it }", true, Kotlin, "max| { it }"),
        // 呼び出さずに、名前だけを書く所。
        ("a.map(::ma|)", true, Kotlin, "a.map(::max|)"),
        ("nameof(ma|)", true, CSharp, "nameof(max|)"),
        // 同じ関数の括弧の中。手前の `max(` は残す。
        ("max(|)", true, Java, "max(max(|))"),
    ] {
        let candidates = [function("max", takes_arguments)];
        assert_eq!(
            accepted(source, &candidates, language),
            expected,
            "{source}"
        );
    }
}

#[test]
fn only_matching_candidates_are_kept_and_the_import_goes_with_the_chosen_one() {
    let source = "class A { あ Li }";
    let offset = source.find(" }").unwrap();
    let text = Rope::from(source);
    let import = TextEdit::new(Range::default(), "import java.util.List;\n".into());
    let outline = outline(vec![declaration("limit", DeclarationKind::Variable)], &[]);
    let mut asked = Vec::new();
    let seen = std::cell::RefCell::new(&mut asked);
    let items = arranged(
        &offered(&outline, &["class"]),
        source,
        &text,
        offset,
        AssistLanguage::Java,
        |name| {
            seen.borrow_mut().push(name.name);
            Some(import.clone())
        },
    );
    let found: Vec<_> = items.iter().map(|it| it.label.as_str()).collect();
    assert_eq!(found, ["List", "limit"]);
    assert_eq!(items[0].detail.as_deref(), Some("java.util"));
    assert_eq!(items[0].additional_text_edits, Some(vec![import]));
    assert_eq!(
        items[0].text_edit,
        Some(CompletionTextEdit::Edit(TextEdit::new(
            Range::new(Position::new(0, 12), Position::new(0, 14)),
            "List".into()
        )))
    );
    assert_eq!(items[1].additional_text_edits, None);
    assert!(items.iter().all(|it| it.data.is_none()));
    assert_eq!(asked, ["List"]);
}
