//! 見つからない言語サーバーを、ダウンロードしてよいかを尋ねるダイアログ。
//!
//! 独自の規約があるサーバー（Intelephense）は、規約を読めるようにし、同意することを
//! ボタンの文にも書く。規約に同意しない利用者が、ほかのサーバーだけを選べるようにもする。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::link::Link;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, IntoElement, ParentElement as _, SharedString, Styled as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::lsp::{DownloadItem, DownloadOffer, LanguageServers, Package};
use crate::notifications::Notice;

/// ダイアログに出す内容。
#[derive(Clone)]
struct Content {
    title: SharedString,
    items: Vec<DownloadItem>,
    /// 保存先・合計など。
    notes: Vec<SharedString>,
    accept: &'static str,
    /// 規約のないものだけを選ぶボタンの文。分けて選べなければ `None`。
    accept_without_terms: Option<SharedString>,
}

fn names(items: &[DownloadItem]) -> String {
    let names: Vec<_> = items.iter().map(|item| item.name).collect();
    names.join(" と ")
}

/// 名前は本文にも並ぶので、複数のときは題に入れない（長くなり、閉じるボタンに重なる）。
fn title(items: &[DownloadItem]) -> String {
    match items {
        [item] => format!("{} をダウンロードしますか？", item.name),
        _ => "言語サーバーをダウンロードしますか？".to_owned(),
    }
}

fn without_terms(items: &[DownloadItem]) -> Vec<DownloadItem> {
    items
        .iter()
        .filter(|item| item.terms.is_none())
        .cloned()
        .collect()
}

impl Content {
    fn new(offer: &DownloadOffer) -> Self {
        let items = offer.items.clone();
        let free = without_terms(&items);
        let has_terms = free.len() < items.len();
        let mut notes: Vec<SharedString> = Vec::new();
        if has_terms && offer.phpactor_ready {
            notes.push("使わない場合は、これまでどおり Phpactor で動きます。".into());
        }
        if items.len() > 1 {
            let total: u32 = items.iter().map(|item| item.megabytes).sum();
            notes.push(format!("合計: 約 {total} MB").into());
        }
        notes.push(format!("保存先: {}", offer.destination.display()).into());
        notes.push(
            "ダウンロードしたファイルは、アプリに組み込んだハッシュと一致するときだけ使います。"
                .into(),
        );
        Self {
            title: title(&items).into(),
            notes,
            accept: if has_terms {
                "同意してダウンロード"
            } else {
                "ダウンロード"
            },
            accept_without_terms: (has_terms && !free.is_empty())
                .then(|| format!("{} だけ", names(&free)).into()),
            items,
        }
    }
}

/// `offer` のサーバーをダウンロードしてよいかを尋ね、選ばれたものを `servers` に取らせる。
pub fn open(
    servers: WeakEntity<LanguageServers>,
    offer: &DownloadOffer,
    window: &mut Window,
    cx: &mut App,
) {
    let content = Content::new(offer);
    window.open_dialog(cx, move |dialog, _, cx| {
        let all = content.items.clone();
        let free = without_terms(&content.items);
        let accept = servers.clone();
        let accept_free = servers.clone();
        dialog
            .title(content.title.clone())
            .w(px(520.))
            .child(render_content(&content, cx))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().child(Button::new("cancel").label("使わない")))
                    .when_some(content.accept_without_terms.clone(), |footer, label| {
                        footer.child(Button::new("without-terms").label(label).on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                download(&accept_free, &free, cx);
                            },
                        ))
                    })
                    .child(
                        DialogAction::new()
                            .child(Button::new("download").primary().label(content.accept)),
                    ),
            )
            .on_ok(move |_, _, cx| {
                download(&accept, &all, cx);
                true
            })
    });
}

fn download(servers: &WeakEntity<LanguageServers>, items: &[DownloadItem], cx: &mut App) {
    let packages: Vec<Package> = items.iter().map(|item| item.package).collect();
    let names = names(items);
    servers
        .update(cx, |servers, cx| {
            cx.emit(Notice::info(format!("{names} をダウンロードしています…")));
            for package in packages {
                servers.download(package, cx);
            }
        })
        .ok();
}

fn render_content(content: &Content, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .gap_3()
        .text_sm()
        .children(content.items.iter().map(|item| {
            v_flex()
                .child(
                    h_flex()
                        .justify_between()
                        .gap_2()
                        .child(div().font_semibold().child(item.name))
                        .child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(format!("{}、約 {} MB", item.version, item.megabytes)),
                        ),
                )
                .child(item.purpose)
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("取得元: {}", item.source)),
                )
        }))
        .children(content.items.iter().filter_map(|item| {
            let terms = item.terms?;
            Some(
                v_flex()
                    .gap_1()
                    .p_3()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .child(terms.summary)
                    .child(format!(
                        "ダウンロードすると、{} の利用規約に同意したことになります。",
                        item.name
                    ))
                    .child(
                        h_flex().child(
                            Link::new(item.name)
                                .href(terms.url)
                                .child("利用規約を読む（英語）"),
                        ),
                    ),
            )
        }))
        .child(
            v_flex()
                .text_xs()
                .text_color(theme.muted_foreground)
                .children(content.notes.iter().cloned().map(|note| div().child(note))),
        )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::Content;
    use crate::lsp::{DownloadItem, DownloadOffer, Package, Terms};

    fn item(name: &'static str, megabytes: u32) -> DownloadItem {
        DownloadItem {
            package: Package::Phpactor,
            name,
            source: "取得元",
            version: "1.0",
            megabytes,
            purpose: "用途",
            terms: None,
        }
    }

    fn with_terms(name: &'static str, megabytes: u32) -> DownloadItem {
        DownloadItem {
            package: Package::Intelephense,
            terms: Some(Terms {
                url: "https://example.com/terms",
                summary: "規約",
            }),
            ..item(name, megabytes)
        }
    }

    fn content(items: Vec<DownloadItem>, phpactor_ready: bool) -> Content {
        Content::new(&DownloadOffer {
            items,
            phpactor_ready,
            destination: PathBuf::from("/data/servers"),
        })
    }

    fn notes(content: &Content) -> String {
        content
            .notes
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn an_offer_of_one_server_has_no_total_and_no_partial_choice() {
        let content = content(vec![item("Phpactor", 5)], false);
        assert_eq!(content.title, "Phpactor をダウンロードしますか？");
        assert_eq!(content.items.len(), 1);
        assert_eq!(content.accept, "ダウンロード");
        assert_eq!(content.accept_without_terms, None);
        let notes = notes(&content);
        assert!(notes.contains("保存先: /data/servers"), "{notes}");
        assert!(notes.contains("ハッシュ"), "{notes}");
        assert!(!notes.contains("合計"), "{notes}");
    }

    #[test]
    fn an_offer_of_two_servers_lists_both_and_their_total_size() {
        let content = content(vec![item("Phpactor", 5), item("Laravel LSP", 56)], false);
        // 名前は本文に並ぶ。
        assert_eq!(content.title, "言語サーバーをダウンロードしますか？");
        assert_eq!(content.items.len(), 2);
        assert!(notes(&content).contains("合計: 約 61 MB"));
        assert_eq!(content.accept, "ダウンロード");
        assert_eq!(content.accept_without_terms, None);
    }

    #[test]
    fn terms_are_agreed_by_the_button_and_the_others_can_be_taken_alone() {
        let content = content(
            vec![
                with_terms("Intelephense", 26),
                item("Phpactor", 5),
                item("Laravel LSP", 56),
            ],
            false,
        );
        assert_eq!(content.accept, "同意してダウンロード");
        assert_eq!(
            content.accept_without_terms.as_deref(),
            Some("Phpactor と Laravel LSP だけ")
        );
        assert!(notes(&content).contains("合計: 約 87 MB"));
    }

    #[test]
    fn intelephense_alone_has_no_partial_choice() {
        let content = content(vec![with_terms("Intelephense", 26)], false);
        assert_eq!(content.accept, "同意してダウンロード");
        assert_eq!(content.accept_without_terms, None);
    }

    #[test]
    fn an_installed_phpactor_is_mentioned_only_when_intelephense_is_offered() {
        let says = |items, ready| notes(&content(items, ready)).contains("Phpactor で動きます");
        assert!(says(vec![with_terms("Intelephense", 26)], true));
        assert!(!says(vec![with_terms("Intelephense", 26)], false));
        assert!(!says(vec![item("Laravel LSP", 56)], true));
    }
}
