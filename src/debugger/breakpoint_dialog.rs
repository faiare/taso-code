//! ブレークポイントの条件などを直すダイアログ。

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Window, div, px,
};

use super::breakpoints::{Breakpoint, Breakpoints};
use super::protocol::SourceBreakpoint;
use crate::localization::{self, tr, tr_format};
use crate::lsp::download::Text;

struct Form {
    breakpoints: Entity<Breakpoints>,
    path: PathBuf,
    line: u32,
    enabled: bool,
    condition: Entity<InputState>,
    hit_condition: Entity<InputState>,
    log_message: Entity<InputState>,
}

impl Form {
    fn save(&self, cx: &mut Context<Self>) {
        let text = |input: &Entity<InputState>| {
            let text = input.read(cx).value().trim().to_owned();
            (!text.is_empty()).then_some(text)
        };
        let breakpoint = Breakpoint {
            at: SourceBreakpoint {
                line: self.line,
                condition: text(&self.condition),
                hit_condition: text(&self.hit_condition),
                log_message: text(&self.log_message),
            },
            enabled: self.enabled,
        };
        self.breakpoints.update(cx, |breakpoints, cx| {
            breakpoints.replace(&self.path, breakpoint, cx);
        });
    }
}

fn field(
    label: &'static str,
    input: &Entity<InputState>,
    hint: Text,
    cx: &App,
) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(div().text_sm().child(label))
        .child(Input::new(input).aria_label(label))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(hint()),
        )
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(
                Checkbox::new("breakpoint-enabled")
                    .label(tr!("有効", "Enabled", "사용"))
                    .checked(self.enabled)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.enabled = *checked;
                        cx.notify();
                    })),
            )
            .child(field(
                tr!("条件", "Condition", "조건"),
                &self.condition,
                || {
                    tr!(
                        "この式が真のときだけ止まります",
                        "Pauses only when this expression is true",
                        "이 식이 참일 때만 멈춥니다"
                    )
                },
                cx,
            ))
            .child(field(
                tr!("通った回数", "Hit count", "통과 횟수"),
                &self.hit_condition,
                || {
                    tr!(
                        "この回数だけ通ったら止まります。書き方は言語で違います（5、>= 5 など）",
                        "Pauses after this many hits. The syntax depends on the language (5, >= 5, …)",
                        "이 횟수만큼 지나면 멈춥니다. 쓰는 방법은 언어마다 다릅니다(5, >= 5 등)"
                    )
                },
                cx,
            ))
            .child(field(
                tr!("記録する文", "Log message", "기록할 메시지"),
                &self.log_message,
                || {
                    tr!(
                        "止まらずに、この文を出力に書きます。波かっこで囲んだ式は値になります",
                        "Writes this to the output instead of pausing. Expressions in braces become their values",
                        "멈추지 않고 이 메시지를 출력에 기록합니다. 중괄호로 묶은 식은 값이 됩니다"
                    )
                },
                cx,
            ))
    }
}

/// `path` の `line` 行のブレークポイントを直すダイアログを開く。なければ何もしない。
pub fn open(
    breakpoints: &Entity<Breakpoints>,
    path: &Path,
    line: u32,
    window: &mut Window,
    cx: &mut App,
) {
    let items = breakpoints.read(cx).of(path).iter();
    let Some(current) = items.clone().find(|item| item.at.line == line).cloned() else {
        return;
    };
    let mut input = |value: Option<String>, placeholder: Text| {
        cx.new(|cx| {
            let mut input = InputState::new(window, cx).default_value(value.unwrap_or_default());
            localization::set_placeholder(&mut input, placeholder, window, cx);
            input
        })
    };
    let condition = input(current.at.condition, || "count > 10");
    let hit_condition = input(current.at.hit_condition, || "5");
    let log_message = input(current.at.log_message, || "count = {count}");
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let title = tr_format!(
        "{name} の {line} 行のブレークポイント",
        "Breakpoint at {name}:{line}",
        "{name} {line}줄의 브레이크포인트"
    );
    let first = condition.clone();
    let form = cx.new(|_| Form {
        breakpoints: breakpoints.clone(),
        path: path.to_path_buf(),
        line,
        enabled: current.enabled,
        condition,
        hit_condition,
        log_message,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let form = form.clone();
        let removed = form.clone();
        dialog
            .title(title.clone())
            .w(px(460.))
            .child(form.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("remove-breakpoint")
                            .label(tr!("取り除く", "Remove", "제거"))
                            .on_click(move |_, window, cx| {
                                removed.update(cx, |form, cx| {
                                    form.breakpoints.update(cx, |breakpoints, cx| {
                                        breakpoints.remove(&form.path, form.line, cx);
                                    });
                                });
                                window.close_dialog(cx);
                            }),
                    )
                    .child(DialogClose::new().child(Button::new("cancel").label(tr!(
                        "キャンセル",
                        "Cancel",
                        "취소"
                    ))))
                    .child(
                        DialogAction::new().child(
                            Button::new("ok")
                                .primary()
                                .label(tr!("保存", "Save", "저장")),
                        ),
                    ),
            )
            .on_ok(move |_, _, cx| {
                form.update(cx, |form, cx| form.save(cx));
                true
            })
    });
    // 開く前にフォーカスを移すと、閉じたときに戻る先がこの入力になってしまう。
    first.update(cx, |input, cx| input.focus(window, cx));
}
