//! 設定（`settings`）のテーマ・配色・フォントを、すべてのウィンドウの見た目に当てる。

pub mod contrast;
mod palette;
mod theme;

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Theme, ThemeConfig, ThemeMode, ThemeRegistry, TypographyTokens,
};
use gpui_kit::{App, Global, Hsla, Rgba, SharedString, Window, WindowAppearance, px};

use crate::settings::colors::{ColorRole, ColorScheme, Overrides};
use crate::settings::{DEFAULT_FONT_SIZE, Settings, ThemeChoice, fonts};

/// いま当てている設定。変わったものだけを当て直すのに使う。
#[derive(Clone, Debug, PartialEq)]
struct Applied {
    theme: ThemeChoice,
    light: Colors,
    dark: Colors,
    font_family: Option<SharedString>,
    font_size: f32,
}

impl Global for Applied {}

/// ライトかダークの一方の色。
#[derive(Clone, Debug, Default, PartialEq)]
struct Colors {
    scheme: ColorScheme,
    overrides: Overrides,
}

impl Colors {
    fn chosen(dark: bool, cx: &App) -> Self {
        Self {
            scheme: Settings::color_scheme(dark, cx),
            overrides: Settings::color_overrides(dark, cx),
        }
    }

    /// 部品のテーマ。
    fn config(&self, dark: bool, cx: &App) -> Rc<ThemeConfig> {
        let registry = ThemeRegistry::global(cx);
        let base = if dark {
            registry.default_dark_theme()
        } else {
            registry.default_light_theme()
        };
        let config = theme::default_config(dark, base).and_then(|base| {
            if *self == Self::default() {
                return Ok(base);
            }
            theme::config(self.scheme, dark, &self.overrides, &base)
        });
        match config {
            Ok(config) => Rc::new(config),
            Err(error) => {
                eprintln!("配色を組み立てられません: {error}");
                base.clone()
            }
        }
    }
}

/// 起動時に使えなかった色の設定を、まだ知らせていないか。
struct Untold(bool);

impl Global for Untold {}

/// 設定を当て、以後の変更にも合わせる。`Settings::init` の後に呼ぶ。
pub fn init(cx: &mut App) {
    let [light, dark] = [false, true].map(|dark| Colors::default().config(dark, cx));
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    Theme::change(cx.theme().mode, None, cx);
    // 設定を変えていなければ、起動時にはこれより後は何もしない。
    cx.set_global(Applied {
        theme: ThemeChoice::System,
        light: Colors::default(),
        dark: Colors::default(),
        font_family: None,
        font_size: DEFAULT_FONT_SIZE,
    });
    apply(cx);
    let untold = Settings::color_problem(cx).is_some();
    cx.set_global(Untold(untold));
    cx.observe_global::<Settings>(apply).detach();
}

/// 起動時に使えなかった色の設定を、まだ知らせていなければ返す。
pub fn take_untold_problem(cx: &mut App) -> Option<SharedString> {
    if !cx.try_global::<Untold>()?.0 {
        return None;
    }
    cx.set_global(Untold(false));
    Settings::color_problem(cx)
}

fn apply(cx: &mut App) {
    let wanted = Applied {
        theme: Settings::theme(cx),
        light: Colors::chosen(false, cx),
        dark: Colors::chosen(true, cx),
        font_family: Settings::font_family(cx),
        font_size: Settings::font_size(cx),
    };
    let applied = cx.global::<Applied>().clone();
    if wanted == applied {
        return;
    }
    let is_recolored = (&wanted.light, &wanted.dark) != (&applied.light, &applied.dark);
    if is_recolored {
        // 両方を登録しておくと、OS の明暗の切り替えでも、部品がこの配色を使う。
        let light = (wanted.light != applied.light).then(|| wanted.light.config(false, cx));
        let dark = (wanted.dark != applied.dark).then(|| wanted.dark.config(true, cx));
        Theme::update(cx, |theme| {
            if let Some(light) = light {
                theme.light_theme = light;
            }
            if let Some(dark) = dark {
                theme.dark_theme = dark;
            }
        });
    }
    if wanted.theme != applied.theme {
        apply_theme(wanted.theme, cx);
    } else if is_recolored {
        Theme::change(cx.theme().mode, None, cx);
    }
    if (&wanted.font_family, wanted.font_size) != (&applied.font_family, applied.font_size) {
        // 入っていないフォントでは、代わりに等幅でないものが使われるので、既定に戻す。
        let family = wanted
            .font_family
            .clone()
            .filter(|family| fonts::is_usable(family, cx))
            .unwrap_or_else(default_font_family);
        Theme::update(cx, |theme| {
            theme.mono_font_family = family;
            theme.mono_font_size = px(wanted.font_size);
        });
    }
    cx.set_global(wanted);
}

/// 部品の既定の等幅フォント。
pub fn default_font_family() -> SharedString {
    TypographyTokens::default().mono
}

/// いまの画面で `role` に使っている色。
pub fn shown_color(role: ColorRole, theme: &Theme) -> Hsla {
    let color = match role {
        ColorRole::Background => theme.background,
        ColorRole::Foreground => theme.foreground,
        ColorRole::Accent => theme.primary,
        ColorRole::Selection => theme.selection,
        _ => theme
            .highlight_theme
            .style
            .syntax
            .style(role.key())
            .and_then(|style| style.color)
            .unwrap_or(theme.foreground),
    };
    contrast::blend(theme.background, color)
}

/// 色を `0xRRGGBB` にする。透け具合は落とす。GPUI の変換は端数を切り捨て、選んだ色とずれるので、丸める。
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "0〜255 に収まる"
)]
pub fn to_u32(color: Hsla) -> u32 {
    let color = Rgba::from(color);
    let byte = |channel: f32| (channel.clamp(0., 1.) * 255.).round() as u32;
    byte(color.r) << 16 | byte(color.g) << 8 | byte(color.b)
}

fn apply_theme(theme: ThemeChoice, cx: &mut App) {
    // OS が描く部分（タイトルバーやメニュー）も合わせる。
    let (appearance, mode) = match theme {
        ThemeChoice::System => (None, None),
        ThemeChoice::Light => (Some(WindowAppearance::Light), Some(ThemeMode::Light)),
        ThemeChoice::Dark => (Some(WindowAppearance::Dark), Some(ThemeMode::Dark)),
    };
    cx.set_window_appearance(appearance);
    match mode {
        Some(mode) => Theme::change(mode, None, cx),
        None => Theme::sync_system_appearance(None, cx),
    }
}

/// テーマを「システムに合わせる」にしている間、`window` の外観（OS のライト・ダーク）をテーマに
/// 当て、OS 側の切り替えにも追従させる。
///
/// 追従はウィンドウが閉じるまで続く。
pub fn follow_system(window: &mut Window, cx: &mut App) {
    sync(window, cx);
    window.observe_window_appearance(sync).detach();
}

fn sync(window: &mut Window, cx: &mut App) {
    if Settings::theme(cx) == ThemeChoice::System
        && cx.theme().mode != ThemeMode::from(window.appearance())
    {
        Theme::sync_system_appearance(Some(window), cx);
    }
}

/// 組み込みの配色を、ライトとダークの両方で 1 つずつ当てて `check` に渡す。
#[cfg(test)]
pub fn each_scheme(cx: &mut gpui_kit::TestAppContext, mut check: impl FnMut(String, &Theme)) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        Settings::init_with_file(None, cx);
        init(cx);
    });
    for (choice, dark) in [(ThemeChoice::Light, false), (ThemeChoice::Dark, true)] {
        for scheme in ColorScheme::ALL {
            cx.update(|cx| {
                Settings::set_theme(choice, cx);
                Settings::set_color_scheme(dark, scheme, cx);
            });
            cx.read(|cx| {
                assert_eq!(cx.theme().is_dark(), dark);
                check(format!("{scheme:?} {choice:?}"), cx.theme());
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::{ActiveTheme as _, ThemeMode};
    use gpui_kit::{TestAppContext, px};

    use super::contrast::{EDGE, TEXT, blend, contrast};
    use super::{default_font_family, each_scheme, init, shown_color, to_u32};
    use crate::settings::colors::{ColorRole, ColorScheme};
    use crate::settings::{DEFAULT_FONT_SIZE, Item, Settings, ThemeChoice};

    fn setup(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            // 画面に出す既定の大きさと、部品の既定が食い違わない。
            assert_eq!(cx.theme().mono_font_size, px(DEFAULT_FONT_SIZE));
            Settings::init_with_file(None, cx);
            init(cx);
        });
    }

    #[gpui_kit::test]
    fn the_theme_changes_at_once_and_returns_to_the_system(cx: &mut TestAppContext) {
        setup(cx);
        cx.update(|cx| Settings::set_theme(ThemeChoice::Dark, cx));
        assert_eq!(cx.read(|cx| cx.theme().mode), ThemeMode::Dark);
        cx.update(|cx| Settings::reset(Item::Theme, cx));
        // テストの OS の外観はライト。
        assert_eq!(cx.read(|cx| cx.theme().mode), ThemeMode::Light);
    }

    #[gpui_kit::test]
    fn the_font_size_changes_and_survives_a_theme_change(cx: &mut TestAppContext) {
        setup(cx);
        cx.update(|cx| Settings::set_font_size(20., cx));
        cx.update(|cx| Settings::set_theme(ThemeChoice::Dark, cx));
        assert_eq!(cx.read(|cx| cx.theme().mono_font_size), px(20.));
        cx.update(|cx| Settings::reset(Item::FontSize, cx));
        assert_eq!(
            cx.read(|cx| cx.theme().mono_font_size),
            px(DEFAULT_FONT_SIZE)
        );
    }

    #[gpui_kit::test]
    fn a_font_that_is_not_installed_leaves_the_default(cx: &mut TestAppContext) {
        setup(cx);
        let before = cx.read(|cx| cx.theme().mono_font_family.clone());
        cx.update(|cx| Settings::set_font_family(Some("存在しないフォント".into()), cx));
        assert_eq!(cx.read(|cx| cx.theme().mono_font_family.clone()), before);
        assert!(!default_font_family().is_empty());
    }

    /// 既定の配色は部品のもの。色を選ばない限り変えないので、下の目安は、選べる配色だけで確かめる。
    #[gpui_kit::test]
    fn every_scheme_is_readable(cx: &mut TestAppContext) {
        let mut failures = Vec::new();
        each_scheme(cx, |scheme, theme| {
            let mut check = |name: &str, color, background, least: f32| {
                let ratio = contrast(blend(background, color), background);
                if ratio < least {
                    failures.push(format!("{scheme} {name}: {ratio:.2}"));
                }
            };
            let base = theme.background;
            check("foreground", theme.foreground, base, TEXT);
            check(
                "text on selection",
                theme.foreground,
                blend(base, theme.selection),
                TEXT,
            );
            if scheme.starts_with("Default") {
                return;
            }
            let panels = [
                base,
                theme.sidebar,
                theme.title_bar,
                blend(base, theme.list_hover),
                blend(base, theme.list_active),
            ];
            for panel in panels {
                check("foreground on panel", theme.foreground, panel, TEXT);
                check("muted", theme.muted_foreground, panel, TEXT);
                check("link", theme.link, panel, TEXT);
            }
            check("accent", theme.primary, base, EDGE);
            check("active row", theme.list_active_border, base, EDGE);
            check("focus ring", theme.ring, base, EDGE);
            check("caret", theme.caret, base, EDGE);
            check("on accent", theme.primary_foreground, theme.primary, TEXT);
            // 差分の部品は、これらを文字に使い、行に 0.12 の濃さで重ねる。
            let added = blend(base, theme.success.opacity(0.12));
            let removed = blend(base, theme.danger.opacity(0.12));
            check("added", theme.success, base, TEXT);
            check("removed", theme.danger, base, TEXT);
            check("warning", theme.warning, base, TEXT);
            for color in [
                theme.red,
                theme.green,
                theme.yellow,
                theme.blue,
                theme.magenta,
                theme.cyan,
            ] {
                check("graph", color, base, EDGE);
            }
            for role in ColorRole::ALL {
                if matches!(
                    role,
                    ColorRole::Background | ColorRole::Accent | ColorRole::Selection
                ) {
                    continue;
                }
                let color = shown_color(role, theme);
                for background in [base, added, removed] {
                    check(role.key(), color, background, TEXT);
                }
            }
        });
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// 名前が本文の文字のまま残って見えないよう、クエリの使う名前のどれにも、見分けの付く色がある。
    #[gpui_kit::test]
    fn every_syntax_color_differs_from_the_text(cx: &mut TestAppContext) {
        let mut failures = Vec::new();
        each_scheme(cx, |scheme, theme| {
            let channels = |color| {
                let color = to_u32(blend(theme.background, color));
                [16, 8, 0].map(|shift| f64::from(color >> shift & 0xff))
            };
            let text = channels(theme.foreground);
            // コメントは、目立たせない灰色でよい。
            let names = crate::languages::tests::COLORED.into_iter();
            for name in names.filter(|name| *name != "comment") {
                let style = theme.highlight_theme.style.syntax.style(name);
                let Some(color) = style.and_then(|style| style.color) else {
                    failures.push(format!("{scheme} {name}: なし"));
                    continue;
                };
                let distance = std::iter::zip(channels(color), text)
                    .map(|(a, b)| (a - b).powi(2))
                    .sum::<f64>()
                    .sqrt();
                if distance < 40. {
                    failures.push(format!("{scheme} {name}: {distance:.0}"));
                }
            }
        });
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[gpui_kit::test]
    fn chosen_colors_are_used_as_they_are_and_can_be_taken_back(cx: &mut TestAppContext) {
        setup(cx);
        for scheme in [ColorScheme::Default, ColorScheme::Gruvbox] {
            cx.update(|cx| Settings::set_color_scheme(false, scheme, cx));
            let shown = |cx: &gpui_kit::App| {
                ColorRole::ALL.map(|role| to_u32(shown_color(role, cx.theme())))
            };
            let before = cx.read(shown);
            for role in ColorRole::ALL {
                cx.update(|cx| Settings::set_color(false, role, Some(0x0012_3456), cx));
                assert_eq!(
                    cx.read(|cx| to_u32(shown_color(role, cx.theme()))),
                    0x0012_3456,
                    "{scheme:?} {role:?}"
                );
                cx.update(|cx| Settings::set_color(false, role, None, cx));
                assert_eq!(cx.read(shown), before, "{scheme:?} {role:?}");
            }
        }
    }

    #[gpui_kit::test]
    fn each_side_keeps_its_own_scheme(cx: &mut TestAppContext) {
        setup(cx);
        cx.update(|cx| Settings::set_font_size(20., cx));
        let light = cx.read(|cx| cx.theme().background);
        cx.update(|cx| Settings::set_color_scheme(true, ColorScheme::HighContrast, cx));
        // 見えていない側を変えても、いまの画面は変わらない。
        assert_eq!(cx.read(|cx| cx.theme().background), light);
        cx.update(|cx| Settings::set_theme(ThemeChoice::Dark, cx));
        assert_eq!(cx.read(|cx| to_u32(cx.theme().background)), 0);
        assert_eq!(cx.read(|cx| cx.theme().mono_font_size), px(20.));
        cx.update(|cx| Settings::set_theme(ThemeChoice::Light, cx));
        assert_eq!(cx.read(|cx| cx.theme().background), light);
    }
}
