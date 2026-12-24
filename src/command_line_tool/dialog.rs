//! コマンドを入れるときのダイアログ。

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
    px,
};

use super::{Existing, PathLine, Setup, existing, install};
use crate::welcome::display_path;

/// 入れようとした結果。
enum Outcome {
    Installed,
    /// 別のものがあるので、置き換えてよいかを確かめる。
    Occupied(Existing),
    Failed(String),
}

/// コマンドを入れる。別のものがすでにあれば、置き換えてよいかを確かめる。
pub fn open(setup: Setup, window: &mut Window, cx: &mut App) {
    start(setup, false, window, cx);
}

fn start(setup: Setup, replace: bool, window: &mut Window, cx: &mut App) {
    let working = cx.background_spawn({
        let setup = setup.clone();
        async move { attempt(&setup, replace) }
    });
    window
        .spawn(cx, async move |cx| {
            let outcome = working.await;
            cx.update(|window, cx| match outcome {
                Outcome::Installed => show_installed(&setup, window, cx),
                Outcome::Occupied(existing) => confirm_replacing(setup, &existing, window, cx),
                Outcome::Failed(reason) => show_failure(reason, window, cx),
            })
            .ok();
        })
        .detach();
}

fn attempt(setup: &Setup, replace: bool) -> Outcome {
    let link = setup.link();
    let script = match setup.script() {
        Ok(script) => script,
        Err(reason) => return Outcome::Failed(reason.to_string()),
    };
    let result = existing(&link, &script).and_then(|existing| match existing {
        Existing::Installed => Ok(Outcome::Installed),
        Existing::Link(_) | Existing::Other if !replace => Ok(Outcome::Occupied(existing)),
        _ => install(&link, &script, replace).map(|()| Outcome::Installed),
    });
    result.unwrap_or_else(|error| {
        Outcome::Failed(format!("{} を作れません（{error}）", link.display()))
    })
}

fn show_failure(reason: String, window: &mut Window, cx: &mut App) {
    let reason = SharedString::from(reason);
    window.open_alert_dialog(cx, move |alert, _, _| {
        alert
            .title("コマンドラインツールを入れられません")
            .description(message("command-line-tool-failure", reason.clone()))
            .ok_text("閉じる")
    });
}

fn confirm_replacing(setup: Setup, existing: &Existing, window: &mut Window, cx: &mut App) {
    let link = display_path(&setup.link(), Some(&setup.home));
    let text = SharedString::from(match existing {
        Existing::Link(target) => {
            format!(
                "{link} は、いまは {} を指しています。",
                display_path(target, Some(&setup.home))
            )
        }
        _ => format!("{link} に、別のファイルがあります。置き換えると、元には戻せません。"),
    });
    window.open_alert_dialog(cx, move |alert, _, _| {
        let setup = setup.clone();
        alert
            .title("すでにある taso を置き換えますか？")
            .description(message("command-line-tool-existing", text.clone()))
            .confirm()
            .ok_text("置き換える")
            .cancel_text("キャンセル")
            .on_ok(move |_, window, cx| {
                start(setup.clone(), true, window, cx);
                true
            })
    });
}

/// 入れた場所と、`PATH` に足す 1 行を見せる。
fn show_installed(setup: &Setup, window: &mut Window, cx: &mut App) {
    let PathLine { line, file } = PathLine::for_shell(&setup.shell);
    let installed = SharedString::from(format!(
        "{} に入れました。",
        display_path(&setup.link(), Some(&setup.home))
    ));
    let hint = SharedString::from(format!(
        "まだ PATH に入れていなければ、次の 1 行を{}に足して、ターミナルを開き直してください。",
        file.map_or_else(
            || "シェルの設定ファイル".to_owned(),
            |file| format!(" {file} ")
        )
    ));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title("コマンドラインツール taso")
            .w(px(520.))
            .child(
                v_flex()
                    .gap_3()
                    .text_sm()
                    .child(message("command-line-tool-installed", installed.clone()))
                    .child(message("command-line-tool-hint", hint.clone()))
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_between()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(cx.theme().muted)
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(message("command-line-tool-path", line.into()))
                            .child(Clipboard::new("copy-path-line").value(line)),
                    ),
            )
            .footer(
                DialogFooter::new().child(
                    DialogClose::new().child(Button::new("close").primary().label("閉じる")),
                ),
            )
    });
}

fn message(id: &'static str, text: SharedString) -> impl IntoElement {
    div()
        .id(id)
        .min_w_0()
        .role(Role::Label)
        .test_support()
        .aria_label(text.clone())
        .child(text)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};

    use super::super::tests::bundle;
    use super::super::{Existing, Setup, existing};
    use crate::editor_tabs::tests::{click, has, render, setup as open_window};
    use crate::test_wait::wait_until;

    fn start(cx: &mut TestAppContext, handle: AnyWindowHandle, setup: &Setup) {
        let setup = setup.clone();
        cx.update_window(handle, |_, window, cx| super::open(setup, window, cx))
            .unwrap();
    }

    fn wait(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) {
        wait_until(cx, |cx| {
            render(cx, handle);
            has(cx, handle, id)
        });
    }

    fn label(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) -> String {
        cx.update_window(handle, |_, window, _| {
            window.find(id).label().unwrap().to_owned()
        })
        .unwrap()
    }

    #[gpui_kit::test]
    async fn installing_shows_the_line_to_add_and_copies_it(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let setup = bundle(temp.path());
        let (handle, _) = open_window(cx).await;

        start(cx, handle, &setup);

        wait(cx, handle, "command-line-tool-path");
        assert_eq!(
            label(cx, handle, "command-line-tool-installed"),
            "~/.taso/bin/taso に入れました。"
        );
        assert!(label(cx, handle, "command-line-tool-hint").contains(" ~/.zshrc "));
        let script = setup.script().unwrap();
        assert_eq!(
            existing(&setup.link(), &script).unwrap(),
            Existing::Installed
        );
        // シェルの設定には触れない。
        assert_eq!(fs::read_dir(&setup.home).unwrap().count(), 1);

        click(cx, handle, "copy-path-line");
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some(label(cx, handle, "command-line-tool-path"))
        );
    }

    #[gpui_kit::test]
    async fn another_command_is_replaced_only_after_asking(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let setup = bundle(temp.path());
        let link = setup.link();
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        fs::write(&link, "mine").unwrap();
        let (handle, _) = open_window(cx).await;

        start(cx, handle, &setup);
        wait(cx, handle, "command-line-tool-existing");
        assert_eq!(fs::read_to_string(&link).unwrap(), "mine");
        click(cx, handle, "ok");

        wait(cx, handle, "command-line-tool-path");
        let script = setup.script().unwrap();
        assert_eq!(existing(&link, &script).unwrap(), Existing::Installed);
    }
}
