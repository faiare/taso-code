//! 操作ごとのキーの一覧。キーを押して割り当て直す・外す・組の既定に戻す。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};

use crate::keymap::conflicts::{self, Conflict};
use crate::keymap::keys::Keys;
use crate::keymap::operations::{Operation, operations};
use crate::keymap::{self, Keymap};
use crate::localization::{self, tr, tr_format};

pub struct KeymapView {
    focus_handle: FocusHandle,
    filter: Entity<InputState>,
    operations: Vec<Operation>,
    waiting: Option<Waiting>,
    _subscriptions: [Subscription; 3],
}

/// 割り当てるキーが押されるのを待っている操作。
struct Waiting {
    operation: &'static str,
    /// 押されたが、割り当てられないキー。
    refused: Option<Keys>,
    _pressed: Subscription,
}

impl KeymapView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            localization::set_placeholder(&mut input, filter_label, window, cx);
            input
        });
        let typed = cx.subscribe(&filter, |this, _, event, cx| match event {
            InputEvent::Change => cx.notify(),
            // 絞り込む文字を、割り当てるキーとして受け取らない。
            InputEvent::Focus => this.stop(cx),
            _ => {}
        });
        let changed = cx.observe_global::<Keymap>(Self::stop);
        let translated = cx.observe_global::<localization::Shown>(|this, cx| {
            this.operations = operations();
            cx.notify();
        });
        Self {
            focus_handle: cx.focus_handle(),
            filter,
            operations: operations(),
            waiting: None,
            _subscriptions: [typed, changed, translated],
        }
    }

    /// キーを待つのをやめる。
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.waiting = None;
        cx.notify();
    }

    fn operation(&self, id: &str) -> Option<&Operation> {
        self.operations.iter().find(|operation| operation.id == id)
    }

    /// `operation` に割り当てるキーを待つ。待っていれば、やめる。
    fn toggle_waiting(
        &mut self,
        operation: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_waiting = self
            .waiting
            .as_ref()
            .is_some_and(|waiting| waiting.operation == operation);
        if is_waiting {
            self.stop(cx);
            return;
        }
        self.focus_handle.focus(window, cx);
        let (this, own_window) = (cx.weak_entity(), window.window_handle());
        // 割り当て済みのキーも受け取れるよう、アクションになる前に取る。
        let pressed = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != own_window {
                return;
            }
            cx.stop_propagation();
            let keys = Keys::pressed(&event.keystroke);
            this.update(cx, |this, cx| this.pressed(keys, window, cx))
                .ok();
        });
        self.waiting = Some(Waiting {
            operation,
            refused: None,
            _pressed: pressed,
        });
        cx.notify();
    }

    fn pressed(&mut self, keys: Keys, window: &mut Window, cx: &mut Context<Self>) {
        if keys.is_escape() {
            self.stop(cx);
            return;
        }
        let Some(waiting) = &mut self.waiting else {
            return;
        };
        let Some(operation) = self
            .operations
            .iter()
            .find(|operation| operation.id == waiting.operation)
        else {
            return;
        };
        if !keys.is_readable() || !keymap::is_assignable(operation, &keys) {
            waiting.refused = Some(keys);
            cx.notify();
            return;
        }
        let conflicts = conflicts::find(operation, &keys, cx);
        if conflicts.is_empty() {
            keymap::assign(operation, &[keys], cx);
        } else {
            Self::ask(operation, keys, &conflicts, window, cx);
        }
        self.stop(cx);
    }

    /// ほかの操作と重なるキーを、どうするか尋ねる。
    fn ask(
        operation: &Operation,
        keys: Keys,
        conflicts: &[Conflict],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (label, name) = (keys.label(), operation.name);
        let title = tr_format!(
            "{label} を「{name}」に割り当てますか？",
            "Assign {label} to “{name}”?",
            "{label}을(를) ‘{name}’에 할당하시겠습니까?"
        );
        let ok = if conflicts.iter().any(|it| it.operation.is_some()) {
            tr!(
                "ほかから外して割り当てる",
                "Remove and assign",
                "기존 할당 제거 후 할당"
            )
        } else {
            tr!("割り当てる", "Assign", "할당")
        };
        let (id, text, this) = (operation.id, describe(conflicts), cx.weak_entity());
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, keys) = (this.clone(), keys.clone());
            alert
                .title(title.clone())
                .description(text.clone())
                .confirm()
                .ok_text(ok)
                .cancel_text(tr!("やめる", "Cancel", "취소"))
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        if let Some(operation) = this.operation(id) {
                            keymap::take_over(operation, &keys, cx);
                        }
                    })
                    .ok();
                    true
                })
        });
    }

    fn render_row(&self, ix: usize, operation: &Operation, cx: &mut Context<Self>) -> AnyElement {
        let (id, name) = (operation.id, operation.name);
        let keys = keymap::keys_of(operation, cx);
        let waiting = self
            .waiting
            .as_ref()
            .filter(|waiting| waiting.operation == id);
        let shown = shown_keys(waiting.is_some(), &keys);
        let refused = waiting.and_then(|waiting| waiting.refused.as_ref());
        let label = refused.map_or_else(|| shown.clone(), refusal);
        let is_changed = keymap::is_changed(operation, cx);
        let yields = is_changed
            && keys
                .iter()
                .any(|keys| keymap::yields_to_shell(operation, keys, cx));
        let buttons = h_flex()
            .flex_none()
            .gap_1()
            .when(is_changed, |this| {
                this.child(Self::icon_button(
                    format!("reset-keys:{id}"),
                    IconName::Undo2,
                    tr_format!(
                        "「{name}」のキーを既定に戻す",
                        "Reset shortcut for “{name}” to default",
                        "‘{name}’ 단축키를 기본값으로 재설정"
                    ),
                    id,
                    keymap::reset,
                    cx,
                ))
            })
            .when(!keys.is_empty(), |this| {
                this.child(Self::icon_button(
                    format!("clear-keys:{id}"),
                    IconName::Close,
                    tr_format!(
                        "「{name}」のキーを外す",
                        "Remove shortcut for “{name}”",
                        "‘{name}’ 단축키 제거"
                    ),
                    id,
                    |operation, cx| keymap::assign(operation, &[], cx),
                    cx,
                ))
            })
            .child(
                Button::new(SharedString::from(format!("keys:{id}")))
                    .outline()
                    .small()
                    .label(shown.clone())
                    .accessibility_label(tr_format!(
                        "「{name}」のキー: {label}",
                        "Shortcut for “{name}”: {label}",
                        "‘{name}’ 단축키: {label}"
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_waiting(id, window, cx);
                    })),
            );
        v_flex()
            .id(SharedString::from(format!("operation:{id}")))
            .role(Role::ListItem)
            .test_support()
            .aria_label(name)
            .gap_2()
            .px_3()
            .py_1()
            .when(ix > 0, |this| {
                this.border_t_1().border_color(cx.theme().border)
            })
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_2()
                    .gap_y_1()
                    .justify_between()
                    .child(div().min_w_0().text_sm().child(name))
                    .child(buttons),
            )
            .when_some(refused, |this, keys| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().warning)
                        .child(refusal(keys)),
                )
            })
            .when(yields, |this| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr!(
                            "動いているターミナルの中では、このキーをシェルに渡します。",
                            "In a running terminal, this shortcut is sent to the shell.",
                            "실행 중인 터미널에서는 이 단축키를 셸로 전달합니다."
                        )),
                )
            })
            .into_any_element()
    }

    fn icon_button(
        button: String,
        icon: IconName,
        label: String,
        operation: &'static str,
        act: fn(&Operation, &mut gpui_kit::App),
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(SharedString::from(button))
            .ghost()
            .small()
            .icon(icon)
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(operation) = this.operation(operation) {
                    act(operation, cx);
                }
                this.stop(cx);
                this.focus_handle.focus(window, cx);
            }))
    }
}

fn filter_label() -> &'static str {
    tr!(
        "操作の名前で絞り込む",
        "Filter by action name",
        "작업 이름으로 필터링"
    )
}

/// キーのボタンに出す文。
fn shown_keys(waiting: bool, keys: &[Keys]) -> String {
    if waiting {
        tr!(
            "キーを押してください（Esc で中止）",
            "Press the keys (Esc to cancel)",
            "키를 누르세요(Esc로 취소)"
        )
        .to_owned()
    } else if keys.is_empty() {
        tr!("なし", "None", "없음").to_owned()
    } else {
        labels(keys)
    }
}

/// 押されたが、割り当てられないキーについて出す文。
fn refusal(keys: &Keys) -> String {
    let keys = keys.label();
    tr_format!(
        "{keys} は使えません。ほかのキーを押してください。",
        "{keys} can't be used. Press other keys.",
        "{keys}은(는) 사용할 수 없습니다. 다른 키를 누르세요."
    )
}

fn labels(keys: &[Keys]) -> String {
    let labels: Vec<_> = keys.iter().map(Keys::label).collect();
    labels.join(tr!("、", ", ", ", "))
}

/// 重なっている操作と、ぶつかる場所。
fn describe(conflicts: &[Conflict]) -> String {
    let lines: Vec<_> = conflicts
        .iter()
        .map(|conflict| {
            let name = conflict.name;
            let places = conflict.places.join(tr!("・", ", ", ", "));
            if conflict.operation.is_some() {
                tr_format!(
                    "「{name}」と重なります（{places}）。",
                    "Conflicts with “{name}” ({places}).",
                    "‘{name}’와(과) 겹칩니다({places})."
                )
            } else {
                tr_format!(
                    "「{name}」と重なります（{places}。外せないので、\
                     割り当てると片方だけが効きます）。",
                    "Conflicts with “{name}” ({places}). That one can't be removed, so \
                     only one of the two will work.",
                    "‘{name}’와(과) 겹칩니다({places}). 제거할 수 없는 단축키이므로 \
                     할당하면 둘 중 하나만 작동합니다."
                )
            }
        })
        .collect();
    lines.join("\n")
}

impl Render for KeymapView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        let rows: Vec<_> = self
            .operations
            .iter()
            .filter(|operation| operation.name.to_lowercase().contains(&filter))
            .enumerate()
            .map(|(ix, operation)| self.render_row(ix, operation, cx))
            .collect();
        let is_empty = rows.is_empty();
        v_flex()
            .track_focus(&self.focus_handle)
            .gap_3()
            .child(Input::new(&self.filter).small().aria_label(filter_label()))
            .child(
                v_flex()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .children(rows)
                    .when(is_empty, |this| {
                        this.child(
                            div()
                                .px_3()
                                .py_2()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(tr!(
                                    "一致する操作はありません",
                                    "No matching actions",
                                    "일치하는 작업이 없습니다"
                                )),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Conflict, describe};

    #[test]
    fn a_key_that_cannot_be_removed_is_explained() {
        let conflict = |operation, name| Conflict {
            operation,
            name,
            places: vec!["エディタ", "設定"],
        };
        assert_eq!(
            describe(&[conflict(Some("save"), "保存"), conflict(None, "基本の操作")]),
            "「保存」と重なります（エディタ・設定）。\n\
             「基本の操作」と重なります（エディタ・設定。外せないので、割り当てると片方だけが効きます）。"
        );
    }
}
