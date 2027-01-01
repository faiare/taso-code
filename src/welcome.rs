//! ウェルカム画面。プロジェクトを開く・クローンする入口、ファイルだけを開く入口と、最近開いたプロジェクトの一覧を出す。

mod clone;
pub mod first_run;

use std::path::{Path, PathBuf};

use gpui_kit::component::button::Button;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, Context, ElementId, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, div, prelude::FluentBuilder as _, rems,
};

use crate::app_data::home_dir;
use crate::app_update;
use crate::localization::tr;
use crate::recent_projects::RecentProjectsStore;
use crate::windows::{self, CloseWindow};

/// ウェルカム画面のキーの文脈。
pub const CONTEXT: &str = "Welcome";

pub struct Welcome {
    focus_handle: FocusHandle,
    /// 直前に開けなかったプロジェクトの知らせ。
    error: Option<SharedString>,
    home: Option<PathBuf>,
    /// アップデートの状態に合わせて描き直す。
    _updates: Option<Subscription>,
}

impl Welcome {
    /// `error` は、開いたときから出しておく知らせ。
    pub fn new(error: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // ウィンドウのアクション（閉じるなど）は、フォーカスがこのビューの中にあるときに届く。
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        windows::uncover_dialogs(&focus_handle, window, cx);
        Self {
            focus_handle,
            error,
            home: home_dir(),
            _updates: app_update::updater(cx)
                .map(|updater| cx.observe(&updater, |_, _, cx| cx.notify())),
        }
    }

    fn open_recent(&mut self, root: &Path, cx: &mut Context<Self>) {
        self.error = windows::open_recent(root, cx).err();
        cx.notify();
    }

    pub fn show_error(&mut self, error: SharedString, cx: &mut Context<Self>) {
        self.error = Some(error);
        cx.notify();
    }

    /// アップデートについて知らせることがあれば、その文と、ダイアログを開くボタン。
    fn render_update(cx: &Context<Self>) -> Option<impl IntoElement> {
        let message = app_update::updater(cx)?.read(cx).summary()?;
        Some(
            h_flex()
                .gap_2()
                .items_center()
                .text_sm()
                .child(
                    div()
                        .id("update-available")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(message.clone())
                        .child(message),
                )
                .child(
                    Button::new("show-update")
                        .small()
                        .label(tr!("詳細…", "Details…", "자세히…"))
                        .on_click(|_, _, cx| cx.defer(windows::show_update)),
                ),
        )
    }

    fn render_recent(&self, cx: &mut Context<Self>) -> AnyElement {
        let recent = RecentProjectsStore::recent(cx).paths().to_vec();
        if recent.is_empty() {
            return div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(tr!(
                    "最近開いたプロジェクトはありません。「開く…」でディレクトリを選んでください",
                    "No recent projects. Click “Open…” to choose a directory",
                    "최근에 연 프로젝트가 없습니다. ‘열기…’를 눌러 디렉터리를 선택하세요"
                ))
                .into_any_element();
        }
        let rows: Vec<_> = recent
            .into_iter()
            .map(|root| self.render_row(root, cx))
            .collect();
        div()
            .id("recent-projects")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(v_flex().gap_0p5().children(rows))
            .into_any_element()
    }

    fn render_row(&self, root: PathBuf, cx: &mut Context<Self>) -> ListItem {
        let name: SharedString = root
            .file_name()
            .map_or_else(
                || root.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            )
            .into();
        let path: SharedString = display_path(&root, self.home.as_deref()).into();
        ListItem::new(ElementId::Name(root.to_string_lossy().into_owned().into()))
            .w_full()
            .py_1()
            .px_2()
            .rounded_md()
            .accessibility_label(format!("{name} {path}"))
            .child(
                v_flex()
                    .min_w_0()
                    .child(div().text_sm().font_medium().truncate().child(name))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(path),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open_recent(&root, cx)))
    }
}

impl Render for Welcome {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .size_full()
            .items_center()
            .p_8()
            .gap_6()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(div().text_xl().font_semibold().child("Taso Code"))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("open-project")
                            .label(tr!("開く…", "Open…", "열기…"))
                            .tooltip(tr!(
                                "ディレクトリを選んでプロジェクトとして開く",
                                "Choose a directory and open it as a project",
                                "디렉터리를 선택해 프로젝트로 열기"
                            ))
                            .on_click(|_, _, cx| windows::prompt_for_project(cx)),
                    )
                    .child(
                        Button::new("open-files")
                            .label(tr!("ファイルを開く…", "Open files…", "파일 열기…"))
                            .tooltip(tr!(
                                "プロジェクトを開かずに、ファイルだけを編集する",
                                "Edit files without opening a project",
                                "프로젝트를 열지 않고 파일만 편집"
                            ))
                            .on_click(|_, _, cx| windows::prompt_for_files(cx)),
                    )
                    .child(
                        Button::new("clone-repository")
                            .label(tr!("クローン…", "Clone…", "복제…"))
                            .tooltip(tr!(
                                "Git のリポジトリをクローンしてプロジェクトとして開く",
                                "Clone a Git repository and open it as a project",
                                "Git 저장소를 복제해 프로젝트로 열기"
                            ))
                            .on_click(|_, window, cx| clone::open(window, cx)),
                    ),
            )
            .children(Self::render_update(cx))
            .child(
                v_flex()
                    .w_full()
                    .max_w(rems(36.))
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .when_some(self.error.clone(), |this, error| {
                        this.child(
                            div()
                                .id("open-error")
                                .role(Role::Alert)
                                .test_support()
                                .aria_label(error.clone())
                                .text_sm()
                                .text_color(cx.theme().danger)
                                .child(error),
                        )
                    })
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr!(
                                "最近のプロジェクト",
                                "Recent projects",
                                "최근 프로젝트"
                            )),
                    )
                    .child(self.render_recent(cx)),
            )
    }
}

/// 利用者に見せるパス。ホームディレクトリの下なら `~` で始める。
pub fn display_path(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::display_path;

    #[test]
    fn display_path_abbreviates_the_home_directory() {
        let home = Some(Path::new("/Users/me"));
        assert_eq!(
            display_path(Path::new("/Users/me/src/app"), home),
            "~/src/app"
        );
        assert_eq!(display_path(Path::new("/Users/me"), home), "~");
        assert_eq!(display_path(Path::new("/Users/meme"), home), "/Users/meme");
        assert_eq!(display_path(Path::new("/opt/app"), None), "/opt/app");
    }
}
