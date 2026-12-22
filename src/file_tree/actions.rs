//! ファイルツリーで選んでいる行への操作（作成・名前の変更・コピーと貼り付け・削除など）。
//!
//! キーと右クリックメニューのどちらからも、同じアクションとして届く。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::notification::Notification;
use gpui_kit::{
    AppContext as _, ClipboardEntry, ClipboardItem, ClipboardString, Context, ExternalPaths,
    SharedString, Window, actions,
};

use super::rows::{Row, RowKind};
use super::undo::{Origin, Step};
use super::{FileTree, FileTreeEvent};
use crate::file_ops::{self, FileOperation, describe_paths, display_name};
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
        Undo,
        Redo,
        SelectAll,
        ExtendPrevious,
        ExtendNext,
        SelectOnlyCurrent,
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

/// 失敗の通知に並べる数。
const MAX_FAILURES: usize = 5;

/// 済んだ操作と、その結果のパス。
type Done = Vec<(FileOperation, Option<PathBuf>)>;

/// 貼り付けるもの。
#[derive(Debug, PartialEq, Eq)]
struct Clipped {
    paths: Vec<PathBuf>,
    /// 切り取ったので、コピーではなく移動する。
    cut: bool,
}

fn clip(paths: &[PathBuf], cut: bool) -> ClipboardItem {
    let paths: Vec<_> = paths.iter().map(|path| path.to_string_lossy()).collect();
    ClipboardItem::new_string_with_json_metadata(
        paths.join("\n"),
        serde_json::json!({ CLIPBOARD_KEY: paths, "cut": cut }),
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
            let paths = value.get(CLIPBOARD_KEY)?.as_array()?;
            Some(Clipped {
                paths: paths
                    .iter()
                    .map(|path| path.as_str().map(PathBuf::from))
                    .collect::<Option<_>>()?,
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
    /// 選んでいるファイルとディレクトリ。プロジェクトのルートと、選んでいるディレクトリの中に
    /// あるもの（一緒に動く）は除く。
    pub(super) fn selected_entries(&self) -> Vec<PathBuf> {
        outermost(
            self.rows
                .selected_rows()
                .filter_map(Row::path)
                .filter(|path| *path != self.root),
        )
    }

    /// 選択の中心の行のパス。
    pub(super) fn selected_path(&self) -> Option<&Path> {
        self.rows.row(self.rows.selected()?)?.path()
    }

    /// 選択の中心のディレクトリか、中心のファイルのあるディレクトリ。なければルート。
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

    /// 利用者の操作をバックグラウンドで順に行い、結果をツリーに反映する。失敗は通知に出す。
    pub(super) fn perform(
        &mut self,
        operations: Vec<FileOperation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = FileOperation::label(&operations);
        self.perform_as(Origin::User, label, operations, window, cx);
    }

    fn perform_as(
        &mut self,
        origin: Origin,
        label: String,
        operations: Vec<FileOperation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if operations.is_empty() {
            return;
        }
        self.operating += 1;
        cx.spawn_in(window, async move |this, cx| {
            let (done, failed) = cx
                .background_spawn(async move { run_all(operations) })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.operating -= 1;
                if let Some((operation, error)) = failed.first() {
                    let message = if failed.len() == 1 {
                        error.clone()
                    } else {
                        summarize_failures(&failed)
                    };
                    window.push_notification(
                        Notification::error(message).title(operation.failure_title()),
                        cx,
                    );
                } else if let Some(what) = match origin {
                    Origin::User => None,
                    Origin::Undo => Some("取り消しました"),
                    Origin::Redo => Some("やり直しました"),
                } {
                    window.push_notification(Notification::success(format!("{label}を{what}")), cx);
                }
                this.finish(origin, label, &done, cx);
            })
            .ok();
        })
        .detach();
    }

    /// 済んだ操作 `done` をツリー・クリップボード・取り消しの記録に反映し、ほかに知らせる。
    fn finish(&mut self, origin: Origin, label: String, done: &Done, cx: &mut Context<Self>) {
        if done.is_empty() {
            return;
        }
        let mut renamed = HashMap::new();
        let mut shown = None;
        for (operation, result) in done {
            match operation {
                FileOperation::Rename { from, to } => {
                    self.reload_around(from, cx);
                    renamed.insert(from.clone(), to.clone());
                    cx.emit(FileTreeEvent::Renamed {
                        from: from.clone(),
                        to: to.clone(),
                    });
                }
                FileOperation::Trash(path) => {
                    self.reload_around(path, cx);
                    cx.emit(FileTreeEvent::Removed(path.clone()));
                    // 結果はゴミ箱の中なので、ツリーには出ない。
                    continue;
                }
                FileOperation::CreateFile(path) => cx.emit(FileTreeEvent::Open(path.clone())),
                FileOperation::CreateDirectory(_) | FileOperation::CopyInto { .. } => {}
            }
            if let Some(result) = result {
                self.reload_around(result, cx);
                shown = Some(result.clone());
            }
        }
        if let Some(path) = shown {
            self.reveal(path, cx);
        }
        update_clipboard(&renamed, cx);
        self.undo.record(origin, Step::reversing(label, done));
    }

    pub(super) fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        self.step_history(Origin::Undo, window, cx);
    }

    pub(super) fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        self.step_history(Origin::Redo, window, cx);
    }

    fn step_history(&mut self, origin: Origin, window: &mut Window, cx: &mut Context<Self>) {
        // 済んでいない操作はまだ記録にないので、待たずに取り消すと 1 つ前のものを戻してしまう。
        if self.operating > 0 {
            return;
        }
        if let Some(step) = self.undo.take(origin) {
            let label = step.label().to_owned();
            self.perform_as(origin, label, step.operations().to_vec(), window, cx);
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
                this.update(cx, |this, cx| this.perform(vec![operation], window, cx))
                    .ok();
                Ok(())
            },
            window,
            cx,
        );
    }

    pub(super) fn rename(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        // 名前は 1 つずつしか決められない。
        if self.rows.has_multiple_selected() {
            return;
        }
        let [from] = &self.selected_entries()[..] else {
            return;
        };
        let from = from.clone();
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
                    this.update(cx, |this, cx| {
                        this.perform(vec![FileOperation::Rename { from, to }], window, cx);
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
        let operations = self
            .selected_entries()
            .into_iter()
            .filter_map(|from| {
                let into = from.parent()?.to_path_buf();
                Some(FileOperation::CopyInto { from, into })
            })
            .collect();
        self.perform(operations, window, cx);
    }

    pub(super) fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        self.write_selected(true, cx);
    }

    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.write_selected(false, cx);
    }

    fn write_selected(&self, cut: bool, cx: &mut Context<Self>) {
        let paths = self.selected_entries();
        if !paths.is_empty() {
            cx.write_to_clipboard(clip(&paths, cut));
        }
    }

    pub(super) fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Clipped { paths, cut }) = cx.read_from_clipboard().and_then(|item| clipped(&item))
        else {
            return;
        };
        // コピーしたディレクトリを選んだまま貼り付けたら、その隣に置く。
        let mut into = self.selected_dir();
        if paths.contains(&into)
            && let Some(parent) = into.parent()
        {
            into = parent.to_path_buf();
        }
        let operations = if cut {
            moves(&paths, &into)
        } else {
            copies(&paths, &into)
        };
        self.perform(operations, window, cx);
    }

    pub(super) fn move_to_trash(
        &mut self,
        _: &MoveToTrash,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = self.selected_entries();
        if paths.is_empty() {
            return;
        }
        self.focus_handle.focus(window, cx);
        let description = if paths.iter().any(|path| path.is_dir()) {
            "ディレクトリは、中のファイルもすべて移します。ゴミ箱から元に戻せます。"
        } else {
            "ゴミ箱から元に戻せます。"
        };
        Self::confirm(
            format!("{}をゴミ箱に移しますか？", describe_paths(&paths)),
            description,
            "ゴミ箱に移す",
            ButtonVariant::Danger,
            paths.into_iter().map(FileOperation::Trash).collect(),
            window,
            cx,
        );
    }

    /// ドラッグした行を動かすときに、一緒に動かすもの。選んでいる行なら、選んでいるすべて。
    pub(super) fn dragged_entries(&self, path: &Path) -> Vec<PathBuf> {
        let selected = self
            .rows
            .position(path)
            .is_some_and(|ix| self.rows.is_selected(ix));
        if selected {
            self.selected_entries()
        } else {
            vec![path.to_path_buf()]
        }
    }

    /// ドラッグした `path` の行を `into` に移す。誤って動かしやすいので、確かめてから行う。
    pub(super) fn drop_entry(
        &self,
        path: &Path,
        into: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let operations = moves(&self.dragged_entries(path), into);
        let moved: Vec<&Path> = operations
            .iter()
            .filter_map(|operation| match operation {
                FileOperation::Rename { from, .. } => Some(from.as_path()),
                _ => None,
            })
            .collect();
        if moved.is_empty() {
            return;
        }
        Self::confirm(
            format!(
                "{}を「{}」に移しますか？",
                describe_paths(&moved),
                display_name(into)
            ),
            "ファイルの中の参照（import など）は書き換えません。",
            "移動",
            ButtonVariant::Primary,
            operations,
            window,
            cx,
        );
    }

    /// ほかのアプリからドラッグしたファイルを、`into` にコピーする。
    pub(super) fn drop_external(
        &mut self,
        paths: &ExternalPaths,
        into: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.perform(copies(paths.paths(), into), window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn confirm(
        title: impl Into<SharedString>,
        description: &'static str,
        ok_label: &'static str,
        variant: ButtonVariant,
        operations: Vec<FileOperation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = title.into();
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            let operations = operations.clone();
            alert
                .title(title.clone())
                .description(description)
                .confirm()
                .ok_text(ok_label)
                .ok_variant(variant)
                .cancel_text("キャンセル")
                .on_ok(move |_, window, cx| {
                    let operations = operations.clone();
                    this.update(cx, |this, cx| this.perform(operations, window, cx))
                        .ok();
                    true
                })
        });
    }

    pub(super) fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.rows.select_all();
        cx.notify();
    }

    pub(super) fn extend_previous(
        &mut self,
        _: &ExtendPrevious,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rows.extend_previous();
        self.reveal_selected(cx);
    }

    pub(super) fn extend_next(&mut self, _: &ExtendNext, _: &mut Window, cx: &mut Context<Self>) {
        self.rows.extend_next();
        self.reveal_selected(cx);
    }

    /// 複数の選択をやめる。1 つなら、Esc をほかに譲る。
    pub(super) fn select_only_current(
        &mut self,
        _: &SelectOnlyCurrent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rows.has_multiple_selected() {
            self.rows.select_only_current();
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    pub(super) fn copy_path(&mut self, _: &CopyPath, _: &mut Window, cx: &mut Context<Self>) {
        self.copy_paths(|path| Some(path), cx);
    }

    pub(super) fn copy_relative_path(
        &mut self,
        _: &CopyRelativePath,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = self.root.clone();
        self.copy_paths(
            |path| {
                path.strip_prefix(&root)
                    .ok()
                    .filter(|path| !path.as_os_str().is_empty())
            },
            cx,
        );
    }

    /// 選んでいる行のパスを、1 行に 1 つずつの文字列でコピーする。
    fn copy_paths(&self, form: impl Fn(&Path) -> Option<&Path>, cx: &mut Context<Self>) {
        let paths: Vec<_> = self
            .rows
            .selected_rows()
            .filter_map(|row| Some(form(row.path()?)?.to_string_lossy()))
            .collect();
        if !paths.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\n")));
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

/// 順に行い、済んだものと、失敗したもの（と理由）に分ける。1 つが失敗しても残りは続ける。
fn run_all(operations: Vec<FileOperation>) -> (Done, Vec<(FileOperation, String)>) {
    let mut done = Vec::new();
    let mut failed = Vec::new();
    for operation in operations {
        match operation.run() {
            Ok(result) => done.push((operation, result)),
            Err(error) => failed.push((operation, error.to_string())),
        }
    }
    (done, failed)
}

fn summarize_failures(failed: &[(FileOperation, String)]) -> String {
    let mut lines: Vec<String> = failed
        .iter()
        .take(MAX_FAILURES)
        .map(|(operation, error)| format!("{}: {error}", operation.failure_title()))
        .collect();
    if failed.len() > MAX_FAILURES {
        lines.push(format!("ほか {} 件", failed.len() - MAX_FAILURES));
    }
    lines.join("\n")
}

/// クリップボードにあるファイルを移したら、次の貼り付けは移した先からのコピーにする。
/// 切り取ったうちの一部だけを移せたなら、残りを切り取ったままにする。
fn update_clipboard(renamed: &HashMap<PathBuf, PathBuf>, cx: &mut gpui_kit::App) {
    if renamed.is_empty() {
        return;
    }
    let Some(Clipped { paths, cut }) = cx.read_from_clipboard().and_then(|item| clipped(&item))
    else {
        return;
    };
    let (moved, left): (Vec<_>, Vec<_>) = paths
        .iter()
        .cloned()
        .partition(|path| renamed.contains_key(path));
    if moved.is_empty() {
        return;
    }
    let item = if cut && !left.is_empty() {
        clip(&left, true)
    } else {
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .map(|path| renamed.get(&path).cloned().unwrap_or(path))
            .collect();
        clip(&paths, false)
    };
    cx.write_to_clipboard(item);
}

/// `paths` のうち、ほかの `paths` の中にないもの。
fn outermost<'a>(paths: impl Iterator<Item = &'a Path>) -> Vec<PathBuf> {
    let paths: Vec<&Path> = paths.collect();
    let all: HashSet<&Path> = paths.iter().copied().collect();
    paths
        .into_iter()
        .filter(|path| !path.ancestors().skip(1).any(|dir| all.contains(dir)))
        .map(Path::to_path_buf)
        .collect()
}

fn copies(paths: &[PathBuf], into: &Path) -> Vec<FileOperation> {
    paths
        .iter()
        .map(|from| FileOperation::CopyInto {
            from: from.clone(),
            into: into.to_path_buf(),
        })
        .collect()
}

/// `paths` を `into` の中に移す操作。すでにそこにあるものは除く。
fn moves(paths: &[PathBuf], into: &Path) -> Vec<FileOperation> {
    paths
        .iter()
        .filter_map(|from| {
            Some(FileOperation::Rename {
                from: from.clone(),
                to: moved_path(from, into)?,
            })
        })
        .collect()
}

/// `from` を `into` の中に移した後のパス。すでにそこにあれば `None`。
fn moved_path(from: &Path, into: &Path) -> Option<PathBuf> {
    if from.parent() == Some(into) || from == into {
        return None;
    }
    Some(into.join(from.file_name()?))
}
