//! 配色の設定。ライトとダークの配色を選び、いま見えている側の色を 1 つずつ変える。

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::color_picker::{ColorPickerEvent, ColorPickerState, ColorSelect};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, Theme, ThemeConfig, h_flex, v_flex,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, HighlightStyle, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, StyledText, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::categories::title;
use super::labeled;
use crate::appearance;
use crate::localization::{tr, tr_format};
use crate::settings::colors::{ColorRole, ColorScheme};
use crate::settings::{Item, Settings};

/// 見本のコードと、その構文の名前。
const SAMPLE: [(&str, &str); 16] = [
    ("fn ", "keyword"),
    ("total", "function"),
    ("(", ""),
    ("item", "variable"),
    (") -> ", ""),
    ("Price", "type"),
    (" { ", ""),
    ("item", "variable"),
    (".", ""),
    ("cost", "property"),
    (" + ", ""),
    ("sum", "function"),
    ("(", ""),
    ("\"tax\"", "string"),
    (", ", ""),
    ("8", "number"),
];
const SAMPLE_END: [(&str, &str); 2] = [(") } ", ""), ("// yen", "comment")];

/// 配色を選ぶ欄と、その見本。設定の画面の描画で使う。
pub fn scheme(dark: bool, cx: &App) -> (impl IntoElement + use<>, impl IntoElement + use<>) {
    let item = if dark {
        Item::DarkColors
    } else {
        Item::LightColors
    };
    let current = Settings::color_scheme(dark, cx);
    let (label, shown) = (title(item), scheme_name(current));
    let id = if dark { "dark-colors" } else { "light-colors" };
    let menu = Button::new(id)
        .outline()
        .small()
        .label(shown)
        .accessibility_label(SharedString::from(format!("{label}: {shown}")))
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            ColorScheme::ALL.into_iter().fold(menu, |menu, scheme| {
                menu.item(
                    PopupMenuItem::new(scheme_name(scheme))
                        .checked(scheme == current)
                        .on_click(move |_, _, cx| Settings::set_color_scheme(dark, scheme, cx)),
                )
            })
        });
    let theme = cx.theme();
    let config = if dark {
        &theme.dark_theme
    } else {
        &theme.light_theme
    };
    (menu, sample(config, cx))
}

/// `config` の色で書いた短いコード。いま見えていない側の配色も、選びながら確かめられる。
fn sample(config: &Rc<ThemeConfig>, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let style = config.highlight.as_ref();
    let foreground = config
        .colors
        .foreground
        .as_deref()
        .and_then(|color| gpui_kit::component::try_parse_color(color).ok());
    let mut text = String::new();
    let mut highlights = Vec::new();
    for (part, name) in SAMPLE.into_iter().chain(SAMPLE_END) {
        let start = text.len();
        text.push_str(part);
        if let Some(style) = style.and_then(|style| style.syntax.style(name)) {
            highlights.push((
                start..text.len(),
                HighlightStyle {
                    color: style.color,
                    ..HighlightStyle::default()
                },
            ));
        }
    }
    div()
        .px_3()
        .py_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(theme.mono_font_family.clone())
        .text_sm()
        .when_some(
            style.and_then(|style| style.editor_background),
            gpui_kit::Styled::bg,
        )
        .when_some(foreground, gpui_kit::Styled::text_color)
        .child(StyledText::new(text).with_highlights(highlights))
}

fn scheme_name(scheme: ColorScheme) -> &'static str {
    match scheme {
        ColorScheme::Default => tr!("既定", "Default", "기본값"),
        ColorScheme::JetBrains => tr!("JetBrains 風", "JetBrains style", "JetBrains 스타일"),
        ColorScheme::GitHub => "GitHub",
        ColorScheme::Gruvbox => "Gruvbox",
        ColorScheme::Everforest => "Everforest",
        ColorScheme::HighContrast => tr!("高コントラスト", "High contrast", "고대비"),
    }
}

/// 配色の上に重ねる色の一覧。
pub struct ColorsView {
    /// ボタンが消えたときに、フォーカスを戻す先。
    focus_handle: FocusHandle,
    pickers: Vec<(ColorRole, Entity<ColorPickerState>)>,
    _subscriptions: Vec<Subscription>,
}

impl ColorsView {
    pub fn new(focus_handle: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![cx.observe_global_in::<Theme>(window, Self::follow_theme)];
        let pickers = ColorRole::ALL
            .into_iter()
            .map(|role| {
                let color = appearance::shown_color(role, cx.theme());
                let picker = cx.new(|cx| ColorPickerState::new(window, cx).default_value(color));
                subscriptions.push(cx.subscribe(&picker, move |_, _, event, cx| {
                    let ColorPickerEvent::Change(color) = event;
                    let color = color.map(appearance::to_u32);
                    Settings::set_color(cx.theme().is_dark(), role, color, cx);
                }));
                (role, picker)
            })
            .collect();
        Self {
            focus_handle,
            pickers,
            _subscriptions: subscriptions,
        }
    }

    /// 配色や明暗が変わったら、欄の色も合わせる。同じ色なら、動かしている途中のつまみに触れない。
    fn follow_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (role, picker) in &self.pickers {
            let color = appearance::shown_color(*role, cx.theme());
            let shown = picker.read(cx).value().map(appearance::to_u32);
            if shown != Some(appearance::to_u32(color)) {
                picker.update(cx, |picker, cx| picker.set_value(color, window, cx));
            }
        }
        cx.notify();
    }

    fn reset_button(
        &self,
        id: String,
        label: String,
        reset: impl Fn(&mut App) + 'static,
    ) -> Button {
        let focus_handle = self.focus_handle.clone();
        Button::new(SharedString::from(id))
            .ghost()
            .small()
            .icon(IconName::Undo2)
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(move |_, window, cx| {
                reset(cx);
                // 押したボタンは消えるので、フォーカスを画面に戻す。
                focus_handle.focus(window, cx);
            })
    }

    fn render_color(
        &self,
        role: ColorRole,
        picker: &Entity<ColorPickerState>,
        dark: bool,
        is_changed: bool,
    ) -> impl IntoElement + use<> {
        let (key, name) = (role.key(), role.name());
        let reset = is_changed.then(|| {
            let label = tr_format!(
                "{name}の色を配色の色に戻す",
                "Reset color to the scheme: {name}",
                "색 구성표의 색으로 재설정: {name}"
            );
            self.reset_button(format!("reset-color:{key}"), label, move |cx| {
                Settings::set_color(dark, role, None, cx);
            })
        });
        labeled(
            name,
            h_flex().min_w_0().gap_1().children(reset).child(
                ColorSelect::new(picker)
                    .small()
                    .w(px(COLOR_WIDTH))
                    .accessibility_label(name),
            ),
        )
    }
}

/// 色の欄の幅。
const COLOR_WIDTH: f32 = 144.;

impl Render for ColorsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = cx.theme().is_dark();
        let overrides = Settings::color_overrides(dark, cx);
        let rows: Vec<_> = self
            .pickers
            .iter()
            .map(|(role, picker)| {
                let is_changed = overrides.iter().any(|(changed, _)| changed == role);
                self.render_color(*role, picker, dark, is_changed)
            })
            .collect();
        let note = if dark {
            tr!(
                "いま表示しているダークの配色に重ねます。ライトの色は、ライトの表示にすると変えられます。",
                "These replace colors in the dark scheme shown now. Switch to light to change its colors.",
                "지금 표시 중인 다크 색 구성표에 덧씌웁니다. 라이트 색은 라이트로 전환하면 변경할 수 있습니다."
            )
        } else {
            tr!(
                "いま表示しているライトの配色に重ねます。ダークの色は、ダークの表示にすると変えられます。",
                "These replace colors in the light scheme shown now. Switch to dark to change its colors.",
                "지금 표시 중인 라이트 색 구성표에 덧씌웁니다. 다크 색은 다크로 전환하면 변경할 수 있습니다."
            )
        };
        let reset = Settings::has_color_overrides(dark, cx).then(|| {
            let label = tr!(
                "いまの側の色をすべて配色の色に戻す",
                "Reset all colors shown now to the scheme",
                "지금 표시 중인 색을 모두 색 구성표의 색으로 재설정"
            );
            self.reset_button("reset-colors".to_owned(), label.to_owned(), move |cx| {
                Settings::reset_colors(dark, cx);
            })
        });
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_4()
                    .justify_between()
                    .child(
                        div()
                            .min_w_0()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(note),
                    )
                    .child(div().flex_none().children(reset)),
            )
            .children(rows)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::component::ActiveTheme as _;

    use super::ColorsView;
    use crate::appearance::{self, to_u32};
    use crate::settings::colors::{ColorRole, ColorScheme};
    use crate::settings::{Settings, ThemeChoice};

    #[gpui_kit::test]
    fn a_picked_color_is_used_only_on_the_side_shown(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            Settings::init_with_file(None, cx);
            appearance::init(cx);
        });
        let (view, cx) =
            cx.add_window_view(|window, cx| ColorsView::new(cx.focus_handle(), window, cx));
        let picker = view.read_with(cx, |view, _| {
            let (role, picker) = &view.pickers[0];
            assert_eq!(*role, ColorRole::Background);
            picker.clone()
        });
        picker.update_in(cx, |picker, window, cx| {
            picker.commit_hex("#123456", window, cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| to_u32(cx.theme().background)), 0x0012_3456);
        assert_eq!(
            cx.read(|cx| Settings::color_overrides(false, cx)),
            [(ColorRole::Background, 0x0012_3456)]
        );

        // 欄は、いま見えている側の配色に合わせて変わる。変わったことを、選んだ色として保存しない。
        cx.update(|_, cx| {
            Settings::set_color_scheme(true, ColorScheme::HighContrast, cx);
            Settings::set_theme(ThemeChoice::Dark, cx);
        });
        cx.run_until_parked();
        let shown = picker.read_with(cx, |picker, _| picker.value().map(to_u32));
        assert_eq!(shown, Some(0));
        assert_eq!(cx.read(|cx| Settings::color_overrides(true, cx)).len(), 0);
    }
}
