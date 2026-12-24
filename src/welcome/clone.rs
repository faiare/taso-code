//! ウェルカム画面から開く、Git のリポジトリをクローンするダイアログ。
//!
//! URL と置き場所のディレクトリを入れると、その下にリポジトリの名前のディレクトリを作ってクローンし、
//! 終わったらプロジェクトとして開く。

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, PathPromptOptions,
    Render, SharedString, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _,
};

use crate::app_data::home_dir;
use crate::git;
use crate::localization::{self, tr, tr_format};
use crate::shutdown;
use crate::windows;

/// クローンのダイアログを開く。
pub fn open(window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| CloneForm::new(window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        let cloning = form.read(cx).cloning;
        let ok_form = form.clone();
        dialog
            .title(tr!("リポジトリをクローン", "Clone repository", "저장소 복제"))
            .w(gpui_kit::px(520.))
            .child(form.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new().child(
                            Button::new("cancel")
                                .label(tr!("キャンセル", "Cancel", "취소"))
                                .disabled(cloning),
                        ),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("clone")
                                .primary()
                                .label(tr!("クローン", "Clone", "복제"))
                                .loading(cloning),
                        ),
                    ),
            )
            // クローンが終わるまでは閉じない。終わったらフォームが閉じる。
            .on_ok(move |_, window, cx| {
                ok_form.update(cx, |form, cx| form.start(window, cx));
                false
            })
            .on_cancel({
                let form = form.clone();
                move |_, _, cx| !form.read(cx).cloning
            })
    });
}

fn parent_label() -> &'static str {
    tr!(
        "置き場所のディレクトリ",
        "Parent directory",
        "상위 디렉터리"
    )
}

struct CloneForm {
    url: Entity<InputState>,
    parent: Entity<InputState>,
    cloning: bool,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl CloneForm {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx
            .new(|cx| InputState::new(window, cx).placeholder("https://github.com/owner/repo.git"));
        let parent_dir = home_dir().map(|dir| dir.display().to_string());
        let parent = cx.new(|cx| {
            let mut input =
                InputState::new(window, cx).default_value(parent_dir.unwrap_or_default());
            localization::set_placeholder(&mut input, parent_label, window, cx);
            input
        });
        url.update(cx, |url, cx| url.focus(window, cx));
        // 入れ直したら、前の失敗の知らせは消す。
        let subscriptions = [&url, &parent]
            .into_iter()
            .map(|input| {
                cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.error = None;
                        cx.notify();
                    }
                })
            })
            .collect();
        Self {
            url,
            parent,
            cloning: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    /// 入力から決まるクローン先。決まらなければ理由を返す。
    fn destination(&self, cx: &App) -> Result<(String, PathBuf), String> {
        let url = self.url.read(cx).value().trim().to_owned();
        if url.is_empty() {
            return Err(tr!("URL を入れてください", "Enter a URL", "URL을 입력하세요").to_owned());
        }
        let name = git::repository_name(&url).ok_or_else(|| {
            tr!(
                "URL からリポジトリの名前が分かりません",
                "The URL doesn't include a repository name",
                "URL에서 저장소 이름을 알 수 없습니다"
            )
            .to_owned()
        })?;
        let parent = self.parent.read(cx).value().trim().to_owned();
        destination(&parent, name).map(|dest| (url, dest))
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cloning {
            return;
        }
        let (url, dest) = match self.destination(cx) {
            Ok(target) => target,
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
                return;
            }
        };
        self.cloning = true;
        self.error = None;
        let shutdown = shutdown::of(cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn({
                    let dest = dest.clone();
                    async move { git::clone(&url, &dest, &shutdown) }
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.cloning = false;
                match result {
                    Ok(()) => match windows::open_project(&dest, cx) {
                        Ok(()) => window.close_dialog(cx),
                        Err(error) => {
                            let dest = dest.display();
                            this.error = Some(
                                tr_format!(
                                    "{dest} を開けません: {error}",
                                    "Couldn't open {dest}: {error}",
                                    "{dest}을(를) 열 수 없습니다: {error}"
                                )
                                .into(),
                            );
                        }
                    },
                    Err(error) => this.error = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 置き場所をダイアログで選ぶ。
    fn choose_parent(window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr!("選択", "Choose", "선택").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = selection.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.parent.update(cx, |parent, cx| {
                    parent.set_value(dir.display().to_string(), window, cx);
                });
            })
            .ok();
        })
        .detach();
    }
}

impl Render for CloneForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let preview = match self.destination(cx) {
            Ok((_, dest)) => {
                let dest = dest.display();
                tr_format!(
                    "{dest} にクローンします",
                    "Will clone into {dest}",
                    "{dest}에 복제합니다"
                )
            }
            Err(_) => String::new(),
        };
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child("URL"))
                    .child(Input::new(&self.url).disabled(self.cloning)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(tr!("置き場所", "Location", "위치")))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .child(Input::new(&self.parent).disabled(self.cloning)),
                            )
                            .child(
                                Button::new("choose-parent")
                                    .label(tr!("選択…", "Choose…", "선택…"))
                                    .disabled(self.cloning)
                                    .on_click(cx.listener(|_, _, window, cx| {
                                        Self::choose_parent(window, cx);
                                    })),
                            ),
                    ),
            )
            .child(div().text_xs().text_color(muted).child(preview))
            .when(self.cloning, |this| {
                this.child(div().text_sm().text_color(muted).child(tr!(
                    "クローンしています…",
                    "Cloning…",
                    "복제하는 중…"
                )))
            })
            .when_some(self.error.clone(), |this, error| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .whitespace_normal()
                        .child(error),
                )
            })
    }
}

/// `parent` の下の `name` を、クローン先として確かめる。
fn destination(parent: &str, name: &str) -> Result<PathBuf, String> {
    if parent.is_empty() {
        return Err(tr!(
            "置き場所を入れてください",
            "Enter a location",
            "위치를 입력하세요"
        )
        .to_owned());
    }
    let parent = Path::new(parent);
    if !parent.is_dir() {
        let parent = parent.display();
        return Err(tr_format!(
            "{parent} はディレクトリではありません",
            "{parent} is not a directory",
            "{parent}은(는) 디렉터리가 아닙니다"
        ));
    }
    let dest = parent.join(name);
    if dest.exists() {
        let dest = dest.display();
        return Err(tr_format!(
            "{dest} はすでにあります",
            "{dest} already exists",
            "{dest}이(가) 이미 있습니다"
        ));
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::destination;

    #[test]
    fn destination_is_a_new_directory_under_the_parent() {
        let parent = tempfile::tempdir().unwrap();
        let parent_str = parent.path().to_str().unwrap();
        assert_eq!(
            destination(parent_str, "repo"),
            Ok(parent.path().join("repo"))
        );

        std::fs::create_dir(parent.path().join("repo")).unwrap();
        assert!(destination(parent_str, "repo").is_err());
        assert!(destination("", "repo").is_err());
        assert!(destination(&format!("{parent_str}/missing"), "repo").is_err());
    }
}
