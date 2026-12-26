//! 名前を 1 つ入れるダイアログ。Git のブランチ・タグと、ファイルの名前に使う。

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, prelude::FluentBuilder as _,
};

use crate::localization::{self, tr};

/// 入れた名前（前後の空白は除く）とチェックの有無を受け取る。使えない名前なら理由を返し、
/// ダイアログは開いたままになる。
type Submit = Rc<dyn Fn(&str, bool, &mut Window, &mut App) -> Result<(), SharedString>>;

/// ダイアログに出すもの。
pub struct NamePrompt {
    pub title: SharedString,
    pub initial: String,
    /// 最初に選んでおく `initial` の範囲（バイト）。`None` なら何も選ばない。
    pub selected: Option<Range<usize>>,
    pub ok_label: &'static str,
    /// 名前と一緒に選ばせる項目の説明と、最初の値。
    pub checkbox: Option<(&'static str, bool)>,
    /// 空のままでもよいなら、入力欄に薄く出す文。`None` なら、名前を必ず入れさせる。
    pub blank: Option<fn() -> &'static str>,
}

struct NameForm {
    input: Entity<InputState>,
    checkbox: Option<(&'static str, bool)>,
    allows_empty: bool,
    error: Option<SharedString>,
    submit: Submit,
}

impl NameForm {
    /// 入力を渡す。受け取られたら `true`（ダイアログを閉じる）。
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let name = self.input.read(cx).value().trim().to_owned();
        let checked = self.checkbox.is_some_and(|(_, checked)| checked);
        let result = if name.is_empty() && !self.allows_empty {
            Err(tr!("名前を入れてください", "Enter a name", "이름을 입력하세요").into())
        } else {
            (self.submit.clone())(&name, checked, window, cx)
        };
        self.error = result.err();
        cx.notify();
        self.error.is_none()
    }
}

impl Render for NameForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(Input::new(&self.input))
            .when_some(self.error.clone(), |this, error| {
                this.child(div().text_sm().text_color(cx.theme().danger).child(error))
            })
            .when_some(self.checkbox, |this, (label, checked)| {
                this.child(
                    Checkbox::new("option")
                        .label(label)
                        .checked(checked)
                        .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                            this.checkbox = Some((label, *checked));
                            cx.notify();
                        })),
                )
            })
    }
}

/// ダイアログを開く。
pub fn open(
    prompt: NamePrompt,
    submit: impl Fn(&str, bool, &mut Window, &mut App) -> Result<(), SharedString> + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let NamePrompt {
        title,
        initial,
        selected,
        ok_label,
        checkbox,
        blank,
    } = prompt;
    let input = cx.new(|cx| {
        let mut input = InputState::new(window, cx).default_value(initial);
        let placeholder = blank.unwrap_or(|| tr!("名前", "Name", "이름"));
        localization::set_placeholder(&mut input, placeholder, window, cx);
        input
    });
    let form = cx.new(|_| NameForm {
        input: input.clone(),
        checkbox,
        allows_empty: blank.is_some(),
        error: None,
        submit: Rc::new(submit),
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let form = form.clone();
        dialog
            .title(title.clone())
            .w(gpui_kit::px(420.))
            .child(form.clone())
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().child(Button::new("cancel").label(tr!(
                        "キャンセル",
                        "Cancel",
                        "취소"
                    ))))
                    .child(DialogAction::new().child(Button::new("ok").primary().label(ok_label))),
            )
            .on_ok(move |_, window, cx| form.update(cx, |form, cx| form.submit(window, cx)))
    });
    // 開く前にフォーカスを移すと、閉じたときに戻る先がこの入力になってしまう。
    input.update(cx, |input, cx| {
        input.focus(window, cx);
        if let Some(selected) = selected {
            input.set_selected_range(selected, cx);
        }
    });
}
