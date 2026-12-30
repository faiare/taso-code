//! カーソルの位置と同じシンボルを使っている所の背景に、色を付ける。

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{
    EditorState, RangeDecoration, RangeDecorationCollection, RangeDecorationStyle, Rope,
    RopeExt as _,
};
use gpui_kit::{App, Context, Entity, Task};

use super::EditorTabs;
use super::servers::SETTLE_DELAY;
use crate::lsp::{LanguageServers, Occurrence};

/// 読むだけの所と、書き換えている所の背景の濃さ。文字の読みやすさを損なわないよう、文字の色を薄く敷く。
const READ_OPACITY: f32 = 0.12;
const WRITE_OPACITY: f32 = 0.22;

/// 1 つのファイルの、同じシンボルの強調。
#[derive(Default)]
pub(super) struct Occurrences {
    /// 初めて出すときに作る。
    marks: Option<RangeDecorationCollection>,
    /// 最後に見たカーソルの位置。シンボルの上になければ `None`。
    cursor: Option<usize>,
    /// 尋ねている途中。落とすと取りやめる。
    asking: Option<Task<()>>,
}

impl Occurrences {
    pub(super) fn clear(&mut self, cx: &mut App) {
        self.cursor = None;
        self.asking = None;
        if let Some(marks) = &self.marks {
            marks.clear(cx);
        }
    }

    /// `cursor` が、いま強調している所の上にあるか。
    fn covers(&self, cursor: usize, cx: &App) -> bool {
        self.marks.as_ref().is_some_and(|marks| {
            marks
                .get_ranges(cx)
                .iter()
                .any(|range| (range.start..=range.end).contains(&cursor))
        })
    }

    fn is_shown(&self, cx: &App) -> bool {
        self.marks
            .as_ref()
            .is_some_and(|marks| !marks.get_ranges(cx).is_empty())
    }
}

/// 名前の上にある、ただ 1 つのカーソルの位置。選択しているか、複数あれば `None`。
fn lone_cursor(editor: &EditorState) -> Option<usize> {
    let selections = editor.selections();
    let [(range, _)] = selections.as_slice() else {
        return None;
    };
    (range.is_empty() && touches_name(editor.text(), range.start)).then_some(range.start)
}

/// `offset` の前か後ろが、名前の文字か。空白や記号の上では尋ねない。
fn touches_name(text: &Rope, offset: usize) -> bool {
    let is_name = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '$');
    text.char_at(offset).is_some_and(is_name)
        || text
            .slice(..offset)
            .chars_at(offset)
            .reversed()
            .next()
            .is_some_and(is_name)
}

impl EditorTabs {
    /// カーソルが動いていれば、落ち着いてから尋ねる。
    pub(super) fn follow_cursor(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        let editor = state.read(cx);
        // 変換している間の本文は、まだ決まっていない。
        let cursor = lone_cursor(editor).filter(|_| !editor.is_composing());
        let Some(file) = self.file_of(state) else {
            return;
        };
        if file.answers.occurrences.cursor == cursor {
            return;
        }
        let Some(cursor) = cursor else {
            file.answers.occurrences.clear(cx);
            return;
        };
        if file.answers.occurrences.covers(cursor, cx) {
            // 同じシンボルの上を動いただけ。
            file.answers.occurrences.cursor = Some(cursor);
            return;
        }
        file.answers.occurrences.clear(cx);
        file.answers.occurrences.cursor = Some(cursor);
        self.ask_occurrences(state, cx);
    }

    /// 何も出していなければ、尋ね直す。
    pub(super) fn retry_occurrences(
        &mut self,
        state: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        self.follow_cursor(state, cx);
        let is_wanted = self.file_of(state).is_some_and(|file| {
            let occurrences = &file.answers.occurrences;
            occurrences.cursor.is_some()
                && occurrences.asking.is_none()
                && !occurrences.is_shown(cx)
        });
        if is_wanted {
            self.ask_occurrences(state, cx);
        }
    }

    fn ask_occurrences(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        if !self.is_front(state) {
            return;
        }
        // 待つ間に持ち続けると、アプリを終えるときにサーバーを止められない。
        let Some(servers) = self
            .servers
            .as_ref()
            .map(|source| source.servers.downgrade())
        else {
            return;
        };
        let editor = state.clone();
        let asking = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE_DELAY).await;
            let Ok(finding) =
                servers.update(cx, |_, cx| LanguageServers::occurrences(editor.clone(), cx))
            else {
                return;
            };
            let found = finding.await.unwrap_or_default();
            this.update(cx, |this, cx| this.show_occurrences(&editor, &found, cx))
                .ok();
        });
        if let Some(file) = self.file_of(state) {
            file.answers.occurrences.asking = Some(asking);
        }
    }

    fn show_occurrences(
        &mut self,
        state: &Entity<EditorState>,
        found: &[Occurrence],
        cx: &mut Context<Self>,
    ) {
        let color = cx.theme().foreground;
        let Some(file) = self.file_of(state) else {
            return;
        };
        file.answers.occurrences.asking = None;
        let decorations = found
            .iter()
            .map(|occurrence| {
                let opacity = if occurrence.writes {
                    WRITE_OPACITY
                } else {
                    READ_OPACITY
                };
                RangeDecoration::new(occurrence.range.clone())
                    .with_style(RangeDecorationStyle::Fill)
                    .with_color(color.opacity(opacity))
            })
            .collect::<Vec<_>>();
        if let Some(marks) = &file.answers.occurrences.marks {
            marks.set(decorations, cx);
        } else if !decorations.is_empty() {
            file.answers.occurrences.marks = Some(state.update(cx, |state, cx| {
                state.create_range_decorations_collection(decorations, cx)
            }));
        }
    }

    /// `state` で強調している範囲。
    #[cfg(test)]
    pub(crate) fn occurrence_ranges(
        &mut self,
        state: &Entity<EditorState>,
        cx: &App,
    ) -> Vec<std::ops::Range<usize>> {
        self.file_of(state)
            .and_then(|file| file.answers.occurrences.marks.as_ref())
            .map_or_default(|marks| marks.get_ranges(cx))
    }
}
