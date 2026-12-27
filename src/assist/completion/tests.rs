//! 候補の選び方・並べ方と、入れる文字のテスト。`Outline` と語彙は、手で組み立てて渡す。

use gpui_kit::component::input::Rope;
use lsp_types::{CompletionItemKind, CompletionTextEdit, Position, Range, TextEdit};

use super::{Candidate, arranged, members, names};
use crate::assist::AssistLanguage;
use crate::assist::outline::{Declaration, DeclarationKind, Import, Outline};
use crate::assist::vocabulary::{LibraryKind, LibraryName, StaticMember};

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

fn offered(outline: &Outline, keywords: &[&'static str]) -> Vec<Candidate> {
    let visible: Vec<_> = outline.declarations.iter().collect();
    names(&visible, outline, keywords.iter().copied(), &[LIST], 0)
}

fn labels(candidates: &[Candidate]) -> Vec<&str> {
    candidates.iter().map(|it| it.name.as_str()).collect()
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

fn function(name: &str, takes_arguments: bool) -> Candidate {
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

#[test]
fn a_library_name_that_means_something_else_here_is_not_offered() {
    let declared = outline(vec![declaration("List", DeclarationKind::Type)], &[]);
    let candidates = offered(&declared, &[]);
    assert_eq!(labels(&candidates), ["List"]);
    assert_eq!(candidates[0].library, None);

    let taken = offered(&outline(vec![], &["java.awt.List"]), &[]);
    assert_eq!(labels(&taken), [""; 0]);
    assert_eq!(
        labels(&offered(&outline(vec![], &["java.util.List"]), &[])),
        ["List"]
    );
}

#[test]
fn the_word_being_typed_is_not_offered_as_a_declaration() {
    let outline = outline(vec![declaration("tot", DeclarationKind::Variable)], &[]);
    let visible: Vec<_> = outline.declarations.iter().collect();
    let found = names(&visible, &outline, std::iter::empty(), &[], 1001);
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
    assert_eq!(candidates[0].takes_arguments, None);
    assert_eq!(candidates[1].takes_arguments, Some(true));
}

#[test]
fn static_members_are_offered_only_for_the_library_type() {
    const OF: StaticMember = StaticMember {
        name: "of",
        kind: LibraryKind::Function {
            takes_arguments: true,
        },
    };
    let found = |outline: &Outline| {
        let visible: Vec<_> = outline.declarations.iter().collect();
        members("List", &visible, outline, &[LIST], [OF].into_iter()).len()
    };
    assert_eq!(found(&outline(vec![], &["java.util.List"])), 1);
    assert_eq!(found(&outline(vec![], &["java.awt.List"])), 0);
    let declared = declaration("List", DeclarationKind::Type);
    assert_eq!(found(&outline(vec![declared], &[])), 0);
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
