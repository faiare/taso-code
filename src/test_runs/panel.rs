//! テストのツールウィンドウ。左に結果の木、右に選んだテストの理由と、コマンドの出力。
//!
//! 状態は [`TestRuns`] が持ち、ここは見せて操作を渡すだけにする。

use std::ops::Range;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, ElementId, Entity, FocusHandle, Focusable, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    UniformListScrollHandle, Window, div, px, uniform_list,
};

use super::frameworks::Status;
use super::places::{Choice, Place};
use super::runs::{RunStatus, TestRuns};
use super::tree::{CaseId, Counts, Folds, Row};
use crate::grouped_rows::{self, ROW_HEIGHT};
use crate::localization::{tr, tr_format};
use crate::selected_row;
use crate::windows::{RerunFailedTests, RunAllTests, StopTests};

/// 木の、1 段の字下げ。
const INDENT: Pixels = px(14.);

pub struct TestPanel {
    runs: Entity<TestRuns>,
    folds: Folds,
    /// 見えている行。結果か開け閉めが変わったときだけ作り直す。
    rows: Vec<Row>,
    selected: Option<CaseId>,
    scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,
    _changes: Subscription,
}

impl TestPanel {
    pub fn new(runs: Entity<TestRuns>, cx: &mut Context<Self>) -> Self {
        let changes = cx.observe(&runs, |this, _, cx| this.refresh(cx));
        Self {
            runs,
            folds: Folds::default(),
            rows: Vec::new(),
            selected: None,
            scroll: UniformListScrollHandle::default(),
            focus_handle: cx.focus_handle(),
            _changes: changes,
        }
    }

    /// 新しい実行を見せる。前に選んでいたテストは、番号が変わるので忘れる。
    pub fn show_new_run(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let tree = self.runs.read(cx).tree();
        self.rows = tree.map_or_default(|tree| tree.rows(&self.folds));
        cx.notify();
    }

    fn click_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix) else {
            return;
        };
        if let Some(case) = row.case {
            self.selected = Some(case);
            self.runs.update(cx, |runs, cx| runs.show(case, cx));
            cx.notify();
        } else {
            if let Some(tree) = self.runs.read(cx).tree() {
                tree.toggle(row, &mut self.folds);
            }
            self.refresh(cx);
        }
    }

    /// 動かす場所を選ぶボタン。候補は、メニューを開いてから探す。
    fn render_place(&self, cx: &Context<Self>) -> impl IntoElement {
        let runs = self.runs.clone();
        let name = self.runs.read(cx).place_name(cx);
        let name = SharedString::from(name.unwrap_or_else(|| local_name().to_owned()));
        let what = tr!(
            "テストを動かす場所",
            "Where tests run",
            "테스트를 실행할 위치"
        );
        Button::new("test-place")
            .ghost()
            .xsmall()
            .accessibility_label(name.clone())
            .child(div().max_w(px(200.)).truncate().child(name))
            .dropdown_caret(true)
            .tooltip(what)
            .dropdown_menu(move |menu, window, cx| {
                let runs = runs.clone();
                let finding = runs.update(cx, |runs, cx| runs.find_choices(cx));
                cx.spawn_in(window, async move |menu, cx| {
                    let choices = finding.await;
                    menu.update_in(cx, |menu, window, cx| {
                        menu.rebuild(window, cx, |menu, _, cx| {
                            place_items(menu, &runs, choices, cx)
                        });
                    })
                    .ok();
                })
                .detach();
                menu.scrollable(true).max_h(px(400.)).item(
                    PopupMenuItem::new(tr!("探しています…", "Searching…", "찾는 중…"))
                        .disabled(true),
                )
            })
    }

    fn render_controls(&self, cx: &Context<Self>) -> impl IntoElement {
        let runs = self.runs.read(cx);
        let is_running = runs.is_running();
        let button = |id: &'static str, icon: IconName| Button::new(id).ghost().xsmall().icon(icon);
        let text = status_text(runs, cx);
        h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_xs()
            .child(
                button("run-all-tests", IconName::Play)
                    .tooltip_with_action(
                        tr!("すべてのテストを実行", "Run all tests", "모든 테스트 실행"),
                        &RunAllTests,
                        None,
                    )
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(RunAllTests), cx);
                    }),
            )
            .child(
                button("rerun-tests", IconName::RotateCw)
                    .tooltip(tr!("もう一度実行", "Run again", "다시 실행"))
                    .disabled(runs.status().is_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.runs.update(cx, |runs, cx| runs.rerun(window, cx));
                    })),
            )
            .child(
                button("rerun-failed-tests", IconName::CircleX)
                    .tooltip_with_action(
                        tr!(
                            "失敗したテストだけを実行",
                            "Rerun failed tests",
                            "실패한 테스트만 다시 실행"
                        ),
                        &RerunFailedTests,
                        None,
                    )
                    .disabled(!runs.has_failures())
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(RerunFailedTests), cx);
                    }),
            )
            .child(
                button("stop-tests", IconName::Square)
                    .tooltip_with_action(tr!("停止", "Stop", "중지"), &StopTests, None)
                    .disabled(!is_running)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.runs.update(cx, TestRuns::stop);
                    })),
            )
            .child(self.render_place(cx))
            .child(
                div()
                    .id("test-status")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(text.clone())
                    .min_w_0()
                    .truncate()
                    .text_color(status_color(runs, cx))
                    .child(text),
            )
    }

    fn render_tree(&self, cx: &Context<Self>) -> AnyElement {
        div()
            .id("test-results")
            .role(Role::Tree)
            .aria_label(tr!("テストの結果", "Test results", "테스트 결과"))
            .size_full()
            .child(
                uniform_list(
                    "test-rows",
                    self.rows.len(),
                    cx.processor(|this, range: Range<usize>, window, cx| {
                        let focused = this.focus_handle.contains_focused(window, cx);
                        let rows = range.filter_map(|ix| Some((ix, this.rows.get(ix)?)));
                        rows.map(|(ix, row)| this.render_row(ix, row, focused, cx))
                            .collect()
                    }),
                )
                .size_full()
                .track_scroll(&self.scroll),
            )
            .vertical_scrollbar(&self.scroll)
            .into_any_element()
    }

    fn render_row(&self, ix: usize, row: &Row, focused: bool, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (icon, color, state) = mark(row.status, cx);
        let name = one_line(&row.name);
        let time = row.duration.map(shown_duration);
        let label = match &time {
            Some(time) => tr_format!(
                "{name}、{state}、{time}",
                "{name}, {state}, {time}",
                "{name}, {state}, {time}"
            ),
            None => tr_format!("{name}、{state}", "{name}, {state}", "{name}, {state}"),
        };
        let fold = row.open.map(|open| {
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .xsmall()
            .text_color(theme.muted_foreground)
        });
        #[expect(clippy::cast_precision_loss, reason = "深さは小さい")]
        let indent = INDENT * row.depth as f32;
        let item = ListItem::new(ElementId::NamedInteger("test-row".into(), ix as u64))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .pl(px(8.) + indent)
            .pr_2()
            .rounded_none()
            .text_sm()
            .role(Role::TreeItem)
            .accessibility_label(label)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(div().flex_none().size(px(14.)).children(fold))
                    .child(Icon::new(icon).xsmall().flex_none().text_color(color))
                    .child(div().min_w_0().truncate().child(name))
                    .children(time.map(|time| {
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(time)
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.click_row(ix, cx)));
        if row.case.is_some() && row.case == self.selected {
            selected_row::highlight(item, focused, cx).into_any_element()
        } else {
            item.into_any_element()
        }
    }

    /// 選んだテストの、失敗かスキップの理由。
    fn render_message(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let case = self.runs.read(cx).case(self.selected?)?;
        let message = case.message.clone()?;
        let theme = cx.theme();
        let copied = message.clone();
        let lines = message.lines().map(|line| {
            // 空の行も、1 行分の高さにする。
            let line = if line.is_empty() { " " } else { line };
            div().child(SharedString::from(line.to_owned()))
        });
        Some(
            div()
                .relative()
                .flex_none()
                .max_h(gpui_kit::relative(0.5))
                .border_b_1()
                .border_color(theme.border)
                .child(
                    v_flex()
                        .id("test-message")
                        .role(Role::Document)
                        .test_support()
                        .aria_label(message.clone())
                        .size_full()
                        .max_h(px(240.))
                        .overflow_y_scroll()
                        .p_2()
                        .pr_8()
                        .text_xs()
                        .font_family(theme.mono_font_family.clone())
                        .children(lines),
                )
                .child(
                    div().absolute().top_1().right_2().child(
                        Button::new("copy-test-message")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Copy)
                            .tooltip(tr!("メッセージをコピー", "Copy message", "메시지 복사"))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            }),
                    ),
                )
                .into_any_element(),
        )
    }

    fn render_run(&self, cx: &Context<Self>) -> AnyElement {
        let runs = self.runs.read(cx);
        let output = runs.output(self.selected.map(|id| id.step)).cloned();
        let left = if self.rows.is_empty() {
            let text = if runs.is_running() {
                tr!(
                    "結果を待っています…",
                    "Waiting for results…",
                    "결과를 기다리는 중…"
                )
            } else {
                tr!(
                    "結果がありません。右の出力を確かめてください",
                    "No results. Check the output on the right",
                    "결과가 없습니다. 오른쪽 출력을 확인하세요"
                )
            };
            grouped_rows::message("test-results-message", text, cx)
        } else {
            self.render_tree(cx)
        };
        h_resizable("test-panes")
            .child(
                resizable_panel()
                    .size(px(420.))
                    .size_range(px(180.)..Pixels::MAX)
                    .child(left),
            )
            .child(
                resizable_panel().size_range(px(200.)..Pixels::MAX).child(
                    v_flex()
                        .size_full()
                        .border_l_1()
                        .border_color(cx.theme().border)
                        .children(self.render_message(cx))
                        .child(div().flex_1().min_h_0().children(output)),
                ),
            )
            .into_any_element()
    }
}

fn local_name() -> &'static str {
    tr!("手元", "This machine", "이 컴퓨터")
}

/// ディレクトリごとの、動かす場所の項目。
fn place_items(
    mut menu: PopupMenu,
    runs: &Entity<TestRuns>,
    choices: Vec<Choice>,
    cx: &App,
) -> PopupMenu {
    if choices.is_empty() {
        let text = tr!(
            "テストのディレクトリをマウントしている Compose のサービスが見つかりません",
            "No Compose service mounts a test directory",
            "테스트 디렉터리를 마운트하는 Compose 서비스를 찾을 수 없습니다"
        );
        return menu
            .item(PopupMenuItem::new(local_name()).checked(true))
            .item(PopupMenuItem::new(text).disabled(true));
    }
    let is_titled = choices.len() > 1;
    for (ix, choice) in choices.into_iter().enumerate() {
        let directory = choice.directory;
        let current = runs.read(cx).place_of(&directory, cx);
        if ix > 0 {
            menu = menu.separator();
        }
        if is_titled {
            let title = if directory.is_empty() {
                ".".to_owned()
            } else {
                directory.clone()
            };
            menu = menu.label(title);
        }
        let containers = choice.containers.iter();
        let places = containers.map(|it| (it.name.clone(), current.is(it), Place::of(it)));
        let local = (
            local_name().to_owned(),
            current == Place::Local,
            Place::Local,
        );
        for (name, is_current, place) in std::iter::once(local).chain(places) {
            let (runs, directory) = (runs.clone(), directory.clone());
            menu = menu.item(PopupMenuItem::new(name).checked(is_current).on_click(
                move |_, _, cx| {
                    let (directory, place) = (directory.clone(), place.clone());
                    runs.update(cx, |runs, cx| runs.choose_place(directory, place, cx));
                },
            ));
        }
    }
    menu
}

/// 改行などを含む名前も、1 行に出す。
fn one_line(text: &str) -> SharedString {
    text.replace(char::is_control, " ").into()
}

fn mark(status: Status, cx: &App) -> (IconName, Hsla, &'static str) {
    let theme = cx.theme();
    match status {
        Status::Passed => (
            IconName::CircleCheck,
            theme.success,
            tr!("成功", "passed", "성공"),
        ),
        Status::Failed => (
            IconName::CircleX,
            theme.danger,
            tr!("失敗", "failed", "실패"),
        ),
        Status::Skipped => (
            IconName::Minus,
            theme.muted_foreground,
            tr!("スキップ", "skipped", "건너뜀"),
        ),
    }
}

/// `850 ms`・`1.2 s`・`2 m 5 s`。
fn shown_duration(time: Duration) -> String {
    let seconds = time.as_secs();
    if seconds >= 60 {
        format!("{} m {} s", seconds / 60, seconds % 60)
    } else if time.as_millis() >= 1000 {
        format!("{:.1} s", time.as_secs_f64())
    } else {
        format!("{} ms", time.as_millis())
    }
}

fn counted(counts: Counts) -> String {
    let Counts {
        passed,
        failed,
        skipped,
    } = counts;
    tr_format!(
        "失敗 {failed}、成功 {passed}、スキップ {skipped}",
        "{failed} failed, {passed} passed, {skipped} skipped",
        "실패 {failed}, 성공 {passed}, 건너뜀 {skipped}"
    )
}

fn status_text(runs: &TestRuns, cx: &App) -> SharedString {
    let counts = runs.tree().map_or_default(|tree| tree.counts);
    let counted = counted(counts);
    let time = runs.elapsed().map_or_default(shown_duration);
    match runs.status() {
        None => SharedString::default(),
        Some(RunStatus::Preparing) => tr!("準備しています…", "Preparing…", "준비하는 중…").into(),
        Some(RunStatus::Running) => tr_format!(
            "実行中（{counted}）",
            "Running ({counted})",
            "실행 중 ({counted})"
        )
        .into(),
        Some(RunStatus::Stopped) => tr_format!(
            "停止しました（{counted}）",
            "Stopped ({counted})",
            "중지됨 ({counted})"
        )
        .into(),
        Some(RunStatus::NoResults) => tr!(
            "終わりましたが、テストの結果がありません",
            "Finished without any test results",
            "종료되었지만 테스트 결과가 없습니다"
        )
        .into(),
        Some(RunStatus::Finished) if runs.has_other_errors(cx) => tr_format!(
            "{counted}（{time}）。コマンドがエラーで終わったので、出力を確かめてください",
            "{counted} ({time}). The command ended with an error; check the output",
            "{counted} ({time}). 명령이 오류로 종료되었으니 출력을 확인하세요"
        )
        .into(),
        Some(RunStatus::Finished) => tr_format!(
            "{counted}（{time}）",
            "{counted} ({time})",
            "{counted} ({time})"
        )
        .into(),
    }
}

fn status_color(runs: &TestRuns, cx: &App) -> Hsla {
    let theme = cx.theme();
    if runs.has_failures() {
        return theme.danger;
    }
    match runs.status() {
        Some(RunStatus::Finished) if runs.has_other_errors(cx) => theme.warning,
        Some(RunStatus::Finished) => theme.success,
        Some(RunStatus::NoResults) => theme.warning,
        _ => theme.muted_foreground,
    }
}

impl Focusable for TestPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TestPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.runs.read(cx).tree().is_some() {
            self.render_run(cx)
        } else {
            grouped_rows::message(
                "tests-message",
                tr!(
                    "エディタのテストの行の左にあるボタンか、上のボタンで実行します",
                    "Run tests with the buttons next to them in the editor, or the button above",
                    "편집기에서 테스트 옆의 버튼이나 위의 버튼으로 실행하세요"
                ),
                cx,
            )
        };
        v_flex()
            .id("test-panel")
            .track_focus(&self.focus_handle)
            .size_full()
            .child(self.render_controls(cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::shown_duration;

    #[test]
    fn times_are_short() {
        for (millis, shown) in [
            (0, "0 ms"),
            (999, "999 ms"),
            (1240, "1.2 s"),
            (125_000, "2 m 5 s"),
        ] {
            assert_eq!(shown_duration(Duration::from_millis(millis)), shown);
        }
    }
}
