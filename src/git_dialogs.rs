//! Git の操作の前に出すダイアログ（名前の入力と、取り消せない操作の確認）。

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, prelude::FluentBuilder as _,
};

use crate::git::{Operation, ResetMode, short_rev};
use crate::git_state::GitState;

/// 入れた名前と「チェックアウトする」の選択を受け取る。
type Submit = Rc<dyn Fn(String, bool, &mut App)>;

/// 名前を入れるダイアログの中身。
struct NameForm {
    input: Entity<InputState>,
    /// 作った後に切り替えるか。`None` なら選ばせない。
    checkout: Option<bool>,
    error: Option<SharedString>,
    submit: Submit,
}

impl NameForm {
    /// 入力を確かめて渡す。渡せたら `true`（ダイアログを閉じる）。
    fn submit(&mut self, cx: &mut Context<Self>) -> bool {
        let name = self.input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.error = Some("名前を入れてください".into());
        } else if name.contains(char::is_whitespace) {
            self.error = Some("名前に空白は使えません".into());
        } else {
            (self.submit)(name, self.checkout.unwrap_or(false), cx);
            return true;
        }
        cx.notify();
        false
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
            .when_some(self.checkout, |this, checkout| {
                this.child(
                    Checkbox::new("checkout")
                        .label("作ったブランチをチェックアウトする")
                        .checked(checkout)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.checkout = Some(*checked);
                            cx.notify();
                        })),
                )
            })
    }
}

/// 名前を入れるダイアログを開く。
fn prompt_name(
    title: impl Into<SharedString>,
    initial: &str,
    ok_label: &'static str,
    checkout: Option<bool>,
    submit: impl Fn(String, bool, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let title = title.into();
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("名前")
            .default_value(initial.to_owned())
    });
    input.update(cx, |input, cx| input.focus(window, cx));
    let form = cx.new(|_| NameForm {
        input,
        checkout,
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
                    .child(DialogClose::new().child(Button::new("cancel").label("キャンセル")))
                    .child(DialogAction::new().child(Button::new("ok").primary().label(ok_label))),
            )
            .on_ok(move |_, _, cx| form.update(cx, NameForm::submit))
    });
}

/// `start` から新しいブランチを作るダイアログ。
pub fn new_branch(state: Entity<GitState>, start: String, window: &mut Window, cx: &mut App) {
    prompt_name(
        format!("{} から新しいブランチを作る", short_rev(&start)),
        "",
        "作成",
        Some(true),
        move |name, checkout, cx| {
            state.update(cx, |state, cx| {
                state.run(
                    Operation::CreateBranch {
                        name,
                        start: start.clone(),
                        checkout,
                    },
                    cx,
                );
            });
        },
        window,
        cx,
    );
}

pub fn rename_branch(state: Entity<GitState>, from: String, window: &mut Window, cx: &mut App) {
    prompt_name(
        format!("{from} の名前を変える"),
        &from.clone(),
        "名前を変更",
        None,
        move |to, _, cx| {
            state.update(cx, |state, cx| {
                state.run(
                    Operation::RenameBranch {
                        from: from.clone(),
                        to,
                    },
                    cx,
                );
            });
        },
        window,
        cx,
    );
}

pub fn new_tag(state: Entity<GitState>, rev: String, window: &mut Window, cx: &mut App) {
    prompt_name(
        format!("{} にタグを付ける", short_rev(&rev)),
        "",
        "作成",
        None,
        move |name, _, cx| {
            state.update(cx, |state, cx| {
                state.run(
                    Operation::CreateTag {
                        name,
                        rev: rev.clone(),
                    },
                    cx,
                );
            });
        },
        window,
        cx,
    );
}

/// 取り消しにくい操作の前に確かめる。
pub fn confirm(
    state: Entity<GitState>,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    ok_label: impl Into<SharedString>,
    operation: Operation,
    window: &mut Window,
    cx: &mut App,
) {
    let title = title.into();
    let description = description.into();
    let ok_label = ok_label.into();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let state = state.clone();
        let operation = operation.clone();
        alert
            .title(title.clone())
            .description(description.clone())
            .confirm()
            .ok_text(ok_label.clone())
            .ok_variant(ButtonVariant::Danger)
            .cancel_text("キャンセル")
            .on_ok(move |_, _, cx| {
                let operation = operation.clone();
                state.update(cx, |state, cx| state.run(operation, cx));
                true
            })
    });
}

/// ハード リセットは作業ツリーの変更を捨てるので、確かめてから行う。
pub fn reset(
    state: Entity<GitState>,
    rev: &str,
    mode: ResetMode,
    window: &mut Window,
    cx: &mut App,
) {
    let operation = Operation::Reset {
        rev: rev.to_owned(),
        mode,
    };
    if mode == ResetMode::Hard {
        confirm(
            state,
            format!(
                "現在のブランチを {} にハード リセットしますか？",
                short_rev(rev)
            ),
            "コミットしていない変更はすべて失われます。",
            "ハード リセット",
            operation,
            window,
            cx,
        );
    } else {
        state.update(cx, |state, cx| state.run(operation, cx));
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions, point, px,
        size,
    };

    use super::new_branch;
    use crate::git::Repository;
    use crate::git::test_repo::{git, init};
    use crate::git_state::GitState;

    struct Empty;
    impl gpui_kit::Render for Empty {
        fn render(
            &mut self,
            _: &mut gpui_kit::Window,
            _: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            gpui_kit::div()
        }
    }

    #[gpui_kit::test]
    async fn entering_a_name_in_the_dialog_creates_and_checks_out_the_branch(
        cx: &mut TestAppContext,
    ) {
        let dir = init();
        cx.update(gpui_kit::init);
        let repository = Repository::discover(dir.path()).unwrap();
        let handle = cx
            .update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(800.), px(600.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    |_, cx| cx.new(|_| Empty),
                )
            })
            .await
            .expect("open test window")
            .0;
        let state: Entity<GitState> = cx.new(|cx| GitState::new(repository, cx));
        cx.run_until_parked();

        cx.update_window(handle, |_, window, cx| {
            new_branch(state.clone(), "main".into(), window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.input("topic", cx);
            window.press("enter", cx);
        })
        .unwrap();
        cx.executor().allow_parking();
        for _ in 0..100 {
            cx.run_until_parked();
            if git(dir.path(), &["branch", "--list", "topic"]).contains("topic") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        assert!(git(dir.path(), &["branch", "--list", "topic"]).contains("topic"));
        assert_eq!(
            git(dir.path(), &["branch", "--show-current"]).trim(),
            "topic"
        );
    }
}
