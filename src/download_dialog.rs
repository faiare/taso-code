//! 見つからない言語サーバーを、ダウンロードしてよいかを尋ねるダイアログ。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, IntoElement, ParentElement as _, SharedString, Styled as _, WeakEntity, Window, div, px,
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

impl Content {
    fn new(offer: &DownloadOffer) -> Self {
        let items = offer.items.clone();
        let mut notes: Vec<SharedString> = Vec::new();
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
        let accept = servers.clone();
        dialog
            .title(content.title.clone())
            .w(px(520.))
            .child(render_content(&content, cx))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().child(Button::new("cancel").label("使わない")))
                    .child(
                        DialogAction::new()
                            .child(Button::new("download").primary().label("ダウンロード")),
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
    use crate::lsp::{DownloadItem, DownloadOffer, Package};

    fn item(name: &'static str, megabytes: u32) -> DownloadItem {
        DownloadItem {
            package: Package::PhpTasoLsp,
            name,
            source: "取得元",
            version: "1.0",
            megabytes,
            purpose: "用途",
        }
    }

    fn content(items: Vec<DownloadItem>) -> Content {
        Content::new(&DownloadOffer {
            items,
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
    fn an_offer_of_one_server_is_named_in_the_title_and_has_no_total() {
        let content = content(vec![item("php-taso-lsp", 6)]);
        assert_eq!(content.title, "php-taso-lsp をダウンロードしますか？");
        assert_eq!(content.items.len(), 1);
        let notes = notes(&content);
        assert!(notes.contains("保存先: /data/servers"), "{notes}");
        assert!(notes.contains("ハッシュ"), "{notes}");
        assert!(!notes.contains("合計"), "{notes}");
    }

    #[test]
    fn an_offer_of_two_servers_lists_both_and_their_total_size() {
        let content = content(vec![item("php-taso-lsp", 6), item("Laravel LSP", 56)]);
        // 名前は本文に並ぶ。
        assert_eq!(content.title, "言語サーバーをダウンロードしますか？");
        assert_eq!(content.items.len(), 2);
        assert!(notes(&content).contains("合計: 約 62 MB"));
    }
}
