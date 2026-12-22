//! ファイルツリーで選んでいる行への操作（作成・名前の変更・コピーと貼り付け・削除など）。
//!
//! キーと右クリックメニューのどちらからも、同じアクションとして届く。

use std::path::{Path, PathBuf};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::notification::Notification;
use gpui_kit::{
    AppContext as _, ClipboardEntry, ClipboardItem, ClipboardString, Context, ExternalPaths,
    SharedString, Window, actions,
};

use super::rows::RowKind;
use super::{FileTree, FileTreeEvent};
use crate::file_ops::{self, FileOperation, display_name};
use crate::name_dialog::{self, NamePrompt};

actions!(
    file_tree,
    [
        NewFile,
        NewDirectory,
        Rename,
        Duplicate,
        Cut,
        Copy,
        Paste,
        MoveToTrash,
        CopyPath,
        CopyRelativePath,
        RevealInFileManager,
        OpenWithSystem,
        OpenInTerminal,
        Reload,
        CollapseAll
    ]
);

/// ツリーから書いたクリップボードの印。文字列としてはパスが入る。
const CLIPBOARD_KEY: &str = "kanata-ide-file";

/// 貼り付けるもの。
#[derive(Debug, PartialEq, Eq)]
struct Clipped {
    paths: Vec<PathBuf>,
    /// 切り取ったので、コピーではなく移動する。
    cut: bool,
}

fn clip(path: &Path, cut: bool) -> ClipboardItem {
    let text = path.to_string_lossy().into_owned();
    ClipboardItem::new_string_with_json_metadata(
        text,
        serde_json::json!({ CLIPBOARD_KEY: path.to_string_lossy(), "cut": cut }),
    )
}

/// クリップボードの中のファイル。ツリーで切り取り・コピーしたものか、ファイルマネージャーで
/// コピーしたもの。ただの文字列なら `None`。
fn clipped(item: &ClipboardItem) -> Option<Clipped> {
    item.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::ExternalPaths(ExternalPaths(paths)) => Some(Clipped {
            paths: paths.to_vec(),
            cut: false,
        }),
        ClipboardEntry::String(ClipboardString { metadata, .. }) => {
            let value: serde_json::Value = serde_json::from_str(metadata.as_ref()?).ok()?;
            Some(Clipped {
                paths: vec![value.get(CLIPBOARD_KEY)?.as_str()?.into()],
                cut: value.get("cut")?.as_bool()?,
            })
        }
        ClipboardEntry::Image(_) => None,
    })
}

pub(super) fn can_paste(cx: &gpui_kit::App) -> bool {
    cx.read_from_clipboard()
        .is_some_and(|item| clipped(&item).is_some())
}

// ダイアログは、開いたときにフォーカスのあった所へ、閉じるときに戻す。メニューから開くと、もう
// 閉じたメニューに戻ってしまうので、開く前にツリーへフォーカスを移しておく。
impl FileTree {
    /// 選んでいるファイルかディレクトリ。プロジェクトのルートは除く。
    fn selected_entry(&self) -> Option<PathBuf> {
        self.selected_path()
            .filter(|path| *path != self.root)
            .map(Path::to_path_buf)
    }

    /// 選んでいる行のパス。
    pub(super) fn selected_path(&self) -> Option<&Path> {
        self.rows.row(self.rows.selected()?)?.path()
    }

    /// 選んでいるディレクトリか、選んでいるファイルのあるディレクトリ。なければルート。
    fn selected_dir(&self) -> PathBuf {
        let kind = self
            .rows
            .selected()
            .and_then(|ix| self.rows.row(ix))
            .map(super::Row::kind);
        match kind {
            Some(RowKind::Directory { path, .. }) => path.clone(),
            Some(RowKind::File { path, .. }) => path
                .parent()
                .map_or_else(|| self.root.clone(), Path::to_path_buf),
            _ => self.root.clone(),
        }
    }

    /// 操作をバックグラウンドで行い、結果をツリーに反映する。失敗は通知に出す。
    pub(super) fn perform(operation: FileOperation, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn({
                    let operation = operation.clone();
                    async move { operation.run() }
                })
                .await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(created) => this.finish(&operation, created, cx),
                Err(error) => window.push_notification(
                    Notification::error(error.to_string()).title(operation.failure_title()),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
    }

    fn finish(
        &mut self,
        operation: &FileOperation,
        created: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        match operation {
            FileOperation::Rename { from, to } => {
                self.reload_around(from, cx);
                // 切り取ったものを移し終えたら、次の貼り付けは移した先からのコピーにする。
                let moved_cut = cx
                    .read_from_clipboard()
                    .and_then(|item| clipped(&item))
                    .is_some_and(|clipped| clipped.cut && clipped.paths == [from.clone()]);
                if moved_cut {
                    cx.write_to_clipboard(clip(to, false));
                }
                cx.emit(FileTreeEvent::Renamed {
                    from: from.clone(),
                    to: to.clone(),
                });
            }
            FileOperation::Trash(path) => {
                self.reload_around(path, cx);
                cx.emit(FileTreeEvent::Removed(path.clone()));
            }
            FileOperation::CreateFile(path) => cx.emit(FileTreeEvent::Open(path.clone())),
            FileOperation::CreateDirectory(_) | FileOperation::CopyInto { .. } => {}
        }
        if let Some(created) = created {
            self.reload_around(&created, cx);
            self.reveal(created, cx);
        }
    }

    pub(super) fn new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_new("新しいファイル", FileOperation::CreateFile, window, cx);
    }

    pub(super) fn new_directory(
        &mut self,
        _: &NewDirectory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prompt_new(
            "新しいディレクトリ",
            FileOperation::CreateDirectory,
            window,
            cx,
        );
    }

    fn prompt_new(
        &mut self,
        what: &str,
        operation: fn(PathBuf) -> FileOperation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dir = self.selected_dir();
        self.focus_handle.focus(window, cx);
        let this = cx.entity().downgrade();
        name_dialog::open(
            NamePrompt {
                title: format!("{} に{what}を作る", display_name(&dir)).into(),
                initial: String::new(),
                selected: None,
                ok_label: "作成",
                checkbox: None,
            },
            move |name, _, window, cx| {
                let operation = operation(file_ops::check_name(&dir, name, true, None)?);
                if name.ends_with('/') && matches!(operation, FileOperation::CreateFile(_)) {
                    return Err("ファイルの名前は「/」で終われません".into());
                }
                this.update(cx, |_, cx| Self::perform(operation, window, cx))
                    .ok();
                Ok(())
            },
            window,
            cx,
        );
    }

    pub(super) fn rename(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.selected_entry() else {
            return;
        };
        let Some(dir) = from.parent().map(Path::to_path_buf) else {
            return;
        };
        self.focus_handle.focus(window, cx);
        let name = display_name(&from);
        // 拡張子は残すことが多いので、その前までを選んでおく。
        let stem = if from.is_dir() {
            name.len()
        } else {
            from.file_stem()
                .map_or(name.len(), |stem| stem.to_string_lossy().len())
        };
        let this = cx.entity().downgrade();
        name_dialog::open(
            NamePrompt {
                title: format!("{name} の名前を変える").into(),
                initial: name,
                selected: Some(0..stem),
                ok_label: "名前を変更",
                checkbox: None,
            },
            move |name, _, window, cx| {
                let to = file_ops::check_name(&dir, name, false, Some(&from))?;
                if to != from {
                    let from = from.clone();
                    this.update(cx, |_, cx| {
                        Self::perform(FileOperation::Rename { from, to }, window, cx);
                    })
                    .ok();
                }
                Ok(())
            },
            window,
            cx,
        );
    }

    pub(super) fn duplicate(&mut self, _: &Duplicate, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(from) = self.selected_entry()
            && let Some(into) = from.parent().map(Path::to_path_buf)
        {
            Self::perform(FileOperation::CopyInto { from, into }, window, cx);
        }
    }

    pub(super) fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.selected_entry() {
            cx.write_to_clipboard(clip(&path, true));
        }
    }

    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.selected_entry() {
            cx.write_to_clipboard(clip(&path, false));
        }
    }

    pub(super) fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Clipped { paths, cut }) = cx.read_from_clipboard().and_then(|item| clipped(&item))
        else {
            return;
        };
        let target = self.selected_dir();
        for from in paths {
            // コピーしたディレクトリを選んだまま貼り付けたら、その隣に置く。
            let into = match from.parent() {
                Some(parent) if from == target => parent.to_path_buf(),
                _ => target.clone(),
            };
            if !cut {
                Self::perform(FileOperation::CopyInto { from, into }, window, cx);
            } else if let Some(to) = moved_path(&from, &into) {
                Self::perform(FileOperation::Rename { from, to }, window, cx);
            }
        }
    }

    pub(super) fn move_to_trash(
        &mut self,
        _: &MoveToTrash,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.selected_entry() else {
            return;
        };
        self.focus_handle.focus(window, cx);
        let description = if path.is_dir() {
            "中のファイルもすべて移します。ゴミ箱から元に戻せます。"
        } else {
            "ゴミ箱から元に戻せます。"
        };
        Self::confirm(
            format!("「{}」をゴミ箱に移しますか？", display_name(&path)),
            description,
            "ゴミ箱に移す",
            ButtonVariant::Danger,
            FileOperation::Trash(path),
            window,
            cx,
        );
    }

    /// ドラッグした `from` を `into` に移す。誤って動かしやすいので、確かめてから行う。
    pub(super) fn drop_entry(
        from: &Path,
        into: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(to) = moved_path(from, into) else {
            return;
        };
        Self::confirm(
            format!(
                "「{}」を「{}」に移しますか？",
                display_name(from),
                display_name(into)
            ),
            "ファイルの中の参照（import など）は書き換えません。",
            "移動",
            ButtonVariant::Primary,
            FileOperation::Rename {
                from: from.to_path_buf(),
                to,
            },
            window,
            cx,
        );
    }

    /// ほかのアプリからドラッグしたファイルを、`into` にコピーする。
    pub(super) fn drop_external(
        paths: &ExternalPaths,
        into: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for from in paths.paths() {
            let operation = FileOperation::CopyInto {
                from: from.clone(),
                into: into.to_path_buf(),
            };
            Self::perform(operation, window, cx);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn confirm(
        title: impl Into<SharedString>,
        description: &'static str,
        ok_label: &'static str,
        variant: ButtonVariant,
        operation: FileOperation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = title.into();
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            let operation = operation.clone();
            alert
                .title(title.clone())
                .description(description)
                .confirm()
                .ok_text(ok_label)
                .ok_variant(variant)
                .cancel_text("キャンセル")
                .on_ok(move |_, window, cx| {
                    let operation = operation.clone();
                    this.update(cx, |_, cx| Self::perform(operation, window, cx))
                        .ok();
                    true
                })
        });
    }

    pub(super) fn copy_path(&mut self, _: &CopyPath, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.selected_path() {
            let text = path.to_string_lossy().into_owned();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn copy_relative_path(
        &mut self,
        _: &CopyRelativePath,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(relative) = self
            .selected_entry()
            .and_then(|path| path.strip_prefix(&self.root).ok().map(Path::to_path_buf))
        {
            let text = relative.to_string_lossy().into_owned();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn reveal_in_file_manager(
        &mut self,
        _: &RevealInFileManager,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.selected_path() {
            cx.reveal_path(path);
        }
    }

    pub(super) fn open_with_system(
        &mut self,
        _: &OpenWithSystem,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.selected_path() {
            cx.open_with_system(path);
        }
    }

    pub(super) fn open_in_terminal(
        &mut self,
        _: &OpenInTerminal,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(FileTreeEvent::OpenTerminal(self.selected_dir()));
    }

    pub(super) fn reload_action(&mut self, _: &Reload, _: &mut Window, cx: &mut Context<Self>) {
        self.reload(cx);
        if let Some(git) = &self.git {
            git.state.update(cx, crate::git_state::GitState::refresh);
        }
    }

    pub(super) fn collapse_all_action(
        &mut self,
        _: &CollapseAll,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.collapse_all(cx);
    }
}

/// `from` を `into` の中に移した後のパス。すでにそこにあれば `None`。
fn moved_path(from: &Path, into: &Path) -> Option<PathBuf> {
    if from.parent() == Some(into) || from == into {
        return None;
    }
    Some(into.join(from.file_name()?))
}
