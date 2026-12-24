//! 言語サーバーの索引を消して作り直す操作。

use std::path::PathBuf;

use futures::future::join_all;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, WeakEntity,
    Window, div, px,
};

use super::Workbench;
use crate::app_data;
use crate::image_view::file_size;
use crate::lsp::{self, IndexDir, LanguageServers, Unremoved};
use crate::notifications::Notice;
use crate::windows::{self, ClearAllIndexes, ClearProjectIndexes};

impl Workbench {
    pub(super) fn clear_project_indexes(
        &mut self,
        _: &ClearProjectIndexes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(language) = &self.language_servers {
            language
                .servers
                .update(cx, LanguageServers::rebuild_indexes);
            return;
        }
        self.show_notice(
            Notice::info("制限モードでは言語サーバーが動かないので、作り直す索引がありません。"),
            window,
            cx,
        );
    }

    /// 残っている索引を調べてから、消してよいかを確かめる。
    pub(super) fn clear_all_indexes(
        &mut self,
        _: &ClearAllIndexes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let servers_dir = app_data::file("servers", cx);
        // 続けて選ばれたら前のものは捨て、ダイアログを重ねない。
        self.index_search = Some(cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_spawn({
                    let servers_dir = servers_dir.clone();
                    async move {
                        servers_dir
                            .map_or_else(Vec::new, |servers_dir| lsp::find_indexes(&servers_dir))
                    }
                })
                .await;
            this.update_in(cx, |_, window, cx| {
                confirm(servers_dir, found, cx.weak_entity(), window, cx);
            })
            .ok();
        }));
    }
}

/// `found` を消してよいかを確かめ、よければ消して、開いているプロジェクトのサーバーを起動し直す。
fn confirm(
    servers_dir: Option<PathBuf>,
    found: Vec<IndexDir>,
    workbench: WeakEntity<Workbench>,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_dialog(cx, move |dialog, _, cx| {
        let (title, accept) = if found.is_empty() {
            ("すべての索引を作り直しますか？", "作り直す")
        } else {
            ("すべての索引を消しますか？", "消して作り直す")
        };
        let servers_dir = servers_dir.clone();
        let to_remove = found.clone();
        let workbench = workbench.clone();
        dialog
            .title(title)
            .w(px(520.))
            .child(render_found(&found, cx))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().child(Button::new("cancel").label("キャンセル")))
                    .child(
                        DialogAction::new()
                            .child(Button::new("clear-indexes").primary().label(accept)),
                    ),
            )
            .on_ok(move |_, window, cx| {
                clear(
                    servers_dir.clone(),
                    to_remove.clone(),
                    workbench.clone(),
                    window,
                    cx,
                );
                true
            })
    });
}

fn total(dirs: &[IndexDir]) -> u64 {
    dirs.iter().map(|dir| dir.bytes).sum()
}

fn render_found(found: &[IndexDir], cx: &App) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let summary = if found.is_empty() {
        "ディスクに残っている索引はありません。".to_owned()
    } else {
        format!(
            "前に使っていた言語サーバーの索引を消します（合計 {}）。",
            file_size(total(found))
        )
    };
    v_flex()
        .gap_3()
        .text_sm()
        .child(summary)
        .children(found.iter().enumerate().map(|(ix, dir)| {
            let size = file_size(dir.bytes);
            v_flex()
                .id(("index-dir", ix))
                .role(Role::ListItem)
                .test_support()
                .aria_label(SharedString::from(format!("{}、{size}", dir.label)))
                .child(
                    h_flex()
                        .justify_between()
                        .gap_2()
                        .child(div().font_semibold().child(dir.label))
                        .child(div().text_color(muted).child(size)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(dir.path.display().to_string()),
                )
        }))
        .child(div().text_xs().text_color(muted).child(
            "開いているすべてのプロジェクトの言語サーバーを起動し直して、索引を作り直します。\
             ダウンロードしたサーバーと設定は消しません。",
        ))
}

/// 開いているすべてのプロジェクトのサーバーが止まってから `found` を消し、起動し直す。
/// 途中で `workbench` のウィンドウが閉じても、ほかのプロジェクトのために終わりまで行う。
fn clear(
    servers_dir: Option<PathBuf>,
    found: Vec<IndexDir>,
    workbench: WeakEntity<Workbench>,
    window: &mut Window,
    cx: &mut App,
) {
    let waiting = workbench
        .update(cx, |_, cx| {
            Workbench::tell_when_slow("索引を消しています…", window, cx)
        })
        .ok();
    let window = window.window_handle();
    let (servers, stopped): (Vec<_>, Vec<_>) = windows::language_servers(cx)
        .into_iter()
        .map(|servers| {
            let stopped = servers.update(cx, LanguageServers::pause);
            (servers.downgrade(), stopped)
        })
        .unzip();
    cx.spawn(async move |cx| {
        join_all(stopped).await;
        let before = found.clone();
        let unremoved = cx
            .background_spawn(async move {
                servers_dir.map_or_else(Vec::new, |servers_dir| {
                    lsp::remove_indexes(&servers_dir, found)
                })
            })
            .await;
        drop(waiting);
        cx.update(|cx| {
            for servers in servers {
                servers.update(cx, LanguageServers::resume).ok();
            }
            window
                .update(cx, |_, window, cx| {
                    workbench
                        .update(cx, |workbench, cx| {
                            workbench.show_notice(outcome(&before, &unremoved), window, cx);
                        })
                        .ok();
                })
                .ok();
        });
    })
    .detach();
}

/// 消し終えた知らせ。消せなかったものがあれば、残りと理由を並べる。
fn outcome(before: &[IndexDir], unremoved: &[Unremoved]) -> Notice {
    let left: u64 = unremoved.iter().map(|unremoved| unremoved.left).sum();
    let removed = file_size(total(before).saturating_sub(left));
    if !unremoved.is_empty() {
        let list: Vec<_> = unremoved
            .iter()
            .map(|Unremoved { dir, left, error }| {
                format!(
                    "{}（{}、残り {}）: {error}",
                    dir.label,
                    dir.path.display(),
                    file_size(*left)
                )
            })
            .collect();
        return Notice::warning(format!("{removed} を消しました。残り: {}", list.join("、")))
            .title("消せなかった索引があります");
    }
    if before.is_empty() {
        return Notice::success("開いているプロジェクトの言語サーバーを起動し直しました。");
    }
    Notice::success(format!(
        "{removed} を消し、開いているプロジェクトの言語サーバーを起動し直しました。"
    ))
    .title("すべての索引を消しました")
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::PathBuf;

    use super::{IndexDir, Unremoved, outcome};

    fn dir(label: &'static str, bytes: u64) -> IndexDir {
        IndexDir {
            label,
            path: PathBuf::from("/data/servers").join(label),
            bytes,
        }
    }

    #[test]
    fn the_outcome_tells_the_size_removed() {
        let text = outcome(&[dir("a", 1024), dir("b", 1024)], &[]).text();
        assert!(text.contains("2.0 KB を消し"), "{text}");
    }

    #[test]
    fn the_outcome_lists_what_is_left_and_why() {
        let before = [dir("a", 1024), dir("b", 2048)];
        let unremoved = [Unremoved {
            dir: dir("b", 2048),
            left: 1024,
            error: io::Error::other("理由"),
        }];
        assert_eq!(
            outcome(&before, &unremoved).text(),
            "消せなかった索引があります: 2.0 KB を消しました。\
             残り: b（/data/servers/b、残り 1.0 KB）: 理由"
        );
    }
}
