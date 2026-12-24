//! 選ぶとその場で効く、言語・テーマ・キーの組の選択欄。設定の画面と、初めての起動で使う。

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::{App, IntoElement};

use crate::localization::{Language, tr, tr_format};
use crate::settings::{KeymapScheme, Settings, ThemeChoice};

/// 画面の言語。
pub fn language(cx: &App) -> impl IntoElement + use<> {
    let current = Settings::language(cx);
    let name = |language: Option<Language>| {
        language.map_or_else(
            || tr!("システムに合わせる", "Match system", "시스템 설정에 맞춤"),
            Language::name,
        )
    };
    let shown = name(current);
    Button::new("language")
        .outline()
        .small()
        .label(shown)
        .accessibility_label(tr_format!(
            "言語: {shown}",
            "Language: {shown}",
            "언어: {shown}"
        ))
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            std::iter::once(None)
                .chain(Language::ALL.map(Some))
                .fold(menu, |menu, language| {
                    menu.item(
                        PopupMenuItem::new(name(language))
                            .checked(language == current)
                            .on_click(move |_, _, cx| Settings::set_language(language, cx)),
                    )
                })
        })
}

/// テーマ。
pub fn theme(cx: &App) -> impl IntoElement + use<> {
    let current = Settings::theme(cx);
    let shown = theme_name(current);
    Button::new("theme")
        .outline()
        .small()
        .label(shown)
        .accessibility_label(tr_format!(
            "テーマ: {shown}",
            "Theme: {shown}",
            "테마: {shown}"
        ))
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            ThemeChoice::ALL.into_iter().fold(menu, |menu, theme| {
                menu.item(
                    PopupMenuItem::new(theme_name(theme))
                        .checked(theme == current)
                        .on_click(move |_, _, cx| Settings::set_theme(theme, cx)),
                )
            })
        })
}

/// キーの組。
pub fn keymap(cx: &App) -> impl IntoElement + use<> {
    let current = Settings::keymap(cx);
    let shown = keymap_name(current);
    Button::new("keymap")
        .outline()
        .small()
        .label(shown)
        .accessibility_label(tr_format!(
            "キーの組: {shown}",
            "Keymap preset: {shown}",
            "키맵 프리셋: {shown}"
        ))
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            KeymapScheme::ALL.into_iter().fold(menu, |menu, scheme| {
                menu.item(
                    PopupMenuItem::new(keymap_name(scheme))
                        .checked(scheme == current)
                        .on_click(move |_, _, cx| Settings::set_keymap(scheme, cx)),
                )
            })
        })
}

fn theme_name(theme: ThemeChoice) -> &'static str {
    match theme {
        ThemeChoice::System => tr!("システムに合わせる", "Match system", "시스템 설정에 맞춤"),
        ThemeChoice::Light => tr!("ライト", "Light", "라이트"),
        ThemeChoice::Dark => tr!("ダーク", "Dark", "다크"),
    }
}

fn keymap_name(scheme: KeymapScheme) -> &'static str {
    match scheme {
        KeymapScheme::JetBrains => "JetBrains",
        KeymapScheme::VsCode => "VS Code",
        KeymapScheme::Vim => "Vim",
    }
}
