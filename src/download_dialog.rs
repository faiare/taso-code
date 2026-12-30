//! 見つからない言語サーバーを、ダウンロードしてよいかを尋ねるダイアログ。

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, IntoElement, ParentElement as _, SharedString, Styled as _, WeakEntity, Window, div, px,
};

use crate::localization::{tr, tr_format};
use crate::lsp::download::Artifact;
use crate::lsp::{DownloadItem, DownloadOffer, DownloadSource, LanguageServers, Package, Text};
use crate::notifications::Notice;

/// ダウンロードするものの説明。
#[derive(Clone)]
struct Item {
    name: Text,
    source: DownloadSource,
    version: &'static str,
    megabytes: u32,
    purpose: Text,
}

impl From<&DownloadItem> for Item {
    fn from(item: &DownloadItem) -> Self {
        Self {
            name: item.name,
            source: item.source,
            version: item.version,
            megabytes: item.megabytes,
            purpose: item.purpose,
        }
    }
}

impl From<&Artifact> for Item {
    fn from(artifact: &Artifact) -> Self {
        Self {
            name: artifact.name,
            source: artifact.source,
            version: artifact.version,
            megabytes: artifact.megabytes,
            purpose: artifact.purpose,
        }
    }
}

/// ダイアログに出す内容。
struct Content {
    title: SharedString,
    items: Vec<Item>,
    /// 保存先・合計など。
    notes: Vec<SharedString>,
}

fn names(items: &[DownloadItem]) -> String {
    let names: Vec<_> = items.iter().map(|item| (item.name)()).collect();
    names.join(tr!(" と ", " and ", ", "))
}

/// 名前は本文にも並ぶので、複数のときは題に入れない（長くなり、閉じるボタンに重なる）。
fn title(items: &[Item]) -> String {
    match items {
        [item] => {
            let name = (item.name)();
            tr_format!(
                "{name} をダウンロードしますか？",
                "Download {name}?",
                "{name}을(를) 다운로드하시겠습니까?"
            )
        }
        _ => tr!(
            "言語サーバーをダウンロードしますか？",
            "Download language servers?",
            "언어 서버를 다운로드하시겠습니까?"
        )
        .to_owned(),
    }
}

impl Content {
    fn new(items: Vec<Item>, destination: &Path) -> Self {
        let mut notes: Vec<SharedString> = Vec::new();
        if items.len() > 1 {
            let total: u32 = items.iter().map(|item| item.megabytes).sum();
            notes.push(
                tr_format!(
                    "合計: 約 {total} MB",
                    "Total: about {total} MB",
                    "합계: 약 {total} MB"
                )
                .into(),
            );
        }
        let destination = destination.display();
        notes.push(
            tr_format!(
                "保存先: {destination}",
                "Location: {destination}",
                "저장 위치: {destination}"
            )
            .into(),
        );
        notes.push(
            tr!(
                "ダウンロードしたファイルは、\
                 アプリに組み込んだハッシュと一致するときだけ使います。",
                "Downloaded files are used only if they match the hashes built into the app.",
                "다운로드한 파일은 앱에 내장된 해시와 일치할 때만 사용합니다."
            )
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
    let items = offer.items.iter().map(Item::from).collect();
    let all = offer.items.clone();
    let accept = move |cx: &mut App| download(&servers, &all, cx);
    ask(items, offer.destination.clone(), accept, window, cx);
}

/// デバッグアダプタ `artifact` を `destination` にダウンロードしてよいかを尋ね、選ばれたら
/// `accept` を呼ぶ。
pub fn open_for_adapter(
    artifact: &Artifact,
    destination: PathBuf,
    accept: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    ask(vec![Item::from(artifact)], destination, accept, window, cx);
}

fn ask(
    items: Vec<Item>,
    destination: PathBuf,
    accept: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let accept = Rc::new(accept);
    window.open_dialog(cx, move |dialog, _, cx| {
        let content = Content::new(items.clone(), &destination);
        let accept = accept.clone();
        dialog
            .title(content.title.clone())
            .w(px(520.))
            .child(render_content(&content, cx))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().child(Button::new("cancel").label(tr!(
                        "使わない",
                        "Not now",
                        "사용 안 함"
                    ))))
                    .child(DialogAction::new().child(
                        Button::new("download").primary().label(tr!(
                            "ダウンロード",
                            "Download",
                            "다운로드"
                        )),
                    )),
            )
            .on_ok(move |_, _, cx| {
                accept(cx);
                true
            })
    });
}

fn download(servers: &WeakEntity<LanguageServers>, items: &[DownloadItem], cx: &mut App) {
    let packages: Vec<Package> = items.iter().map(|item| item.package).collect();
    let names = names(items);
    servers
        .update(cx, |servers, cx| {
            cx.emit(Notice::info(tr_format!(
                "{names} をダウンロードしています…",
                "Downloading {names}…",
                "{names} 다운로드 중…"
            )));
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
            let (version, megabytes) = (item.version, item.megabytes);
            let source = item.source.label();
            v_flex()
                .child(
                    h_flex()
                        .justify_between()
                        .gap_2()
                        .child(div().font_semibold().child((item.name)()))
                        .child(div().text_color(theme.muted_foreground).child(tr_format!(
                            "{version}、約 {megabytes} MB",
                            "{version}, about {megabytes} MB",
                            "{version}, 약 {megabytes} MB"
                        ))),
                )
                .child((item.purpose)())
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(tr_format!(
                            "取得元: {source}",
                            "Source: {source}",
                            "출처: {source}"
                        )),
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
    use std::path::Path;

    use super::{Content, Item};
    use crate::lsp::{DownloadItem, DownloadSource, Package, Text};

    fn item(name: Text, megabytes: u32) -> DownloadItem {
        DownloadItem {
            package: Package::PhpTasoLsp,
            name,
            source: DownloadSource::GitHub {
                repository: "owner/server",
                file: "server.gz",
            },
            version: "1.0",
            megabytes,
            purpose: || "用途",
        }
    }

    fn content(items: &[DownloadItem]) -> Content {
        let items = items.iter().map(Item::from).collect();
        Content::new(items, Path::new("/data/servers"))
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
        let content = content(&[item(|| "php-taso-lsp", 6)]);
        assert_eq!(content.title, "php-taso-lsp をダウンロードしますか？");
        assert_eq!(content.items.len(), 1);
        let notes = notes(&content);
        assert!(notes.contains("保存先: /data/servers"), "{notes}");
        assert!(notes.contains("ハッシュ"), "{notes}");
        assert!(!notes.contains("合計"), "{notes}");
    }

    #[test]
    fn an_offer_of_two_servers_lists_both_and_their_total_size() {
        let content = content(&[item(|| "php-taso-lsp", 6), item(|| "Laravel LSP", 56)]);
        // 名前は本文に並ぶ。
        assert_eq!(content.title, "言語サーバーをダウンロードしますか？");
        assert_eq!(content.items.len(), 2);
        assert!(notes(&content).contains("合計: 約 62 MB"));
    }
}
