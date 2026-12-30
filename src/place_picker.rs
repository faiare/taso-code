//! 移動する先の候補が 2 つ以上あるときに、画面の上に重ねて出して選ばせる一覧。
//!
//! 見た目と操作は、ファイルの構造（[`crate::file_structure`]）と同じ。

use std::path::Path;
use std::rc::Rc;

use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::input::{Rope, RopeExt as _};
use gpui_kit::component::{ActiveTheme as _, IndexPath, h_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, div,
};

use crate::document;
use crate::localization::tr;
use crate::lsp::{Place, to_editor_position};
use crate::search_frame;
use crate::usages::excerpt;

pub enum PlacePickerEvent {
    Chosen(Place),
    Dismiss,
}

impl EventEmitter<PlacePickerEvent> for PlacePicker {}

/// 一覧の 1 行。
pub struct Candidate {
    place: Place,
    /// ファイルと行。
    location: SharedString,
    /// その行の文。読めなければ空。
    line: SharedString,
}

impl Candidate {
    /// `open_text` は、開いているファイルの本文。開いていなければ読むので、バックグラウンドで呼ぶ。
    pub fn new(place: Place, open_text: Option<Rope>, root: Option<&Path>) -> Self {
        let start = place.range.start;
        let line = open_text
            .or_else(|| document::load(&place.path).ok().map(Rope::from))
            // 答えより新しくて、その行がないことがある。
            .filter(|text| (start.line as usize) < text.lines_len())
            .map_or_default(|text| excerpt(&text, to_editor_position(&text, start, place.encoding)));
        let shown = root
            .and_then(|root| place.path.strip_prefix(root).ok())
            .unwrap_or(&place.path);
        let name = shown.display().to_string().replace(char::is_control, " ");
        let number = u64::from(start.line) + 1;
        Self {
            location: format!("{name}:{number}").into(),
            line: line.into(),
            place,
        }
    }

    /// 打った文字（小文字）を含むか。
    fn matches(&self, query: &str) -> bool {
        self.location.to_lowercase().contains(query) || self.line.to_lowercase().contains(query)
    }
}

pub struct PlacePicker {
    state: Entity<CommandState>,
    candidates: Vec<Candidate>,
    /// 出している候補の番号。
    rows: Rc<[usize]>,
    /// 次に描いたら、先頭の行を選ぶ。部品は、描いて渡した行しか選べない。
    selects_first: bool,
}

impl PlacePicker {
    pub fn new(candidates: Vec<Candidate>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.update(cx, |state, cx| state.focus(window, cx));
        Self {
            state,
            rows: (0..candidates.len()).collect(),
            candidates,
            selects_first: true,
        }
    }

    fn query_changed(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim().to_lowercase();
        self.rows = (0..self.candidates.len())
            .filter(|ix| self.candidates[*ix].matches(&query))
            .collect();
        self.selects_first = true;
        cx.notify();
    }
}

fn item(candidate: &Candidate) -> CommandItem {
    let (location, line) = (candidate.location.clone(), candidate.line.clone());
    CommandItem::new()
        .label(format!("{location} {line}"))
        .child(move |_, cx| {
            h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .child(div().max_w_2_3().truncate().child(location.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(cx.theme().muted_foreground)
                        .child(line.clone()),
                )
        })
}

impl Render for PlacePicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.selects_first) && !self.rows.is_empty() {
            let state = self.state.clone();
            // 部品が、この描画で渡す行を受け取った後に選ぶ。
            window.defer(cx, move |window, cx| {
                state.update(cx, |state, cx| {
                    state.set_selected_index(Some(IndexPath::new(0)), window, cx);
                });
            });
        }
        let this = cx.entity().downgrade();
        let command = Command::new(&self.state)
            .filterable(false)
            .placeholder(tr!(
                "移動する先を選択",
                "Choose where to go",
                "이동할 위치 선택"
            ))
            .empty(|_, _, cx| {
                let message = tr!("見つかりません", "Nothing found", "찾을 수 없습니다");
                div()
                    .id("place-picker-message")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(message)
                    .px_4()
                    .py_6()
                    .text_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(message)
            })
            .on_query({
                let this = this.clone();
                move |query, _, cx| {
                    this.update(cx, |this, cx| this.query_changed(query, cx))
                        .ok();
                }
            })
            .on_confirm({
                let this = this.clone();
                // 選んだ番号は、このとき渡した行の番号。
                let rows = self.rows.clone();
                move |index, _, cx| {
                    let Some(ix) = rows.get(index.row).copied() else {
                        return;
                    };
                    this.update(cx, |this, cx| {
                        cx.emit(PlacePickerEvent::Chosen(this.candidates[ix].place.clone()));
                    })
                    .ok();
                }
            })
            .items(self.rows.iter().map(|ix| item(&self.candidates[*ix])));
        search_frame::overlay(
            "place-picker",
            command,
            move |_, cx| {
                this.update(cx, |_, cx| cx.emit(PlacePickerEvent::Dismiss))
                    .ok();
            },
            cx,
        )
    }
}
