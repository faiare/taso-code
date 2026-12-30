use std::path::Path;

use gpui_kit::component::input::{EditorState, InputEditsEvent, Position, Rope};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, Render, Subscription, TestAppContext, Window,
    div,
};

use super::{Bookmark, BookmarkStore, Bookmarks, SavedBookmarks};
use crate::project_states::ProjectState as _;

const PATH: &str = "/p/a.rs";

fn new(cx: &mut TestAppContext) -> Entity<Bookmarks> {
    cx.update(|cx| {
        BookmarkStore::init_with_file(None, cx);
        cx.new(|cx| Bookmarks::new("/p".into(), cx))
    })
}

fn lines(bookmarks: &Entity<Bookmarks>, cx: &TestAppContext) -> Vec<(u32, String)> {
    bookmarks.read_with(cx, |bookmarks, _| {
        let items = bookmarks.of(Path::new(PATH)).iter();
        items.map(|it| (it.line, it.text.clone())).collect()
    })
}

/// 本物のエディタの編集を、ブックマークに伝えるビュー。
struct Editing {
    editor: Entity<EditorState>,
    _edits: Subscription,
}

impl Render for Editing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// `before` を、`edits`（置き換えるバイトの範囲と文）の順に直した後の、`line` 行のブックマーク。
fn after(
    cx: &mut TestAppContext,
    before: &str,
    line: u32,
    by_disk: bool,
    edits: &[(std::ops::Range<usize>, &str)],
) -> Vec<(u32, String)> {
    cx.update(gpui_kit::init);
    let bookmarks = new(cx);
    let row = usize::try_from(line).unwrap() - 1;
    let text = before.split('\n').nth(row).unwrap().trim().to_owned();
    bookmarks.update(cx, |bookmarks, cx| {
        bookmarks.toggle(Path::new(PATH), line, text, cx);
        bookmarks.set_reloading(Path::new(PATH), by_disk);
    });
    let window = cx.add_window(|window, cx| {
        let editor = cx.new(|cx| EditorState::new(window, cx).default_value(before.to_owned()));
        let edits = cx.subscribe(&editor, {
            let bookmarks = bookmarks.clone();
            move |_, _, event: &InputEditsEvent, cx| {
                bookmarks.update(cx, |it, cx| it.edited(Path::new(PATH), event, cx));
            }
        });
        Editing {
            editor,
            _edits: edits,
        }
    });
    // 1 度の更新の中で続けて直しても、それぞれの直後の本文で追う。
    window
        .update(cx, |view, window, cx| {
            view.editor.update(cx, |editor, cx| {
                for (range, text) in edits {
                    editor.set_selected_range(range.clone(), cx);
                    editor.replace((*text).to_owned(), window, cx);
                }
            });
        })
        .unwrap();
    cx.run_until_parked();
    lines(&bookmarks, cx)
}

#[gpui_kit::test]
fn a_bookmark_follows_its_line_through_edits(cx: &mut TestAppContext) {
    let text = "one\ntwo\nthree\nfour\n";
    for (edits, expected) in [
        // 上に足す・上を消す。
        (vec![(0..0, "x\ny\n")], Some((5, "three"))),
        (vec![(0..4, "")], Some((2, "three"))),
        // 行の中を直すと、新しい文を覚える。
        (vec![(8..8, "// ")], Some((3, "// three"))),
        // 行を分けると、始まりの側に残る。
        (vec![(10..10, "\n")], Some((3, "th"))),
        // 行の入れ替えに付いていく。
        (vec![(4..13, "three\ntwo")], Some((2, "three"))),
        // まとめて書き換えた中でも、同じ文の行を指す。
        (vec![(0..18, "1\n2\n3\n4\n  three\n5")], Some((5, "three"))),
        // 行ごと消すと、外れる。
        (vec![(8..14, "")], None),
        // 続けて直す。
        (
            vec![(8..8, "a"), (0..0, "\n"), (1..1, "\n")],
            Some((5, "athree")),
        ),
    ] {
        let expected: Vec<_> = expected
            .into_iter()
            .map(|(line, text): (u32, &str)| (line, text.to_owned()))
            .collect();
        assert_eq!(after(cx, text, 3, false, &edits), expected, "{edits:?}");
    }
}

#[gpui_kit::test]
fn a_line_removed_on_disk_keeps_its_bookmark_until_it_comes_back(cx: &mut TestAppContext) {
    let kept = after(cx, "one\ntwo\nthree\nfour\n", 3, true, &[(4..14, "")]);
    assert_eq!(kept, [(2, "three".to_owned())]);
    let edits = [(4..14, ""), (0..0, "0\n"), (6..6, "a\nthree\n")];
    let back = after(cx, "one\ntwo\nthree\nfour\n", 3, true, &edits);
    assert_eq!(back, [(4, "three".to_owned())]);
    // 残していた行のすぐ上に戻っても、見つける。
    let edits = [(4..14, ""), (0..2, "0\none\ntwo\nthree\non")];
    let back = after(cx, "one\ntwo\nthree\nfour\n", 3, true, &edits);
    assert_eq!(back, [(4, "three".to_owned())]);
}

#[gpui_kit::test]
fn a_file_changed_while_closed_is_matched_by_the_text(cx: &mut TestAppContext) {
    let bookmarks = new(cx);
    let path = Path::new(PATH);
    bookmarks.update(cx, |bookmarks, cx| {
        bookmarks.toggle(path, 2, "b".into(), cx);
        bookmarks.toggle(path, 4, "gone".into(), cx);
        bookmarks.toggle(path, 5, String::new(), cx);
        bookmarks.opened(path, &Rope::from("x\ny\na\n\tb\nc\n"), cx);
    });
    let expected = [(4, "b"), (4, "gone"), (5, "")].map(|(line, text)| (line, text.to_owned()));
    assert_eq!(lines(&bookmarks, cx), expected);

    // 行を外すと、そこに残していたものも外れる。
    bookmarks.update(cx, |bookmarks, cx| {
        bookmarks.toggle(path, 4, "b".into(), cx);
    });
    assert_eq!(lines(&bookmarks, cx), [(5, String::new())]);
}

#[gpui_kit::test]
fn bookmarks_follow_moved_and_removed_files_and_are_remembered(cx: &mut TestAppContext) {
    let bookmarks = new(cx);
    bookmarks.update(cx, |bookmarks, cx| {
        bookmarks.toggle(Path::new("/p/src/a.rs"), 1, "moved".into(), cx);
        bookmarks.toggle(Path::new("/p/lib/a.rs"), 9, "overwritten".into(), cx);
        bookmarks.toggle(Path::new("/p/b.rs"), 2, "b".into(), cx);
        bookmarks.renamed(Path::new("/p/src"), Path::new("/p/lib"), cx);
    });
    let files = |bookmarks: &Entity<Bookmarks>, cx: &TestAppContext| {
        bookmarks.read_with(cx, |bookmarks, _| {
            let files = bookmarks.files();
            files
                .map(|(path, items)| (path.display().to_string(), items[0].text.clone()))
                .collect::<Vec<_>>()
        })
    };
    let expected = [("/p/b.rs", "b"), ("/p/lib/a.rs", "moved")];
    let expected = expected.map(|(path, text)| (path.to_owned(), text.to_owned()));
    assert_eq!(files(&bookmarks, cx), expected);
    let reopened = cx.update(|cx| cx.new(|cx| Bookmarks::new("/p".into(), cx)));
    assert_eq!(files(&reopened, cx), expected);

    bookmarks.update(cx, |bookmarks, cx| {
        bookmarks.forget(|path| path.starts_with("/p/lib"), cx);
    });
    assert_eq!(files(&bookmarks, cx), expected[..1]);
}

#[test]
fn saved_bookmarks_round_trip_through_one_line() {
    let mut saved = SavedBookmarks::default();
    let text = "a\t== \"b\"\u{2028}".to_owned();
    saved.set(Path::new("/p/with\ttab"), vec![Bookmark { line: 3, text }]);
    let text = saved.serialize();
    assert!(!text.contains(['\t', '\n']));
    assert_eq!(SavedBookmarks::parse(&[&text]), Some(saved));
}

#[test]
fn a_chosen_bookmark_points_at_the_start_of_its_text() {
    let open = |line, text: &str| super::panel::OpenBookmark {
        path: PATH.into(),
        bookmark: Bookmark {
            line,
            text: text.to_owned(),
        },
        tenure: crate::editor_tabs::Tenure::Tentative,
    };
    let text = Rope::from("a\n\n  b\n");
    assert_eq!(open(1, "b").position_in(&text), Position::new(2, 2));
    assert_eq!(open(99, "gone").position_in(&text), Position::new(3, 0));
}
