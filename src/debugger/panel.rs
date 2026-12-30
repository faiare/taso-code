//! デバッグのツールウィンドウ。実行の構成ごとのタブと、ブレークポイントの一覧。
//!
//! 状態は [`Debugger`] が持ち、ここは見せて操作を渡すだけにする。

use std::ops::Range;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, UniformListScrollHandle, Window, div, list, prelude::FluentBuilder as _,
    px, uniform_list,
};

use super::breakpoint_dialog;
use super::breakpoints::Breakpoint;
use super::output::{OutputKind, OutputLine};
use super::protocol::Frame;
use super::runs::{Debugger, Run, RunStatus, local_source};
use super::session::Step;
use super::variables::VariableRow;
use crate::file_ops::display_name;
use crate::grouped_rows::{self, ROW_HEIGHT};
use crate::localization::{self, tr, tr_format};
use crate::lsp::download::Progress;
use crate::terminal_tabs::{CloseTab, NextTab, PreviousTab};
use crate::windows::{PauseDebugging, ResumeDebugging, StepInto, StepOut, StepOver};

pub const CONTEXT: &str = "DebugPanel";

/// 変数の木の、1 段の字下げ。
const INDENT: Pixels = px(14.);

/// ブレークポイントの一覧で選んだ所を見せる。行は 1 から数える。
pub struct OpenBreakpoint {
    pub path: PathBuf,
    pub line: u32,
}

impl EventEmitter<OpenBreakpoint> for DebugPanel {}

pub struct DebugPanel {
    debugger: Entity<Debugger>,
    /// 動いているものでなく、ブレークポイントの一覧を見せているか。
    shows_breakpoints: bool,
    expression: Entity<InputState>,
    frames_scroll: UniformListScrollHandle,
    variables_scroll: UniformListScrollHandle,
    breakpoints_scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl DebugPanel {
    pub fn new(debugger: Entity<Debugger>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let expression = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            localization::set_placeholder(
                &mut input,
                || {
                    tr!(
                        "式を入れて Enter で評価",
                        "Enter an expression to evaluate",
                        "식을 입력하고 Enter 키로 평가"
                    )
                },
                window,
                cx,
            );
            input
        });
        let subscriptions = [
            cx.observe(&debugger, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &expression,
                window,
                |this, input, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.evaluate(&input.clone(), window, cx);
                    }
                },
            ),
        ];
        Self {
            debugger,
            shows_breakpoints: false,
            expression,
            frames_scroll: UniformListScrollHandle::default(),
            variables_scroll: UniformListScrollHandle::default(),
            breakpoints_scroll: UniformListScrollHandle::default(),
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    /// 前面のデバッグを見せる。
    pub fn show_run(&mut self, cx: &mut Context<Self>) {
        self.shows_breakpoints = false;
        cx.notify();
    }

    /// 前面のデバッグを終えて閉じる。ブレークポイントのタブなら、ウィンドウに任せて、このツール
    /// ウィンドウを閉じる。
    fn close_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let run = self.debugger.read(cx).active();
        let Some(run) = run.filter(|_| !self.shows_breakpoints) else {
            cx.propagate();
            return;
        };
        let id = run.configuration.id;
        self.debugger
            .update(cx, |debugger, cx| debugger.close(id, cx));
        // 式の欄は、タブと一緒に消える。
        self.focus_handle.focus(window, cx);
    }

    fn cycle(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.debugger.read(cx).runs().iter().count();
        let shown = self.shown_tab(cx);
        let next = if step < 0 {
            shown.checked_sub(1).unwrap_or(count)
        } else {
            (shown + 1) % (count + 1)
        };
        self.show_tab(next, cx);
        self.focus_handle.focus(window, cx);
    }

    /// 前面のタブ。ブレークポイントのタブは、デバッグの後に並ぶ。
    fn shown_tab(&self, cx: &App) -> usize {
        let runs = self.debugger.read(cx).runs();
        match runs.active() {
            Some(ix) if !self.shows_breakpoints => ix,
            _ => runs.iter().count(),
        }
    }

    fn show_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        let run = self.debugger.read(cx).runs().iter().nth(ix);
        let id = run.map(|run| run.configuration.id);
        self.shows_breakpoints = id.is_none();
        if let Some(id) = id {
            self.debugger
                .update(cx, |debugger, cx| debugger.activate(id, cx));
        }
        cx.notify();
    }

    fn evaluate(
        &mut self,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let expression = input.read(cx).value().trim().to_owned();
        if expression.is_empty() {
            return;
        }
        input.update(cx, |input, cx| input.set_value("", window, cx));
        self.debugger
            .update(cx, |debugger, cx| debugger.evaluate(&expression, cx));
    }

    fn render_tabs(&self, cx: &Context<Self>) -> impl IntoElement {
        let debugger = self.debugger.read(cx);
        let runs = debugger.runs();
        let count = runs.iter().count();
        let tabs: Vec<Tab> = runs
            .iter()
            .enumerate()
            .map(|(ix, run)| Self::render_tab(ix, run, cx))
            .collect();
        TabBar::new("debug-tab-bar")
            .selected_index(self.shown_tab(cx))
            .on_click(cx.listener(|this, ix: &usize, _, cx| this.show_tab(*ix, cx)))
            .on_reorder({
                let debugger = self.debugger.clone();
                move |from, to, _, cx| {
                    // 最後の、ブレークポイントのタブは動かさない。
                    if from < count && to < count {
                        debugger.update(cx, |debugger, cx| debugger.reorder(from, to, cx));
                    }
                }
            })
            .children(tabs)
            .child(Tab::new().label(tr!("ブレークポイント", "Breakpoints", "브레이크포인트")))
    }

    fn render_tab(ix: usize, run: &Run, cx: &Context<Self>) -> Tab {
        let id = run.configuration.id;
        let close = Button::new(ElementId::NamedInteger("close-debug".into(), ix as u64))
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .tooltip(tr!("閉じる", "Close", "닫기"))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.debugger
                    .update(cx, |debugger, cx| debugger.close(id, cx));
            }));
        let mark = div()
            .size(px(6.))
            .ml_2()
            .rounded_full()
            .bg(status_color(&run.status(cx), cx));
        Tab::new()
            .label(run.configuration.name.clone())
            .prefix(mark)
            .suffix(close)
    }

    /// 操作のボタンと、いまの状態。
    fn render_controls(&self, run: &Run, cx: &Context<Self>) -> impl IntoElement {
        let id = run.configuration.id;
        let status = run.status(cx);
        let is_paused = matches!(status, RunStatus::Paused { .. });
        let is_live = run.is_live(cx);
        let has_session = run.session().is_some() && is_live;
        let text = status_text(&status);
        let button = |id: &'static str, icon: IconName| Button::new(id).ghost().xsmall().icon(icon);
        let proceed = if is_paused {
            button("resume-debugging", IconName::StepForward)
                .tooltip_with_action(
                    tr!("再開", "Resume", "재개"),
                    &ResumeDebugging,
                    Some(CONTEXT),
                )
                .on_click(self.on_debugger(Debugger::resume))
        } else {
            button("pause-debugging", IconName::Pause)
                .tooltip_with_action(
                    tr!("一時停止", "Pause", "일시 중지"),
                    &PauseDebugging,
                    Some(CONTEXT),
                )
                .disabled(status != RunStatus::Running)
                .on_click(self.on_debugger(Debugger::pause))
        };
        h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_xs()
            .child(
                button("restart-debugging", IconName::RotateCw)
                    .tooltip(tr!("もう一度デバッグ", "Restart", "다시 디버그"))
                    .on_click(self.on_debugger(move |debugger, cx| debugger.restart(id, cx))),
            )
            .child(
                button("stop-debugging", IconName::Square)
                    .tooltip(tr!("停止", "Stop", "중지"))
                    .disabled(!is_live)
                    .on_click(self.on_debugger(move |debugger, cx| debugger.stop(id, cx))),
            )
            .child(proceed.when(!has_session, |button| button.disabled(true)))
            .child(
                button("step-over", IconName::RedoDot)
                    .tooltip_with_action(
                        tr!("ステップオーバー", "Step over", "스텝 오버"),
                        &StepOver,
                        Some(CONTEXT),
                    )
                    .disabled(!is_paused)
                    .on_click(self.on_debugger(|debugger, cx| debugger.step(Step::Over, cx))),
            )
            .child(
                button("step-into", IconName::ArrowDownToDot)
                    .tooltip_with_action(
                        tr!("ステップイン", "Step into", "스텝 인"),
                        &StepInto,
                        Some(CONTEXT),
                    )
                    .disabled(!is_paused)
                    .on_click(self.on_debugger(|debugger, cx| debugger.step(Step::Into, cx))),
            )
            .child(
                button("step-out", IconName::ArrowUpFromDot)
                    .tooltip_with_action(
                        tr!("ステップアウト", "Step out", "스텝 아웃"),
                        &StepOut,
                        Some(CONTEXT),
                    )
                    .disabled(!is_paused)
                    .on_click(self.on_debugger(|debugger, cx| debugger.step(Step::Out, cx))),
            )
            .child(
                div()
                    .id("debug-status")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(text.clone())
                    .min_w_0()
                    .truncate()
                    .text_color(status_color(&status, cx))
                    .child(text),
            )
    }

    fn on_debugger(
        &self,
        f: impl Fn(&mut Debugger, &mut Context<Debugger>) + 'static,
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        let debugger = self.debugger.clone();
        move |_, _, cx| debugger.update(cx, |debugger, cx| f(debugger, cx))
    }

    fn render_run(&self, run: &Run, cx: &Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        v_flex()
            .size_full()
            .child(self.render_controls(run, cx))
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("debug-panes")
                        .child(
                            resizable_panel()
                                .size(px(260.))
                                .size_range(px(140.)..Pixels::MAX)
                                .child(self.render_frames(run, cx)),
                        )
                        .child(
                            resizable_panel()
                                .size(px(380.))
                                .size_range(px(160.)..Pixels::MAX)
                                .child(
                                    div()
                                        .size_full()
                                        .border_l_1()
                                        .border_color(border)
                                        .child(self.render_variables(run, cx)),
                                ),
                        )
                        .child(
                            resizable_panel().size_range(px(200.)..Pixels::MAX).child(
                                div()
                                    .size_full()
                                    .border_l_1()
                                    .border_color(border)
                                    .child(self.render_output(run, cx)),
                            ),
                        ),
                ),
            )
            .into_any_element()
    }

    /// スレッドの選択と、そのフレーム。
    fn render_frames(&self, run: &Run, cx: &Context<Self>) -> AnyElement {
        let count = run.frames.len();
        let body = if let Some(error) = &run.frames_error {
            note("debug-frames-message", error.clone(), cx)
        } else if count == 0 {
            note(
                "debug-frames-message",
                tr!(
                    "止まると、呼び出しの並びが出ます",
                    "The call stack appears while paused",
                    "멈추면 호출 스택이 표시됩니다"
                ),
                cx,
            )
        } else {
            div()
                .id("debug-frames")
                .role(Role::List)
                .aria_label(tr!("呼び出しの並び", "Call stack", "호출 스택"))
                .size_full()
                .child(
                    uniform_list(
                        "debug-frame-rows",
                        count,
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            let debugger = this.debugger.read(cx);
                            let Some(run) = debugger.active() else {
                                return Vec::new();
                            };
                            let rows = range.filter_map(|ix| Some((ix, run.frames.get(ix)?)));
                            rows.map(|(ix, frame)| {
                                this.render_frame(ix, frame, ix == run.frame, cx)
                            })
                            .collect()
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.frames_scroll),
                )
                .vertical_scrollbar(&self.frames_scroll)
                .into_any_element()
        };
        v_flex()
            .size_full()
            .children(self.render_threads(run, cx))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn render_frame(
        &self,
        ix: usize,
        frame: &Frame,
        is_selected: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let has_source = local_source(frame).is_some();
        let place = frame.source.as_ref().and_then(|source| {
            let name = match &source.path {
                Some(path) => display_name(path),
                None => source.name.clone()?,
            };
            Some(format!("{name}:{}", frame.line))
        });
        let label = match &place {
            Some(place) => format!("{} {place}", frame.name),
            None => frame.name.clone(),
        };
        ListItem::new(ElementId::NamedInteger("debug-frame".into(), ix as u64))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .px_2()
            .rounded_none()
            .text_sm()
            .role(Role::ListItem)
            .accessibility_label(label)
            .selected(is_selected)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .when(!has_source, |this| this.text_color(muted))
                    .child(div().min_w_0().truncate().child(frame.name.clone()))
                    .children(
                        place.map(|place| {
                            div().flex_none().text_xs().text_color(muted).child(place)
                        }),
                    ),
            )
            .on_click(self.on_debugger(move |debugger, cx| {
                debugger.select_active_frame(ix, cx);
            }))
            .into_any_element()
    }

    /// スレッドが 2 つ以上あるときの、選ぶボタン。
    fn render_threads(&self, run: &Run, cx: &Context<Self>) -> Option<AnyElement> {
        let session = run.session()?.read(cx);
        let threads: Vec<_> = session
            .threads()
            .map(|(key, thread)| (key, thread.name.clone(), thread.stop.is_some()))
            .collect();
        if threads.len() < 2 {
            return None;
        }
        let selected = run.thread;
        let name = threads
            .iter()
            .find(|(key, ..)| Some(*key) == selected)
            .map_or_else(
                || tr!("スレッドを選ぶ", "Choose a thread", "스레드 선택").to_owned(),
                |(_, name, _)| name.clone(),
            );
        let debugger = self.debugger.clone();
        let button = Button::new("debug-threads")
            .ghost()
            .small()
            .accessibility_label(name.clone())
            .child(div().min_w_0().truncate().child(name))
            .dropdown_caret(true)
            .tooltip(tr!("スレッド", "Threads", "스레드"))
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(480.));
                threads.iter().fold(menu, |menu, (key, name, is_paused)| {
                    let (debugger, key) = (debugger.clone(), *key);
                    let name = if *is_paused {
                        tr_format!("{name}（停止中）", "{name} (paused)", "{name}(일시 중지됨)")
                    } else {
                        name.clone()
                    };
                    menu.item(
                        PopupMenuItem::new(name)
                            .checked(Some(key) == selected)
                            .on_click(move |_, _, cx| {
                                debugger.update(cx, |debugger, cx| {
                                    debugger.select_thread(key, cx);
                                });
                            }),
                    )
                })
            });
        Some(h_flex().flex_none().px_1().child(button).into_any_element())
    }

    fn render_variables(&self, run: &Run, cx: &Context<Self>) -> AnyElement {
        let variables = run.variables.read(cx);
        let count = variables.rows().len();
        if let Some(error) = variables.error() {
            return note("debug-variables-message", error.to_owned(), cx);
        }
        if count == 0 {
            return note(
                "debug-variables-message",
                tr!(
                    "止まると、変数が出ます",
                    "Variables appear while paused",
                    "멈추면 변수가 표시됩니다"
                ),
                cx,
            );
        }
        div()
            .id("debug-variables")
            .role(Role::List)
            .aria_label(tr!("変数", "Variables", "변수"))
            .size_full()
            .child(
                uniform_list(
                    "debug-variable-rows",
                    count,
                    cx.processor(|this, range: Range<usize>, _, cx| {
                        let Some(run) = this.debugger.read(cx).active() else {
                            return Vec::new();
                        };
                        let rows = run.variables.read(cx).rows();
                        range
                            .filter_map(|ix| Some((ix, rows.get(ix)?)))
                            .map(|(ix, row)| this.render_variable(ix, row, cx))
                            .collect()
                    }),
                )
                .size_full()
                .track_scroll(&self.variables_scroll),
            )
            .vertical_scrollbar(&self.variables_scroll)
            .into_any_element()
    }

    fn render_variable(&self, ix: usize, row: &VariableRow, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let id = ElementId::NamedInteger("debug-variable".into(), ix as u64);
        let (depth, label, content, copied) = match row {
            VariableRow::Loading { depth } => {
                let text = tr!("読み込み中…", "Loading…", "불러오는 중…");
                let content = div().text_color(muted).child(text);
                (*depth, text.to_owned(), content, None)
            }
            VariableRow::Failed { depth, message } => {
                let content = div().truncate().text_color(theme.danger);
                (
                    *depth,
                    message.clone(),
                    content.child(one_line(message)),
                    None,
                )
            }
            VariableRow::Item {
                depth,
                name,
                value,
                kind,
                open,
            } => {
                let chevron = open.map(|open| {
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .xsmall()
                    .text_color(muted)
                });
                let label = match value {
                    Some(value) => format!("{name} = {value}"),
                    None => name.clone(),
                };
                let content = h_flex()
                    .min_w_0()
                    .gap_1()
                    .child(div().w(px(14.)).flex_none().children(chevron))
                    .child(div().flex_none().child(one_line(name)))
                    .children(kind.as_ref().filter(|kind| !kind.is_empty()).map(|kind| {
                        div()
                            .flex_none()
                            .max_w(px(160.))
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(one_line(kind))
                    }))
                    .children(value.as_ref().map(|value| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.info)
                            .child(one_line(value))
                    }));
                (*depth, label, content, value.clone())
            }
        };
        let is_open = matches!(row, VariableRow::Item { open: Some(_), .. });
        let debugger = self.debugger.clone();
        let item = ListItem::new(id)
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .pr_2()
            .pl(px(8.) + INDENT * f32::from(u16::try_from(depth).unwrap_or(u16::MAX)))
            .rounded_none()
            .text_sm()
            .role(Role::ListItem)
            .accessibility_label(label)
            .child(content)
            .when(is_open, |this| {
                this.on_click(move |_, _, cx| {
                    let variables = debugger.read(cx).active().map(|run| run.variables.clone());
                    if let Some(variables) = variables {
                        variables.update(cx, |variables, cx| variables.toggle(ix, cx));
                    }
                })
            });
        match copied {
            Some(value) => div()
                .id(("debug-variable-menu", ix))
                .child(item)
                .context_menu(move |menu, _, _| {
                    let value = value.clone();
                    menu.item(
                        PopupMenuItem::new(tr!("値をコピー", "Copy value", "값 복사")).on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                            },
                        ),
                    )
                })
                .into_any_element(),
            None => item.into_any_element(),
        }
    }

    /// 出力と、式の欄。
    fn render_output(&self, run: &Run, cx: &Context<Self>) -> AnyElement {
        let state = run.output.list.clone();
        let debugger = self.debugger.clone();
        let body = if run.output.is_empty() {
            note(
                "debug-output-message",
                tr!(
                    "出力はまだありません",
                    "No output yet",
                    "아직 출력이 없습니다"
                ),
                cx,
            )
        } else {
            let lines = list(state.clone(), move |ix, _, cx| {
                let debugger = debugger.read(cx);
                match debugger.active().and_then(|run| run.output.get(ix)) {
                    Some(line) => output_line(line, cx),
                    None => div().into_any_element(),
                }
            });
            div()
                .id("debug-output")
                .role(Role::Log)
                .aria_label(tr!("出力", "Output", "출력"))
                .size_full()
                .py_1()
                .child(lines.size_full())
                .vertical_scrollbar(&state)
                .into_any_element()
        };
        let copied = self.debugger.clone();
        v_flex()
            .size_full()
            .child(div().flex_1().min_h_0().child(body))
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .p_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1().min_w_0().child(
                        Input::new(&self.expression).small().aria_label(tr!(
                            "評価する式",
                            "Expression",
                            "평가할 식"
                        )),
                    ))
                    .child(
                        Button::new("copy-debug-output")
                            .ghost()
                            .small()
                            .icon(IconName::Copy)
                            .tooltip(tr!("出力をコピー", "Copy output", "출력 복사"))
                            .disabled(run.output.is_empty())
                            .on_click(move |_, _, cx| {
                                let text = copied.read(cx).active().map(|run| run.output.text());
                                if let Some(text) = text {
                                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                                }
                            }),
                    )
                    .child(
                        Button::new("clear-debug-output")
                            .ghost()
                            .small()
                            .icon(IconName::Trash)
                            .tooltip(tr!("出力を消す", "Clear output", "출력 지우기"))
                            .disabled(run.output.is_empty())
                            .on_click(self.on_debugger(Debugger::clear_output)),
                    ),
            )
            .into_any_element()
    }

    fn render_breakpoints(&self, cx: &Context<Self>) -> AnyElement {
        let count = {
            let debugger = self.debugger.read(cx);
            debugger.breakpoints().read(cx).iter().count()
        };
        if count == 0 {
            return note(
                "breakpoints-message",
                tr!(
                    "エディタの行番号の左をクリックすると、ブレークポイントを置けます",
                    "Click left of a line number in the editor to add a breakpoint",
                    "편집기에서 줄 번호 왼쪽을 클릭하면 브레이크포인트를 추가할 수 있습니다"
                ),
                cx,
            );
        }
        div()
            .id("breakpoints-list")
            .role(Role::List)
            .aria_label(tr!("ブレークポイント", "Breakpoints", "브레이크포인트"))
            .size_full()
            .child(
                uniform_list(
                    "breakpoint-rows",
                    count,
                    cx.processor(|this, range: Range<usize>, _, cx| {
                        let debugger = this.debugger.read(cx);
                        let breakpoints = debugger.breakpoints().read(cx);
                        breakpoints
                            .iter()
                            .enumerate()
                            .skip(range.start)
                            .take(range.len())
                            .map(|(ix, (path, item))| {
                                this.render_breakpoint(ix, path.to_path_buf(), item, cx)
                            })
                            .collect()
                    }),
                )
                .size_full()
                .track_scroll(&self.breakpoints_scroll),
            )
            .vertical_scrollbar(&self.breakpoints_scroll)
            .into_any_element()
    }

    fn render_breakpoint(
        &self,
        ix: usize,
        path: PathBuf,
        breakpoint: &Breakpoint,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let debugger = self.debugger.read(cx);
        let line = breakpoint.at.line;
        let shown = path.strip_prefix(debugger.root()).unwrap_or(&path);
        let place = format!("{}:{line}", shown.display());
        let details = details(breakpoint);
        let refusal = debugger.refusal(&path, line, cx).map(|reason| {
            if reason.is_empty() {
                tr!("置けません", "Couldn't be set", "설정할 수 없습니다").to_owned()
            } else {
                one_line(&reason).to_string()
            }
        });
        let toggled = {
            let (breakpoints, path) = (debugger.breakpoints().clone(), path.clone());
            let mut changed = breakpoint.clone();
            move |checked: &bool, _: &mut Window, cx: &mut App| {
                changed.enabled = *checked;
                breakpoints.update(cx, |breakpoints, cx| {
                    breakpoints.replace(&path, changed.clone(), cx);
                });
            }
        };
        let toggled = std::cell::RefCell::new(toggled);
        let button = |name: &str, icon: IconName| {
            Button::new(ElementId::NamedInteger(name.to_owned().into(), ix as u64))
                .ghost()
                .xsmall()
                .icon(icon)
        };
        let edited = (debugger.breakpoints().clone(), path.clone());
        let removed = (debugger.breakpoints().clone(), path.clone());
        ListItem::new(ElementId::NamedInteger("breakpoint".into(), ix as u64))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .px_2()
            .rounded_none()
            .text_sm()
            .role(Role::ListItem)
            .accessibility_label(place.clone())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(
                        Checkbox::new(ElementId::NamedInteger("breakpoint-on".into(), ix as u64))
                            .checked(breakpoint.enabled)
                            .on_click(move |checked, window, cx| {
                                cx.stop_propagation();
                                (toggled.borrow_mut())(checked, window, cx);
                            }),
                    )
                    .child(div().flex_none().child(one_line(&place)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .child(one_line(&details)),
                    )
                    .children(refusal.map(|reason| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.warning)
                            .child(reason)
                    }))
                    .child(div().flex_1())
                    .child(
                        button("edit-breakpoint", IconName::Settings2)
                            .tooltip(tr!("条件を編集…", "Edit condition…", "조건 편집…"))
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                let (breakpoints, path) = &edited;
                                breakpoint_dialog::open(breakpoints, path, line, window, cx);
                            }),
                    )
                    .child(
                        button("delete-breakpoint", IconName::Close)
                            .tooltip(tr!("取り除く", "Remove", "제거"))
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                let (breakpoints, path) = &removed;
                                breakpoints.update(cx, |breakpoints, cx| {
                                    breakpoints.remove(path, line, cx);
                                });
                            }),
                    ),
            )
            .on_click(cx.listener(move |_, _, _, cx| {
                let path = path.clone();
                cx.emit(OpenBreakpoint { path, line });
            }))
            .into_any_element()
    }
}

/// 一覧に添える、条件など。
fn details(breakpoint: &Breakpoint) -> String {
    let at = &breakpoint.at;
    [&at.condition, &at.hit_condition, &at.log_message]
        .into_iter()
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join(tr!("、", ", ", ", "))
}

/// 改行などを含む文も、1 行に出す。
fn one_line(text: &str) -> SharedString {
    text.replace(char::is_control, " ").into()
}

fn note(id: &'static str, text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .size_full()
        .p_2()
        .child(grouped_rows::message(id, text, cx))
        .into_any_element()
}

fn output_line(line: &OutputLine, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let color = match line.kind {
        OutputKind::Standard => theme.foreground,
        OutputKind::Error => theme.danger,
        OutputKind::Console => theme.muted_foreground,
        OutputKind::Input => theme.info,
    };
    div()
        .w_full()
        .px_2()
        .font_family(theme.mono_font_family.clone())
        .text_xs()
        .text_color(color)
        // 空の行も、1 行分の高さにする。
        .child(if line.text.is_empty() {
            SharedString::from(" ")
        } else {
            line.text.clone()
        })
        .into_any_element()
}

fn status_text(status: &RunStatus) -> SharedString {
    match status {
        RunStatus::Downloading(Progress::Downloading(Some(percent))) => tr_format!(
            "デバッグアダプタをダウンロードしています… {percent}%",
            "Downloading the debug adapter… {percent}%",
            "디버그 어댑터를 다운로드하는 중… {percent}%"
        )
        .into(),
        RunStatus::Downloading(Progress::Downloading(None)) => tr!(
            "デバッグアダプタをダウンロードしています…",
            "Downloading the debug adapter…",
            "디버그 어댑터를 다운로드하는 중…"
        )
        .into(),
        RunStatus::Downloading(Progress::Installing) => tr!(
            "デバッグアダプタを入れています…",
            "Installing the debug adapter…",
            "디버그 어댑터를 설치하는 중…"
        )
        .into(),
        RunStatus::Preparing => tr!("準備しています…", "Preparing…", "준비하는 중…").into(),
        RunStatus::Running => tr!("実行中", "Running", "실행 중").into(),
        RunStatus::Paused { text, is_exception } => {
            let paused = if *is_exception {
                tr!("例外で停止", "Paused on exception", "예외로 일시 중지됨")
            } else {
                tr!("停止中", "Paused", "일시 중지됨")
            };
            match text {
                Some(text) => format!("{paused}: {}", one_line(text)).into(),
                None => paused.into(),
            }
        }
        RunStatus::Stopping => tr!("停止しています…", "Stopping…", "중지하는 중…").into(),
        RunStatus::Ended(None) => tr!("終了", "Finished", "종료됨").into(),
        // 長い理由は、出力に出す。
        RunStatus::Ended(Some(reason)) => one_line(reason.lines().next().unwrap_or_default()),
    }
}

fn status_color(status: &RunStatus, cx: &App) -> Hsla {
    let theme = cx.theme();
    match status {
        RunStatus::Paused { .. } => theme.warning,
        RunStatus::Ended(None) => theme.muted_foreground,
        RunStatus::Ended(Some(_)) => theme.danger,
        _ => theme.success,
    }
}

impl Focusable for DebugPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DebugPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let debugger = self.debugger.read(cx);
        let body = match debugger.active().filter(|_| !self.shows_breakpoints) {
            Some(run) => self.render_run(run, cx),
            None => self.render_breakpoints(cx),
        };
        v_flex()
            .id("debug-panel")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.close_shown(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.cycle(-1, window, cx);
            }))
            .size_full()
            .child(self.render_tabs(cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}
