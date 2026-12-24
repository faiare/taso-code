//! 設定（`settings`）のテーマとフォントを、すべてのウィンドウの見た目に当てる。

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode, TypographyTokens};
use gpui_kit::{App, Global, SharedString, Window, WindowAppearance, px};

use crate::settings::{DEFAULT_FONT_SIZE, Settings, ThemeChoice, fonts};

/// いま当てている設定。変わったものだけを当て直すのに使う。
#[derive(Clone, Debug, PartialEq)]
struct Applied {
    theme: ThemeChoice,
    font_family: Option<SharedString>,
    font_size: f32,
}

impl Global for Applied {}

/// 設定を当て、以後の変更にも合わせる。`Settings::init` の後に呼ぶ。
pub fn init(cx: &mut App) {
    // 部品の既定。設定を変えていなければ、起動時には何もしない。
    cx.set_global(Applied {
        theme: ThemeChoice::System,
        font_family: None,
        font_size: DEFAULT_FONT_SIZE,
    });
    apply(cx);
    cx.observe_global::<Settings>(apply).detach();
}

fn apply(cx: &mut App) {
    let wanted = Applied {
        theme: Settings::theme(cx),
        font_family: Settings::font_family(cx),
        font_size: Settings::font_size(cx),
    };
    let applied = cx.global::<Applied>().clone();
    if wanted == applied {
        return;
    }
    if wanted.theme != applied.theme {
        apply_theme(wanted.theme, cx);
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

#[cfg(test)]
mod tests {
    use gpui_kit::component::{ActiveTheme as _, ThemeMode};
    use gpui_kit::{TestAppContext, px};

    use super::{default_font_family, init};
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
}
