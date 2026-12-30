//! ファイルごとにまとめた一覧（問題・使用箇所・検索・TODO など）の、共通の見た目。

use std::path::Path;

use gpui_kit::component::list::ListItem;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, px,
};

use crate::localization::{plural, tr_format};

/// 1 行の高さ。
pub const ROW_HEIGHT: f32 = 24.;

/// ファイルの見出し。`path` は、`root` の中ならそこからのパスで出す。
pub fn file_row(id: ElementId, root: &Path, path: &Path, count: usize, cx: &App) -> AnyElement {
    let shown = path.strip_prefix(root).unwrap_or(path);
    let name = shown
        .file_name()
        .map_or_else(String::new, |name| one_line(&name.to_string_lossy()));
    let dir = shown
        .parent()
        .map_or_else(String::new, |dir| one_line(&dir.display().to_string()));
    let muted = cx.theme().muted_foreground;
    let items = plural(count, "item", "items");
    let counted = tr_format!("{count} 件", "{count} {items}", "{count}개");
    let whole = shown.display();
    h_flex()
        .id(id)
        .role(Role::ListItem)
        .test_support()
        .aria_label(tr_format!(
            "{whole}、{counted}",
            "{whole}, {counted}",
            "{whole}, {counted}"
        ))
        .h(px(ROW_HEIGHT))
        .w_full()
        .px_2()
        .gap_2()
        .text_sm()
        .child(div().flex_none().font_semibold().child(name))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(muted)
                .child(dir),
        )
        .child(div().flex_none().text_xs().text_color(muted).child(counted))
        .into_any_element()
}

/// ファイルの中の 1 行。`shown` は文 `text` の見せ方で、`action` は右端に置くボタン。
pub fn line_row(
    id: ElementId,
    number: u32,
    text: &str,
    shown: impl IntoElement,
    action: Option<AnyElement>,
    cx: &App,
) -> ListItem {
    let theme = cx.theme();
    ListItem::new(id)
        .h(px(ROW_HEIGHT))
        .w_full()
        .py_0()
        .pl_2()
        .pr_2()
        .rounded_none()
        .text_sm()
        .role(Role::ListItem)
        .accessibility_label(tr_format!(
            "{number} 行、{text}",
            "Line {number}, {text}",
            "{number}줄, {text}"
        ))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_3()
                .child(
                    h_flex()
                        .flex_none()
                        .w(px(56.))
                        .justify_end()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(number.to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .child(shown),
                )
                .children(action),
        )
}

/// 改行などを含む名前も、1 行に出す。
fn one_line(name: &str) -> String {
    name.replace(char::is_control, " ")
}

/// 一覧の代わりに出す文。
pub fn message(id: &'static str, text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let text = text.into();
    v_flex()
        .id(id)
        .role(Role::Status)
        .test_support()
        .aria_label(text.clone())
        .size_full()
        .items_center()
        .justify_center()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}
