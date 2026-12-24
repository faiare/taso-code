//! エディタの編集操作のアクション。何をどう変えるかは [`editing`](crate::editing) が決め、
//! ここでは前面のエディタに反映する。

use std::ops::Range;

use gpui_kit::component::input::{
    EditorState, Enter, GoToDefinition, Position, ShowCompletions, ShowHover, TabSize,
};
use gpui_kit::{
    App, Context, Entity, Focusable as _, InteractiveElement, KeyBinding, Window, actions,
};

use super::EditorTabs;
use crate::editing::lines::{self, Direction};
use crate::editing::{TextChange, comments, statement};
use crate::languages;
use crate::languages::comments::{comment_syntax, language_at};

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
        /// ファイルを整形する。プロジェクトのウィンドウが受ける。
        ReformatCode,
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
        KeyBinding::new("tab", AcceptCompletion, context),
        KeyBinding::new("ctrl-space", ShowCompletions, context),
        // macOS は、既定で ⌃Space を入力ソースの切り替えに使う。
        KeyBinding::new("alt-escape", ShowCompletions, context),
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
        KeyBinding::new(key("cmd-l", "ctrl-g"), GoToLine, context),
    ]);
}

/// 編集操作に渡す、前面のファイルの状態。
struct Editing<'a> {
    text: &'a str,
    selection: Range<usize>,
    cursor: usize,
    language: &'static str,
    /// 1 段の字下げ。
    unit: &'a str,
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
                    let language = language_at(editing.language, editing.text, editing.cursor);
                    Some(statement::complete(
                        editing.text,
                        editing.cursor,
                        language,
                        editing.unit,
                    ))
                });
            }))
            .on_action(cx.listener(|this, _: &ToggleLineComment, window, cx| {
                this.change_text(window, cx, |editing| {
                    let language =
                        language_at(editing.language, editing.text, editing.selection.start);
                    comments::toggle_lines(
                        editing.text,
                        &editing.selection,
                        comment_syntax(language),
                    )
                });
            }))
            .on_action(cx.listener(|this, _: &ToggleBlockComment, window, cx| {
                this.change_text(window, cx, |editing| {
                    let language =
                        language_at(editing.language, editing.text, editing.selection.start);
                    comments::toggle_block(
                        editing.text,
                        &editing.selection,
                        comment_syntax(language),
                    )
                });
            }))
            .on_action(cx.listener(|this, _: &DuplicateLine, window, cx| {
                this.change_text(window, cx, |editing| {
                    Some(lines::duplicate(editing.text, &editing.selection))
                });
            }))
            .on_action(cx.listener(|this, _: &DeleteLine, window, cx| {
                this.change_text(window, cx, |editing| {
                    Some(lines::delete(editing.text, &editing.selection))
                });
            }))
            .on_action(cx.listener(|this, _: &MoveLineUp, window, cx| {
                this.change_text(window, cx, |editing| {
                    lines::shift(editing.text, &editing.selection, Direction::Up)
                });
            }))
            .on_action(cx.listener(|this, _: &MoveLineDown, window, cx| {
                this.change_text(window, cx, |editing| {
                    lines::shift(editing.text, &editing.selection, Direction::Down)
                });
            }))
            .on_action(cx.listener(|this, _: &JoinLines, window, cx| {
                this.change_text(window, cx, |editing| {
                    lines::join(editing.text, &editing.selection)
                });
            }))
            .on_action(cx.listener(|this, _: &StartNewLine, window, cx| {
                this.change_text(window, cx, |editing| {
                    Some(lines::open_below(
                        editing.text,
                        editing.cursor,
                        editing.unit,
                    ))
                });
            }))
            .on_action(cx.listener(|this, _: &StartNewLineBefore, window, cx| {
                this.change_text(window, cx, |editing| {
                    Some(lines::open_above(editing.text, editing.cursor))
                });
            }))
            .on_action(cx.listener(|this, _: &ToggleCase, window, cx| {
                this.change_text(window, cx, |editing| {
                    lines::toggle_case(editing.text, &editing.selection)
                });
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

    /// 前面のエディタに `change` の変更を行う。1 度に取り消せる。カーソルが複数あれば、
    /// 最後に置いたものだけを使う。
    fn change_text(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&Editing) -> Option<TextChange>,
    ) {
        let Some(file) = self.active_file() else {
            cx.propagate();
            return;
        };
        let state = file.state.clone();
        // エディタの中の検索欄で打ったキーは、検索欄に任せる。変換中の文字は、確定するまで触らない。
        if !state.focus_handle(cx).is_focused(window) || state.read(cx).is_composing() {
            cx.propagate();
            return;
        }
        let language = languages::language_for(&file.path);
        let unit = indent_unit(file.tab_size);
        state.update(cx, |state, cx| {
            let text = state.text().to_string();
            let change = change(&Editing {
                text: &text,
                selection: state.selected_range(),
                cursor: state.cursor(),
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
}

fn apply(
    state: &mut EditorState,
    change: TextChange,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    state.begin_undo_group();
    state.set_selected_range(change.range, cx);
    state.replace(change.text, window, cx);
    state.set_selected_range(change.selection, cx);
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
