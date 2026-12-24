//! エディタの編集操作のアクション。何をどう変えるかは [`editing`](crate::editing) が決め、
//! ここでは前面のエディタに反映する。

use std::ops::Range;

use gpui_kit::component::input::{
    EditorState, Enter, GoToDefinition, Position, ShowCompletions, ShowHover, TabSize,
    ToggleCodeActions,
};
use gpui_kit::{
    App, Context, Entity, Focusable as _, InteractiveElement, KeyBinding, Window, actions,
};

use super::{EditorTabs, OpenFile};
use crate::editing::lines::{self, Direction};
use crate::editing::selection::{self, Selections};
use crate::editing::{TextChange, comments, statement};
use crate::languages;
use crate::languages::comments::{CommentSyntax, comment_syntax, language_at};

actions!(
    editor_tabs,
    [
        /// 出ている補完の候補のうち、選んでいるものを入れる。
        AcceptCompletion,
        /// 行に足りない括弧や `;` を補って、次の行に移る。
        CompleteStatement,
        /// 選択のかかる行を、行のコメントにする・戻す。
        ToggleLineComment,
        /// 選択範囲を、範囲のコメントにする・戻す。
        ToggleBlockComment,
        /// 行か選択範囲を複製する。
        DuplicateLine,
        /// 行を削除する。
        DeleteLine,
        /// 行を上へ移す。
        MoveLineUp,
        /// 行を下へ移す。
        MoveLineDown,
        /// 次の行とつなぐ。
        JoinLines,
        /// 下に新しい行を作る。
        StartNewLine,
        /// 上に新しい行を作る。
        StartNewLineBefore,
        /// 大文字と小文字を切り替える。
        ToggleCase,
        /// 選択範囲を 1 段広げる。
        ExpandSelection,
        /// 選択範囲を、広げる前に戻す。
        ShrinkSelection,
        /// ファイルを整形する。プロジェクトのウィンドウが受ける。
        ReformatCode,
        /// カーソルの位置の名前を使っている所を一覧にする。プロジェクトのウィンドウが受ける。
        FindUsages,
        /// 行の番号を尋ねて、そこへ移る。プロジェクトのウィンドウが受ける。
        GoToLine
    ]
);

/// `JetBrains` 系 IDE と同じキーを割り当てる。
pub(super) fn bind_keys(cx: &mut App) {
    // 部品が使っているキー（⌘⌫ など）より優先するよう、部品と同じ深さの文脈に割り当てる。
    // エディタの中の検索欄にも届くが、`change_text` がエディタにフォーカスがあるときだけ受ける。
    let context = Some("EditorTabs > Input");
    let key = |macos: &'static str, other: &'static str| {
        if cfg!(target_os = "macos") {
            macos
        } else {
            other
        }
    };
    cx.bind_keys([
        KeyBinding::new(
            key("cmd-shift-enter", "ctrl-shift-enter"),
            CompleteStatement,
            context,
        ),
        KeyBinding::new(key("cmd-alt-l", "ctrl-alt-l"), ReformatCode, context),
        KeyBinding::new(key("cmd-/", "ctrl-/"), ToggleLineComment, context),
        KeyBinding::new(
            key("cmd-alt-/", "ctrl-shift-/"),
            ToggleBlockComment,
            context,
        ),
        KeyBinding::new(key("cmd-b", "ctrl-b"), GoToDefinition, context),
        KeyBinding::new("alt-f7", FindUsages, context),
        KeyBinding::new("tab", AcceptCompletion, context),
        KeyBinding::new("ctrl-space", ShowCompletions, context),
        // macOS は、既定で ⌃Space を入力ソースの切り替えに使う。
        KeyBinding::new("alt-escape", ShowCompletions, context),
        KeyBinding::new("alt-enter", ToggleCodeActions, context),
        KeyBinding::new("f1", ShowHover, context),
        KeyBinding::new(key("ctrl-j", "ctrl-q"), ShowHover, context),
        KeyBinding::new(key("cmd-d", "ctrl-d"), DuplicateLine, context),
        // JetBrains の Ctrl+Y は、macOS 以外の部品がやり直しに使っている。
        KeyBinding::new(key("cmd-backspace", "ctrl-shift-k"), DeleteLine, context),
        KeyBinding::new("alt-shift-up", MoveLineUp, context),
        KeyBinding::new("alt-shift-down", MoveLineDown, context),
        KeyBinding::new("ctrl-shift-j", JoinLines, context),
        KeyBinding::new("shift-enter", StartNewLine, context),
        KeyBinding::new(
            key("cmd-alt-enter", "ctrl-alt-enter"),
            StartNewLineBefore,
            context,
        ),
        KeyBinding::new(key("cmd-shift-u", "ctrl-shift-u"), ToggleCase, context),
        KeyBinding::new("alt-up", ExpandSelection, context),
        KeyBinding::new("alt-down", ShrinkSelection, context),
        KeyBinding::new(key("cmd-l", "ctrl-g"), GoToLine, context),
    ]);
}

/// 編集操作に渡す、前面のファイルの状態。
struct Editing<'a> {
    text: &'a str,
    /// すべてのカーソルの選択範囲。最後に置いたものが先頭。
    selections: Vec<Range<usize>>,
    /// `selections` と同じ順の、カーソルの位置。
    cursors: Vec<usize>,
    language: &'static str,
    /// 1 段の字下げ。
    unit: &'a str,
}

impl Editing<'_> {
    fn language_at(&self, offset: usize) -> &'static str {
        language_at(self.language, self.text, offset)
    }

    fn comment_syntax_at(&self, offset: usize) -> CommentSyntax {
        comment_syntax(self.language_at(offset))
    }
}

impl EditorTabs {
    /// 編集操作のアクションを受ける。
    pub(super) fn on_edit_actions<E: InteractiveElement>(element: E, cx: &Context<Self>) -> E {
        element
            .on_action(cx.listener(|this, _: &AcceptCompletion, window, cx| {
                this.accept_completion(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CompleteStatement, window, cx| {
                this.change_text(window, cx, |editing| {
                    statement::complete(
                        editing.text,
                        &editing.cursors,
                        |offset| editing.language_at(offset),
                        editing.unit,
                    )
                });
            }))
            .on_action(cx.listener(|this, _: &ToggleLineComment, window, cx| {
                this.change_text(window, cx, |editing| {
                    comments::toggle_lines(editing.text, &editing.selections, |offset| {
                        editing.comment_syntax_at(offset)
                    })
                });
            }))
            .on_action(cx.listener(|this, _: &ToggleBlockComment, window, cx| {
                this.change_text(window, cx, |editing| {
                    comments::toggle_block(editing.text, &editing.selections, |offset| {
                        editing.comment_syntax_at(offset)
                    })
                });
            }))
            .on_action(cx.listener(|this, _: &DuplicateLine, window, cx| {
                this.change_text(window, cx, |editing| {
                    lines::duplicate(editing.text, &editing.selections)
                });
            }))
            .on_action(cx.listener(|this, _: &DeleteLine, window, cx| {
                this.change_text(window, cx, |editing| {
                    lines::delete(editing.text, &editing.selections)
                });
            }))
            .on_action(cx.listener(|this, _: &MoveLineUp, window, cx| {
                this.change_text(window, cx, |editing| {
                    lines::shift(editing.text, &editing.selections, Direction::Up)
                });
            }))
            .on_action(cx.listener(|this, _: &MoveLineDown, window, cx| {
                this.change_text(window, cx, |editing| {
                    lines::shift(editing.text, &editing.selections, Direction::Down)
                });
            }))
            .on_action(cx.listener(|this, _: &JoinLines, window, cx| {
                this.change_text(window, cx, |editing| {
                    lines::join(editing.text, &editing.selections)
                });
            }))
            .on_action(cx.listener(|this, _: &StartNewLine, window, cx| {
                this.change_text(window, cx, |editing| {
                    lines::open_below(editing.text, &editing.cursors, editing.unit)
                });
            }))
            .on_action(cx.listener(|this, _: &StartNewLineBefore, window, cx| {
                this.change_text(window, cx, |editing| {
                    lines::open_above(editing.text, &editing.cursors)
                });
            }))
            .on_action(cx.listener(|this, _: &ToggleCase, window, cx| {
                this.change_text(window, cx, |editing| {
                    lines::toggle_case(editing.text, &editing.selections)
                });
            }))
            .on_action(cx.listener(|this, _: &ExpandSelection, window, cx| {
                this.expand_selection(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShrinkSelection, window, cx| {
                this.shrink_selection(window, cx);
            }))
    }

    /// 補完の候補が出ていれば、選んでいるものを入れる。出ていなければ、キーを部品（字下げ）に任せる。
    fn accept_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.active_file().is_some_and(|file| {
            file.state.focus_handle(cx).is_focused(window)
                && file.state.read(cx).completion_menu_state().open
        });
        if open {
            // 選んでいる候補は部品の中にしかないので、確定のキー（Enter）として渡す。
            window.dispatch_action(
                Box::new(Enter {
                    secondary: false,
                    shift: false,
                }),
                cx,
            );
        } else {
            cx.propagate();
        }
    }

    /// 編集操作を受ける、前面のファイル。
    fn editable_file(&self, window: &Window, cx: &App) -> Option<&OpenFile> {
        // エディタの中の検索欄で打ったキーは、検索欄に任せる。変換中の文字は、確定するまで触らない。
        self.active_file().filter(|file| {
            file.state.focus_handle(cx).is_focused(window) && !file.state.read(cx).is_composing()
        })
    }

    fn expand_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.editable_file(window, cx) else {
            cx.propagate();
            return;
        };
        let state = file.state.clone();
        let language = languages::language_for(&file.path);
        let before = state.read(cx).selections();
        let ranges: Vec<_> = before.iter().map(|(range, _)| range.clone()).collect();
        let text = state.read(cx).text().to_string();
        let Some(expanded) = selection::expand(&text, &ranges, language) else {
            return;
        };
        let expanded = expanded.into_iter().map(|range| (range, false)).collect();
        let after = select(&state, expanded, cx);
        if let Some(file) = self.file_of(&state) {
            file.expansions.expanded(before, after);
        }
    }

    fn shrink_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.editable_file(window, cx) else {
            cx.propagate();
            return;
        };
        let state = file.state.clone();
        if let Some(selections) = self
            .file_of(&state)
            .and_then(|file| file.expansions.shrink())
        {
            select(&state, selections, cx);
        }
    }

    /// 前面のエディタに `change` の変更を行う。1 度に取り消せる。
    fn change_text(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&Editing) -> Option<TextChange>,
    ) {
        let Some(file) = self.editable_file(window, cx) else {
            cx.propagate();
            return;
        };
        let state = file.state.clone();
        let language = languages::language_for(&file.path);
        let unit = indent_unit(file.tab_size);
        state.update(cx, |state, cx| {
            let text = state.text().to_string();
            let selections = state.selections();
            let cursors = selections.iter().map(
                |(range, reversed)| {
                    if *reversed { range.start } else { range.end }
                },
            );
            let change = change(&Editing {
                text: &text,
                cursors: cursors.collect(),
                selections: selections.into_iter().map(|(range, _)| range).collect(),
                language,
                unit: &unit,
            });
            if let Some(change) = change {
                apply(state, change, window, cx);
            }
        });
    }

    /// 整形などで得た `text` を、`state` の中身にする。変わる部分だけを置き換え、カーソルと
    /// スクロールの位置を保つ。中身が `before` から変わっていたら、何もせず `false` を返す。
    pub fn replace_text(
        state: &Entity<EditorState>,
        before: &str,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        state.update(cx, |state, cx| {
            if state.is_composing() || *state.text() != *before {
                return false;
            }
            if let Some(change) = TextChange::between(before, text, state.cursor()) {
                let scroll = state.scroll_offset();
                apply(state, change, window, cx);
                state.set_scroll_offset(scroll, cx);
            }
            true
        })
    }

    /// [`Self::replace_text`] と同じ。選択範囲だけの整形のためのもので、カーソルだけでなく、
    /// すべての選択とその向きを保つ。
    pub fn replace_text_keeping_selections(
        state: &Entity<EditorState>,
        before: &str,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let selections = state.update(cx, |state, cx| {
            if state.is_composing() || *state.text() != *before {
                return None;
            }
            let selections = state.selections();
            let ranges: Vec<_> = selections.iter().map(|(range, _)| range.clone()).collect();
            let Some(change) = TextChange::keeping_selections(before, text, &ranges) else {
                return Some(selections);
            };
            let reversed = selections.iter().map(|(_, reversed)| *reversed);
            let after = change.selections.iter().cloned().zip(reversed).collect();
            let scroll = state.scroll_offset();
            apply(state, change, window, cx);
            state.set_scroll_offset(scroll, cx);
            Some(after)
        });
        let Some(selections) = selections else {
            return false;
        };
        select(state, selections, cx);
        true
    }
}

/// 見えている所を動かさずに選択を変え、部品が整えた後の選択を返す。
fn select(state: &Entity<EditorState>, selections: Selections, cx: &mut App) -> Selections {
    state.update(cx, |state, cx| {
        let scroll = state.scroll_offset();
        state.set_selections(selections, cx);
        state.set_scroll_offset(scroll, cx);
        state.selections()
    })
}

pub(super) fn apply(
    state: &mut EditorState,
    change: TextChange,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    state.begin_undo_group();
    // 後ろから置き換えれば、残りの位置はずれない。
    for edit in change.edits.into_iter().rev() {
        state.set_selected_range(edit.range, cx);
        state.replace(edit.text, window, cx);
    }
    let selections = change.selections.into_iter();
    // 重なった選択は、部品が 1 つにまとめる。
    state.set_selections(selections.map(|range| (range, false)).collect(), cx);
    state.end_undo_group();
    cx.notify();
}

fn indent_unit(tab_size: TabSize) -> String {
    if tab_size.hard_tabs {
        "\t".to_owned()
    } else {
        " ".repeat(tab_size.tab_size)
    }
}

/// `行` か `行:列`（どちらも 1 から数える）の位置。
pub fn parse_position(text: &str) -> Option<Position> {
    let number = |text: &str| text.trim().parse::<u32>().ok()?.checked_sub(1);
    match text.split_once(':') {
        Some((line, "")) => Some(Position::new(number(line)?, 0)),
        Some((line, column)) => Some(Position::new(number(line)?, number(column)?)),
        None => Some(Position::new(number(text)?, 0)),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui_kit::component::input::{EditorState, Undo};
    use gpui_kit::{
        Action, AnyWindowHandle, AppContext as _, Entity, Focusable as _, TestAppContext, px,
    };

    use super::{
        CompleteStatement, DeleteLine, DuplicateLine, JoinLines, MoveLineDown, MoveLineUp,
        StartNewLine, StartNewLineBefore, ToggleBlockComment, ToggleCase, ToggleLineComment,
    };
    use crate::editing::selection::Selections;
    use crate::editor_tabs::tests::{open_file, press, render, setup, type_text};

    const TEXT: &str = "aa\nbb\ncc\ndd\nee\n";

    fn state(cx: &TestAppContext, editor: &Entity<EditorState>) -> (String, Vec<usize>) {
        cx.read(|cx| {
            let editor = editor.read(cx);
            let mut cursors: Vec<usize> = editor
                .selections()
                .into_iter()
                .map(|(range, _)| {
                    assert!(range.is_empty(), "選択が残っている: {range:?}");
                    range.start
                })
                .collect();
            cursors.sort_unstable();
            (editor.value().to_string(), cursors)
        })
    }

    #[gpui_kit::test]
    async fn every_cursor_is_edited_and_restored_by_one_undo(cx: &mut TestAppContext) {
        // 2 行目と 4 行目の、1 文字目の後ろ。
        const CURSORS: [usize; 2] = [4, 10];
        let cases: [(&dyn Action, &str, &[usize]); 11] = [
            (&DuplicateLine, "aa\nbb\nbb\ncc\ndd\ndd\nee\n", &[7, 16]),
            (&DeleteLine, "aa\ncc\nee\n", &[4, 7]),
            (&MoveLineUp, "bb\naa\ndd\ncc\nee\n", &[1, 7]),
            (&MoveLineDown, "aa\ncc\nbb\nee\ndd\n", &[7, 13]),
            (&JoinLines, "aa\nbb cc\ndd ee\n", &[5, 11]),
            (&StartNewLine, "aa\nbb\n\ncc\ndd\n\nee\n", &[6, 13]),
            (&StartNewLineBefore, "aa\n\nbb\ncc\n\ndd\nee\n", &[3, 10]),
            (&ToggleCase, "aa\nBB\ncc\nDD\nee\n", &[4, 10]),
            (&ToggleLineComment, "aa\n// bb\ncc\n// dd\nee\n", &[10, 19]),
            (
                &ToggleBlockComment,
                "aa\n/* bb */\ncc\n/* dd */\nee\n",
                &[7, 19],
            ),
            (&CompleteStatement, "aa\nbb;\n\ncc\ndd;\n\nee\n", &[7, 15]),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.rs");
        fs::write(&path, TEXT).unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        let editor = cx.read(|cx| tabs.read(cx).active_file().unwrap().state.clone());

        for (action, text, cursors) in cases {
            cx.update_window(handle, |_, window, cx| {
                editor.update(cx, |editor, cx| {
                    editor.focus(window, cx);
                    // 最後に置いたカーソルが、後ろにあるとき。
                    let selections = CURSORS.iter().rev().map(|at| (*at..*at, false));
                    editor.set_selections(selections.collect(), cx);
                });
            })
            .unwrap();
            render(cx, handle);

            let dispatch = |cx: &mut TestAppContext, action: &dyn Action| {
                cx.update_window(handle, |_, window, cx| {
                    let focus = editor.focus_handle(cx);
                    focus.dispatch_action(action, window, cx);
                })
                .unwrap();
                cx.run_until_parked();
                render(cx, handle);
            };
            dispatch(cx, action);
            let expected = (text.to_owned(), cursors.to_vec());
            assert_eq!(state(cx, &editor), expected, "{}", action.name());

            dispatch(cx, &Undo);
            let expected = (TEXT.to_owned(), CURSORS.to_vec());
            assert_eq!(state(cx, &editor), expected, "{} の取り消し", action.name());
        }
    }

    /// `text` のファイルを開き、`cursors` にカーソルを置く。先頭が、最後に置いたカーソル。
    async fn open_with_cursors(
        cx: &mut TestAppContext,
        text: &str,
        cursors: &[usize],
    ) -> (tempfile::TempDir, AnyWindowHandle, Entity<EditorState>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.rs");
        fs::write(&path, text).unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        let editor = cx.read(|cx| tabs.read(cx).active_file().unwrap().state.clone());
        cx.update_window(handle, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.focus(window, cx);
                let selections = cursors.iter().map(|at| (*at..*at, false));
                editor.set_selections(selections.collect(), cx);
            });
        })
        .unwrap();
        render(cx, handle);
        (dir, handle, editor)
    }

    fn selections(cx: &TestAppContext, editor: &Entity<EditorState>) -> Selections {
        cx.read(|cx| editor.read(cx).selections())
    }

    #[gpui_kit::test]
    async fn shrinking_restores_every_cursor_merged_while_expanding(cx: &mut TestAppContext) {
        let (_dir, handle, editor) = open_with_cursors(cx, "f(aa, bb);\ng();\n", &[7, 3]).await;
        let mut steps = vec![selections(cx, &editor)];
        for _ in 0..6 {
            press(cx, handle, "alt-up");
            steps.push(selections(cx, &editor));
        }
        assert_eq!(steps[1], [(6..8, false), (2..4, false)]);
        assert_eq!(steps[2], [(2..8, false)]);
        assert_eq!(steps[6], [(0..16, false)]);

        // 全体まで広げた後の 1 段は、履歴に残らない。
        press(cx, handle, "alt-up");
        for step in steps.iter().rev().skip(1) {
            press(cx, handle, "alt-down");
            assert_eq!(selections(cx, &editor), *step);
        }
        press(cx, handle, "alt-down");
        assert_eq!(selections(cx, &editor), steps[0]);
    }

    #[gpui_kit::test]
    async fn moving_or_editing_forgets_the_expansions(cx: &mut TestAppContext) {
        let (_dir, handle, editor) = open_with_cursors(cx, "f(aa, bb);\n", &[3]).await;
        press(cx, handle, "alt-up");
        press(cx, handle, "right");
        press(cx, handle, "alt-down");
        assert_eq!(selections(cx, &editor), [(4..4, false)]);

        // 動かした後に同じ範囲を選び直しても、前の履歴には戻らない。
        press(cx, handle, "shift-left");
        press(cx, handle, "shift-left");
        let selected = selections(cx, &editor);
        assert_eq!(selected, [(2..4, true)]);
        press(cx, handle, "alt-down");
        assert_eq!(selections(cx, &editor), selected);

        // 戻すときは、選択の向きも戻す。
        press(cx, handle, "alt-up");
        press(cx, handle, "alt-down");
        assert_eq!(selections(cx, &editor), selected);

        press(cx, handle, "alt-up");
        type_text(cx, handle, "x");
        let typed = selections(cx, &editor);
        press(cx, handle, "alt-down");
        assert_eq!(selections(cx, &editor), typed);
    }

    #[gpui_kit::test]
    async fn expanding_to_a_long_file_keeps_the_view_in_place(cx: &mut TestAppContext) {
        let text = "aa\n".repeat(500);
        let (_dir, handle, editor) = open_with_cursors(cx, &text, &[750]).await;
        render(cx, handle);
        let scroll = |cx: &TestAppContext| cx.read(|cx| editor.read(cx).scroll_offset());
        let before = scroll(cx);
        assert!(before.y < px(0.), "スクロールしていない: {before:?}");

        press(cx, handle, "alt-up");
        press(cx, handle, "alt-up");
        press(cx, handle, "alt-up");
        render(cx, handle);
        assert_eq!(selections(cx, &editor), [(0..text.len(), false)]);
        assert_eq!(scroll(cx), before);

        press(cx, handle, "alt-down");
        render(cx, handle);
        assert_eq!(scroll(cx), before);
    }
}
