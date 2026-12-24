//! コードの整形の設定。言語を選んで、使う手段と順番を直す。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, IntoElement, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _,
};

use super::SettingsView;
use crate::formatter::Tool;
use crate::lsp::ServerKind;
use crate::settings::Settings;
use crate::settings::formatting::{LANGUAGES, Method};

const ALL_LANGUAGES: &str = "すべての言語";
const AUTOMATIC: &str = "自動（プロジェクトの設定から選ぶ）";

impl SettingsView {
    pub(super) fn render_formatting(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.formatting_language;
        let order = Settings::formatting_order(language, cx);
        let methods: Vec<_> = with_unused(&order)
            .into_iter()
            .enumerate()
            .map(|(ix, method)| Self::render_method(ix, method, language, &order, cx))
            .collect();
        let muted = cx.theme().muted_foreground;
        v_flex()
            .gap_3()
            .child(Self::render_language(language, cx))
            .child(
                v_flex()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .children(methods),
            )
            .children(language.and_then(|language| Self::render_formatter(language, cx)))
            .child(div().text_sm().text_color(muted).child(
                "上から順に試し、使えなければ次に移ります。整形に失敗したときは、\
                 次に移らずに知らせます。",
            ))
            .child(div().text_sm().text_color(muted).child(
                "言語サーバーと空白の整形は、字下げを .editorconfig に合わせます\
                 （なければ、言語ごとの標準の幅）。フォーマッタは、フォーマッタ自身の設定に従います。",
            ))
    }

    /// 直す言語を選ぶ行。
    fn render_language(
        language: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let name = language_name(language);
        let view = cx.entity();
        let menu = Button::new("formatting-language")
            .outline()
            .small()
            .label(name)
            .accessibility_label(format!("整形を設定する言語: {name}"))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, cx| {
                let choices = std::iter::once(None).chain(LANGUAGES.map(|(key, _)| Some(key)));
                choices.fold(menu.scrollable(true), |menu, choice| {
                    let view = view.clone();
                    let mut label = language_name(choice).to_owned();
                    if Settings::is_formatting_changed(choice, cx) {
                        label.push_str("（変更あり）");
                    }
                    menu.item(
                        PopupMenuItem::new(label)
                            .checked(choice == language)
                            .on_click(move |_, _, cx| {
                                view.update(cx, |this, cx| {
                                    this.formatting_language = choice;
                                    cx.notify();
                                });
                            }),
                    )
                })
            });
        let reset = Settings::is_formatting_changed(language, cx).then(|| {
            let label = format!("{name}の整形を既定に戻す");
            Button::new("reset-formatting")
                .ghost()
                .small()
                .icon(IconName::Undo2)
                .accessibility_label(label.clone())
                .tooltip(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    Settings::reset_formatting(language, cx);
                    // 押したボタンは消えるので、フォーカスを画面に戻す。
                    this.focus_handle.focus(window, cx);
                }))
        });
        h_flex()
            .gap_4()
            .justify_between()
            .child(div().flex_none().text_sm().child("言語"))
            .child(h_flex().min_w_0().gap_1().children(reset).child(menu))
    }

    fn render_method(
        ix: usize,
        method: Method,
        language: Option<&'static str>,
        order: &[Method],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = method_name(method);
        let toggled = toggled(order, method);
        let raise = raised(order, method).map(|raised| {
            let label = format!("「{name}」を先に試す");
            Button::new(SharedString::from(format!(
                "raise-formatting-{}",
                method.key()
            )))
            .ghost()
            .small()
            .icon(IconName::ArrowUp)
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                Settings::set_formatting_order(language, &raised, cx);
                this.focus_handle.focus(window, cx);
            }))
        });
        h_flex()
            .gap_2()
            .justify_between()
            .px_3()
            .py_2()
            .when(ix > 0, |this| {
                this.border_t_1().border_color(cx.theme().border)
            })
            .child(
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .child(
                        Checkbox::new(SharedString::from(format!("formatting-{}", method.key())))
                            .label(name)
                            .checked(order.contains(&method))
                            .on_click(move |_, _, cx| {
                                Settings::set_formatting_order(language, &toggled, cx);
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(description(method, language)),
                    ),
            )
            .children(raise)
            .into_any_element()
    }

    /// 使うフォーマッタを選ぶ行。選ぶものがなければ `None`。
    fn render_formatter(language: &'static str, cx: &App) -> Option<impl IntoElement + use<>> {
        let tools = Tool::for_language(language);
        if tools.len() < 2 {
            return None;
        }
        let current = Settings::chosen_formatter(language, cx);
        let name = current.map_or(AUTOMATIC, Tool::name);
        let menu = Button::new("formatting-tool")
            .outline()
            .small()
            .label(name)
            .accessibility_label(format!("使うフォーマッタ: {name}"))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let choices = std::iter::once(None).chain(tools.iter().copied().map(Some));
                choices.fold(menu, |menu, choice| {
                    menu.item(
                        PopupMenuItem::new(choice.map_or(AUTOMATIC, Tool::name))
                            .checked(choice == current)
                            .on_click(move |_, _, cx| {
                                Settings::set_chosen_formatter(language, choice, cx);
                            }),
                    )
                })
            });
        Some(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .gap_4()
                        .justify_between()
                        .child(div().flex_none().text_sm().child("使うフォーマッタ"))
                        .child(menu),
                )
                .when(current.is_some(), |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(
                                "フォーマッタの設定ファイルがないプロジェクトでも使います。\
                                 見つからなければ、ほかのフォーマッタは使わず、次の手段に移ります。",
                            ),
                    )
                }),
        )
    }
}

fn language_name(language: Option<&str>) -> &'static str {
    LANGUAGES
        .iter()
        .find(|(key, _)| Some(*key) == language)
        .map_or(ALL_LANGUAGES, |(_, name)| name)
}

fn method_name(method: Method) -> &'static str {
    match method {
        Method::Formatter => "プロジェクトのフォーマッタ",
        Method::LanguageServer => "言語サーバー",
        Method::Whitespace => "空白だけを整える",
    }
}

fn description(method: Method, language: Option<&str>) -> SharedString {
    match (method, language) {
        (Method::Formatter, None) => {
            "Prettier・rustfmt・Pint など。制限モードでは使いません。".into()
        }
        (Method::Formatter, Some(language)) => {
            let names: Vec<_> = Tool::for_language(language)
                .into_iter()
                .map(Tool::name)
                .collect();
            if names.is_empty() {
                "この言語で使えるフォーマッタはありません。".into()
            } else {
                format!("{}。制限モードでは使いません。", names.join("・")).into()
            }
        }
        (Method::LanguageServer, None) => {
            "診断や補完に使っている言語サーバーに整形させます。制限モードでは使いません。".into()
        }
        (Method::LanguageServer, Some(language)) => match ServerKind::for_language(language) {
            Some(server) => format!("{}。制限モードでは使いません。", server.name()).into(),
            None => "この言語で使える言語サーバーはありません。".into(),
        },
        (Method::Whitespace, _) => {
            "字下げの文字・行末の空白・最後の改行だけを揃えます。いつでも使えるので、最後に試します。"
                .into()
        }
    }
}

/// `order` に、使わない手段を既定の位置で足したもの。画面に並べる順になる。
fn with_unused(order: &[Method]) -> Vec<Method> {
    let mut all = order.to_vec();
    for (ix, method) in Method::ALL.into_iter().enumerate() {
        if !all.contains(&method) {
            all.insert(ix, method);
        }
    }
    all
}

/// `method` を使うかどうかを切り替えた順番。
fn toggled(order: &[Method], method: Method) -> Vec<Method> {
    let used = |other: &Method| order.contains(other) != (*other == method);
    with_unused(order).into_iter().filter(used).collect()
}

/// `method` を 1 つ前に試すようにした順番。前に試すものがなければ `None`。空白を整える手段は
/// いつでも使えるので、最後から動かさない。
fn raised(order: &[Method], method: Method) -> Option<Vec<Method>> {
    let ix = order.iter().position(|other| *other == method)?;
    if ix == 0 || method == Method::Whitespace {
        return None;
    }
    let mut order = order.to_vec();
    order.swap(ix - 1, ix);
    Some(order)
}

#[cfg(test)]
mod tests {
    use super::Method::{self, Formatter, LanguageServer, Whitespace};
    use super::{raised, toggled, with_unused};

    /// 整える手段は最後に置く、ありうる順番のすべて。
    const ORDERS: [&[Method]; 10] = [
        &[],
        &[Formatter],
        &[LanguageServer],
        &[Whitespace],
        &[Formatter, LanguageServer],
        &[LanguageServer, Formatter],
        &[Formatter, Whitespace],
        &[LanguageServer, Whitespace],
        &[Formatter, LanguageServer, Whitespace],
        &[LanguageServer, Formatter, Whitespace],
    ];

    #[test]
    fn every_method_is_shown_once_with_whitespace_last() {
        for order in ORDERS {
            let shown = with_unused(order);
            assert_eq!(shown.len(), 3, "{order:?}");
            assert_eq!(shown[2], Whitespace, "{order:?}");
            let used: Vec<_> = shown.into_iter().filter(|m| order.contains(m)).collect();
            assert_eq!(used, order);
        }
    }

    #[test]
    fn turning_a_method_off_and_on_changes_only_that_method() {
        assert_eq!(
            toggled(&Method::ALL, Formatter),
            [LanguageServer, Whitespace]
        );
        assert_eq!(
            toggled(&[LanguageServer, Whitespace], Formatter),
            Method::ALL
        );
        assert_eq!(toggled(&[Formatter], Formatter), []);
        for order in ORDERS {
            for method in Method::ALL {
                let changed = toggled(order, method);
                assert_ne!(changed.contains(&method), order.contains(&method));
                let others = |order: &[Method]| {
                    let others = order.iter().copied().filter(|m| *m != method);
                    others.collect::<Vec<_>>()
                };
                assert_eq!(others(&changed), others(order), "{order:?} {method:?}");
            }
        }
    }

    #[test]
    fn only_a_method_tried_after_another_can_be_raised() {
        assert_eq!(
            raised(&Method::ALL, LanguageServer).unwrap(),
            [LanguageServer, Formatter, Whitespace]
        );
        assert_eq!(raised(&Method::ALL, Formatter), None);
        assert_eq!(raised(&Method::ALL, Whitespace), None);
        assert_eq!(raised(&[Formatter, Whitespace], LanguageServer), None);
    }
}
