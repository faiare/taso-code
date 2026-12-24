//! 設定の画面。変えた項目は、その場で効かせて保存する。

mod formatting;

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState, NumberInput};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window,
    div, prelude::FluentBuilder as _,
};

use super::keymap_view::KeymapView;
use super::{Item, KeymapScheme, MAX_FONT_SIZE, MIN_FONT_SIZE, Settings, ThemeChoice, fonts};
use crate::app_data::home_dir;
use crate::appearance::default_font_family;
use crate::keymap;
use crate::localization::{Language, tr, tr_format};
use crate::lsp::LanguageServers;
use crate::notifications::Notice;
use crate::welcome::display_path;
use crate::windows::{self, CloseWindow};

/// 設定の画面のキーの文脈。
pub const CONTEXT: &str = "Settings";

pub struct SettingsView {
    focus_handle: FocusHandle,
    font_size: Entity<InputState>,
    keymap: Entity<KeymapView>,
    /// 選べるフォント。調べ終わるまでは `None`。
    families: Option<Vec<SharedString>>,
    home: Option<PathBuf>,
    /// 整形の設定を直している言語。`None` なら、すべての言語の既定。
    formatting_language: Option<&'static str>,
    _loading_families: Task<()>,
    _subscriptions: [Subscription; 2],
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // ウィンドウを閉じるアクションは、フォーカスがこのビューの中にあるときに届く。
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let font_size = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(Settings::font_size(cx).to_string())
                .step(1.)
                .min(MIN_FONT_SIZE.into())
                .max(MAX_FONT_SIZE.into())
        });
        let typed = cx.subscribe_in(&font_size, window, Self::font_size_typed);
        let changed = cx.observe_global_in::<Settings>(window, |this, window, cx| {
            // 打ちかけの文字は、同じ大きさを表している間は書き換えない。
            if this.typed_font_size(cx) != Some(Settings::font_size(cx)) {
                this.show_font_size(window, cx);
            }
            cx.notify();
        });
        // すべてのフォントを調べるのは時間がかかるので、画面を開いてから行う。
        let families = fonts::monospace_families(cx);
        let loading_families = cx.spawn(async move |this, cx| {
            let families = families.await;
            this.update(cx, |this, cx| {
                this.families = Some(families);
                cx.notify();
            })
            .ok();
        });
        Self {
            focus_handle,
            font_size,
            keymap: cx.new(|cx| KeymapView::new(window, cx)),
            families: None,
            home: home_dir(),
            formatting_language: None,
            _loading_families: loading_families,
            _subscriptions: [typed, changed],
        }
    }

    fn typed_font_size(&self, cx: &App) -> Option<f32> {
        self.font_size.read(cx).value().trim().parse().ok()
    }

    fn show_font_size(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = Settings::font_size(cx).to_string();
        self.font_size
            .update(cx, |input, cx| input.set_value(text, window, cx));
    }

    fn font_size_typed(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typed = self
            .typed_font_size(cx)
            .filter(|size| (MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(size));
        match (event, typed) {
            // 範囲の外は、「14」と打つ途中の「1」かもしれないので、使わずに待つ。
            (InputEvent::Change, Some(size)) => Settings::set_font_size(size, cx),
            (InputEvent::Blur, None) => self.show_font_size(window, cx),
            _ => {}
        }
    }

    /// ディレクトリを選ばせて、探す場所に足す。
    fn add_directories(window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("追加".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(selection) = selection.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| match selection {
                Ok(paths) => {
                    for path in paths.unwrap_or_default() {
                        this.add_directory(&path, window, cx);
                    }
                }
                Err(error) => Notice::error(error.to_string())
                    .title("ディレクトリを選ぶダイアログを開けません")
                    .show_toast(window, cx),
            })
            .ok();
        })
        .detach();
    }

    fn add_directory(&self, dir: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if !Settings::add_tool_directory(dir, cx) {
            Notice::warning(format!(
                "{} は、名前に PATH で使えない文字があるため追加できません。",
                display_path(dir, self.home.as_deref())
            ))
            .show_toast(window, cx);
        }
    }

    /// `item` を既定に戻すボタン。既定のままなら出さない。
    fn reset_button(item: Item, title: &str, cx: &mut Context<Self>) -> Option<Button> {
        let label = format!("{title}を既定に戻す");
        Settings::is_changed(item, cx).then(|| {
            Button::new(SharedString::from(format!("reset-{}", item.key())))
                .ghost()
                .small()
                .icon(IconName::Undo2)
                .accessibility_label(label.clone())
                .tooltip(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    Settings::reset(item, cx);
                    // 押したボタンは消えるので、フォーカスを画面に戻す（なくすとキーが届かない）。
                    this.focus_handle.focus(window, cx);
                }))
        })
    }

    /// 題と操作を 1 行に並べる。
    fn row(
        item: Item,
        title: &'static str,
        control: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .gap_4()
            .justify_between()
            .child(div().flex_none().text_sm().child(title))
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1()
                    .children(Self::reset_button(item, title, cx))
                    .child(control),
            )
    }

    fn render_display_language(cx: &mut Context<Self>) -> impl IntoElement {
        let current = Settings::language(cx);
        let name = |language: Option<Language>| {
            language.map_or_else(
                || tr!("システムに合わせる", "Match system", "시스템 설정에 맞춤"),
                Language::name,
            )
        };
        let shown = name(current);
        let control = Button::new("language")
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
            });
        Self::row(Item::Language, tr!("言語", "Language", "언어"), control, cx)
    }

    fn render_theme(cx: &mut Context<Self>) -> impl IntoElement {
        let current = Settings::theme(cx);
        let control = Button::new("theme")
            .outline()
            .small()
            .label(theme_name(current))
            .accessibility_label(format!("テーマ: {}", theme_name(current)))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                ThemeChoice::ALL.into_iter().fold(menu, |menu, theme| {
                    menu.item(
                        PopupMenuItem::new(theme_name(theme))
                            .checked(theme == current)
                            .on_click(move |_, _, cx| Settings::set_theme(theme, cx)),
                    )
                })
            });
        Self::row(Item::Theme, "テーマ", control, cx)
    }

    fn render_keymap(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = Settings::keymap(cx);
        let control = Button::new("keymap")
            .outline()
            .small()
            .label(keymap_name(current))
            .accessibility_label(format!("キーの組: {}", keymap_name(current)))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                KeymapScheme::ALL.into_iter().fold(menu, |menu, scheme| {
                    menu.item(
                        PopupMenuItem::new(keymap_name(scheme))
                            .checked(scheme == current)
                            .on_click(move |_, _, cx| Settings::set_keymap(scheme, cx)),
                    )
                })
            });
        v_flex()
            .gap_3()
            .child(Self::row(Item::Keymap, "キーの組", control, cx))
            .children(
                keymap::problem(cx)
                    .map(|problem| message("keymap-problem", problem, cx.theme().warning)),
            )
            .child(self.keymap.clone())
    }

    fn render_font_family(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = Settings::font_family(cx);
        let label = current.clone().unwrap_or_else(default_font_label);
        let families = self.families.clone();
        let control = Button::new("font-family")
            .outline()
            .small()
            .label(label.clone())
            .accessibility_label(format!("フォント: {label}"))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                font_menu(menu, families.as_deref(), current.as_ref())
            });
        Self::row(Item::FontFamily, "フォント", control, cx)
    }

    fn render_font(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let unusable = Settings::font_family(cx).filter(|family| !fonts::is_usable(family, cx));
        let size = NumberInput::new(&self.font_size)
            .small()
            .w_32()
            .accessibility_label("フォントの大きさ");
        v_flex()
            .gap_3()
            .child(self.render_font_family(cx))
            .when_some(unusable, |this, family| {
                this.child(message(
                    "font-unusable",
                    format!(
                        "「{family}」は、入っていないか等幅でないため、既定のフォントで表示しています。"
                    )
                    .into(),
                    cx.theme().warning,
                ))
            })
            .child(Self::row(Item::FontSize, "大きさ", size, cx))
    }

    fn render_directory(&self, ix: usize, dir: PathBuf, cx: &mut Context<Self>) -> AnyElement {
        let path = SharedString::from(display_path(&dir, self.home.as_deref()));
        let remove = format!("{path} を探す場所から外す");
        h_flex()
            .id(("tool-directory", ix))
            .role(Role::ListItem)
            .test_support()
            .aria_label(path.clone())
            .gap_2()
            .justify_between()
            .px_3()
            .py_1()
            .when(ix > 0, |this| {
                this.border_t_1().border_color(cx.theme().border)
            })
            .child(div().min_w_0().text_sm().truncate().child(path))
            .child(
                Button::new(SharedString::from(format!("remove-tool-directory-{ix}")))
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .accessibility_label(remove.clone())
                    .tooltip(remove)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        Settings::remove_tool_directory(&dir, cx);
                        this.focus_handle.focus(window, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_tools(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let dirs = Settings::tool_directories(cx);
        let rows: Vec<_> = dirs
            .into_iter()
            .enumerate()
            .map(|(ix, dir)| self.render_directory(ix, dir, cx))
            .collect();
        let add = Button::new("add-tool-directory")
            .outline()
            .small()
            .label("追加…")
            .on_click(cx.listener(|_, _, window, cx| Self::add_directories(window, cx)));
        v_flex()
            .gap_3()
            .child(Self::row(
                Item::ToolDirectories,
                "探すディレクトリ",
                add,
                cx,
            ))
            .child(div().text_sm().text_color(muted).child(
                "PHP や Node.js などの、言語サーバーとフォーマッタが使うプログラムを、\
                 PATH より先に、上から順に探します。",
            ))
            .when(!rows.is_empty(), |this| {
                this.child(
                    v_flex()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border)
                        .children(rows),
                )
            })
            .child(
                h_flex()
                    .gap_4()
                    .justify_between()
                    .child(
                        div()
                            .min_w_0()
                            .text_sm()
                            .text_color(muted)
                            .child("動いている言語サーバーには、起動し直すと効きます。"),
                    )
                    .child(
                        Button::new("restart-language-servers")
                            .outline()
                            .small()
                            .label("言語サーバーを起動し直す")
                            .on_click(|_, window, cx| restart_language_servers(window, cx)),
                    ),
            )
    }
}

/// 開いているすべてのプロジェクトの言語サーバーを起動し直す。経過は、それぞれのウィンドウに出る。
fn restart_language_servers(window: &mut Window, cx: &mut App) {
    let servers = windows::language_servers(cx);
    let notice = if servers.is_empty() {
        Notice::info("言語サーバーを使うプロジェクトは開いていません。次に開いたときから効きます。")
    } else {
        Notice::info("開いているプロジェクトの言語サーバーを起動し直します。")
    };
    for servers in servers {
        servers.update(cx, LanguageServers::rebuild_indexes);
    }
    notice.show_toast(window, cx);
}

fn theme_name(theme: ThemeChoice) -> &'static str {
    match theme {
        ThemeChoice::System => "システムに合わせる",
        ThemeChoice::Light => "ライト",
        ThemeChoice::Dark => "ダーク",
    }
}

fn keymap_name(scheme: KeymapScheme) -> &'static str {
    match scheme {
        KeymapScheme::JetBrains => "JetBrains",
        KeymapScheme::VsCode => "VS Code",
    }
}

fn default_font_label() -> SharedString {
    format!("既定（{}）", default_font_family()).into()
}

/// フォントを選ぶメニュー。`families` は、調べ終わるまで `None`。
fn font_menu(
    menu: PopupMenu,
    families: Option<&[SharedString]>,
    current: Option<&SharedString>,
) -> PopupMenu {
    let menu = menu.scrollable(true).item(
        PopupMenuItem::new(default_font_label())
            .checked(current.is_none())
            .on_click(|_, _, cx| Settings::set_font_family(None, cx)),
    );
    let Some(families) = families else {
        return menu.item(PopupMenuItem::new("フォントを調べています…").disabled(true));
    };
    families.iter().fold(menu, |menu, family| {
        let chosen = family.clone();
        menu.item(
            PopupMenuItem::new(family.clone())
                .checked(current == Some(family))
                .on_click(move |_, _, cx| Settings::set_font_family(Some(chosen.clone()), cx)),
        )
    })
}

fn message(id: &'static str, text: SharedString, color: gpui_kit::Hsla) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Alert)
        .test_support()
        .aria_label(text.clone())
        .text_sm()
        .text_color(color)
        .child(text)
}

fn section(title: &'static str, content: impl IntoElement) -> AnyElement {
    v_flex()
        .gap_3()
        .child(div().font_semibold().child(title))
        .child(content)
        .into_any_element()
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problem = Settings::problem(cx);
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .id("settings")
                    .size_full()
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .p_6()
                            .gap_8()
                            .when_some(problem, |this, problem| {
                                this.child(message("settings-problem", problem, cx.theme().warning))
                            })
                            .child(section(
                                tr!("外観", "Appearance", "모양"),
                                v_flex()
                                    .gap_3()
                                    .child(Self::render_display_language(cx))
                                    .child(Self::render_theme(cx)),
                            ))
                            .child(section(
                                "エディタとターミナルのフォント",
                                self.render_font(cx),
                            ))
                            .child(section("ツールの場所", self.render_tools(cx)))
                            .child(section("コードの整形", self.render_formatting(cx)))
                            .child(section("キーマップ", self.render_keymap(cx))),
                    ),
            )
    }
}
