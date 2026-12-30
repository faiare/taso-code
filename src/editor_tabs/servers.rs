//! 言語サーバーに尋ねたことを、エディタの本文に重ねて出す機能の、共通の口。
//!
//! どれも利用者が頼まなくても動くので、見えているファイルだけを、カーソルや編集が落ち着いてから尋ね、
//! 待つ間に古くなった問い合わせは捨てる。得られなければ、知らせずに何も出さない。

use std::ops::Range;
use std::time::Duration;

use gpui_kit::component::Theme;
use gpui_kit::component::input::{EditorState, Rope, RopeExt as _};
use gpui_kit::{Context, Entity, Subscription};

use super::inlay_hints::Hints;
use super::name_colors::NameColors;
use super::occurrences::Occurrences;
use super::{EditorTabs, OpenTab};
use crate::lsp::{LanguageServers, LanguageServersEvent};

/// カーソルか編集が止まってから、尋ねるまでの時間。
pub(super) const SETTLE_DELAY: Duration = Duration::from_millis(200);

/// 見えている行の前後の、一緒に尋ねる行の数。少し動いただけで尋ね直さないようにする。
const MARGIN: usize = 100;

/// `visible` の行と、その前後の、尋ねる行。まだ描いていなければ、始まりから。
pub(super) fn rows_around(visible: Option<Range<usize>>, text: &Rope) -> Range<usize> {
    let visible = visible.unwrap_or_default();
    let end = visible.end.saturating_add(MARGIN).min(text.lines_len());
    visible.start.saturating_sub(MARGIN).min(end)..end
}

/// 尋ねた `rows` に、`visible` がすべて入っているか。
pub(super) fn is_covered(rows: &Range<usize>, visible: &Range<usize>) -> bool {
    rows.start <= visible.start && visible.end <= rows.end
}

/// 1 つのファイルの、尋ねて本文に重ねたもの。
#[derive(Default)]
pub(super) struct Answers {
    /// カーソルの位置と同じシンボルの強調。
    pub(super) occurrences: Occurrences,
    /// 本文の間に出す、型や引数の名前。設定が切なら `None`。
    pub(super) hints: Option<Hints>,
    /// 種類で色を付けた名前。
    pub(super) name_colors: NameColors,
}

/// 尋ねる言語サーバー。
pub(super) struct Source {
    pub(super) servers: Entity<LanguageServers>,
    _changes: [Subscription; 4],
}

impl EditorTabs {
    /// 本文に重ねるものを `servers` に尋ねる。`None` なら（制限モードなど）、出しているものも消す。
    pub fn set_language_servers(
        &mut self,
        servers: Option<Entity<LanguageServers>>,
        cx: &mut Context<Self>,
    ) {
        self.servers = servers.map(|servers| Source {
            _changes: [
                // 準備が終わると、尋ねられるようになる。
                cx.observe(&servers, |this, _, cx| this.consult_servers(cx)),
                cx.observe_global::<Theme>(|this, cx| {
                    this.forget_answers(cx);
                    this.consult_servers(cx);
                }),
                cx.subscribe(&servers, |this, _, event: &LanguageServersEvent, cx| {
                    if matches!(event, LanguageServersEvent::AnswersOutdated) {
                        this.hints_outdated(cx);
                        this.name_colors_outdated(cx);
                    }
                }),
                Self::watch_hint_setting(cx),
            ],
            servers,
        });
        if self.servers.is_none() {
            self.forget_answers(cx);
        }
        self.connect_all_hints(cx);
        self.consult_servers(cx);
    }

    /// すべてのファイルの、尋ねて出したものを消す。
    fn forget_answers(&mut self, cx: &mut Context<Self>) {
        for file in self.tabs.iter_mut().filter_map(OpenTab::file_mut) {
            file.answers.occurrences.clear(cx);
            file.answers.name_colors.clear(cx);
        }
    }

    /// 見えているファイルのうち、まだ答えのないものを尋ねる。
    pub(super) fn consult_servers(&mut self, cx: &mut Context<Self>) {
        if self.servers.is_none() {
            return;
        }
        let fronts: Vec<_> = self
            .tabs
            .fronts()
            .filter_map(|at| Some(self.file(at)?.state.clone()))
            .collect();
        for state in fronts {
            self.retry_occurrences(&state, cx);
            self.retry_hints(&state, cx);
            self.retry_name_colors(&state, cx);
        }
    }

    /// `state` の本文が変わった。
    pub(super) fn answers_outdated(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        if let Some(file) = self.file_of(state) {
            file.answers.occurrences.clear(cx);
            file.answers.name_colors.outdate();
        }
    }

    /// `state` のカーソルかスクロールが動いたかもしれない（ほかの変化でも呼ばれる）。
    pub(super) fn answers_moved(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        if self.servers.is_some() {
            self.follow_cursor(state, cx);
            self.follow_scroll_of_hints(state, cx);
            self.color_names(state, cx);
        }
    }

    pub(super) fn is_front(&self, state: &Entity<EditorState>) -> bool {
        self.tabs
            .fronts()
            .any(|at| self.file(at).is_some_and(|file| file.state == *state))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_near_the_visible_ones_are_asked_together() {
        let text = Rope::from("\n".repeat(999));
        assert_eq!(rows_around(Some(300..340), &text), 200..440);
        assert_eq!(rows_around(Some(20..60), &text), 0..160);
        assert_eq!(rows_around(Some(960..1000), &text), 860..1000);
        assert_eq!(rows_around(None, &text), 0..100);
        // 描いた後に短くなった。
        assert_eq!(rows_around(Some(5000..5040), &text), 1000..1000);

        assert!(is_covered(&(200..440), &(200..440)));
        assert!(!is_covered(&(200..440), &(199..240)));
        assert!(!is_covered(&(200..440), &(400..441)));
    }
}
