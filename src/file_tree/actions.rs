//! ファイルツリーで選んでいる行への操作（作成・名前の変更・コピーと貼り付け・削除など）。
//!
//! キーと右クリックメニューのどちらからも、同じアクションとして届く。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::{
    App, AppContext as _, ClipboardEntry, ClipboardItem, ClipboardString, Context, ExternalPaths,
    Task, Window, actions,
};

use super::rows::{Row, RowKind};
use super::undo::{Origin, Step};
use super::{FileTree, FileTreeEvent};
use crate::file_ops::{
    self, Done, Failed, FileOperation, OperationLabel, describe_paths, display_name, rebase,
    run_all, run_each,
};
use crate::local_history::LocalHistory;
use crate::localization::{tr, tr_format};
use crate::name_dialog::{self, NamePrompt};
use crate::notifications::Notice;
use crate::shutdown;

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
        /// 選んでいるディレクトリの中のファイルの中身を検索する。
        FindInDirectory,
        Reload,
        CollapseAll,
        /// 1 行にまとめたディレクトリを、階層ごとの行に分ける。
        SplitRow,
        /// 分けたディレクトリを、1 行にまとめ直す。
        MergeRow,
        /// 選んでいるディレクトリを、検索などの対象から外す。
        Exclude,
        /// 選んでいるディレクトリの除外を解除する。
        Include
    ]
);

/// ツリーから書いたクリップボードの印。文字列としてはパスが入る。
const CLIPBOARD_KEY: &str = "taso-code-file";

/// 失敗の通知に並べる数。
const MAX_FAILURES: usize = 5;

/// 操作の前に確かめる文。
struct Confirmation {
    title: String,
    description: String,
    ok_label: &'static str,
}

/// 貼り付けるもの。
#[derive(Debug, PartialEq, Eq)]
struct Clipped {
    paths: Vec<PathBuf>,
    /// 切り取ったので、コピーではなく移動する。
    cut: bool,
}

/// `run` で `operations` を行う。書き換えるか消すファイルの、直前の内容を `history` に残す。
fn keeping(
    history: Option<&LocalHistory>,
    operations: Vec<FileOperation>,
    run: fn(Vec<FileOperation>) -> (Done, Failed),
) -> (Done, Failed) {
    let Some(history) = history else {
        return run(operations);
    };
    history.before_file_operations(&operations);
    let (done, failed) = run(operations);
    history.after_file_operations(done.iter().map(|(operation, _)| operation));
    (done, failed)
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

    /// 選んでいる、ただ 1 つのファイル。
    pub fn selected_file(&self) -> Option<PathBuf> {
        let mut rows = self.rows.selected_rows();
        let row = rows.next().filter(|row| row.dir_state().is_none())?;
        rows.next()
            .is_none()
            .then(|| row.path().map(Path::to_path_buf))?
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
        let moves = !operations.is_empty()
            && operations
                .iter()
                .all(|operation| matches!(operation, FileOperation::Rename { .. }));
        if self.updates_references && moves {
            cx.emit(FileTreeEvent::Move(operations));
            return;
        }
        let label = FileOperation::label(&operations);
        self.perform_as(Origin::User, label, operations, window, cx);
    }

    fn perform_as(
        &mut self,
        origin: Origin,
        label: OperationLabel,
        operations: Vec<FileOperation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if operations.is_empty() {
            return;
        }
        self.operating += 1;
        let writing = shutdown::of(cx).hold();
        let history = self.local_history.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (done, failed) = cx
                .background_spawn(async move {
                    let _writing = writing;
                    keeping(history.as_ref(), operations, run_all)
                })
                .await;
            this.update(cx, |this, cx| {
                this.operating -= 1;
                if failed.is_empty()
                    && let Some(message) = match origin {
                        Origin::User => None,
                        Origin::Undo => Some(tr_format!(
                            "{label}を取り消しました",
                            "Undid {label}",
                            "{label}을(를) 실행 취소했습니다"
                        )),
                        Origin::Redo => Some(tr_format!(
                            "{label}をやり直しました",
                            "Redid {label}",
                            "{label}을(를) 다시 실행했습니다"
                        )),
                    }
                {
                    cx.emit(Notice::success(message));
                }
                this.reflect(&done, &failed, cx);
                if !done.is_empty() {
                    this.undo.record(origin, Step::reversing(label, &done));
                }
            })
            .ok();
        })
        .detach();
    }

    /// 続けて行う操作を始める。終わったら、必ず [`Self::end_step`] を呼ぶ。間は取り消せない。
    pub fn begin_step(&mut self) {
        self.operating += 1;
    }

    /// [`Self::begin_step`] の後の操作の一部を行い、済んだものを返す。失敗は通知に出す。
    pub fn run_step(&self, operations: Vec<FileOperation>, cx: &mut Context<Self>) -> Task<Done> {
        let writing = shutdown::of(cx).hold();
        let history = self.local_history.clone();
        cx.spawn(async move |this, cx| {
            let (done, failed) = cx
                .background_spawn(async move {
                    let _writing = writing;
                    keeping(history.as_ref(), operations, run_all)
                })
                .await;
            this.update(cx, |this, cx| this.reflect(&done, &failed, cx))
                .ok();
            done
        })
    }

    /// [`Self::run_step`] と同じだが、互いに関わりのない操作を行う。1 つが失敗してもほかは戻さず、
    /// 失敗は通知に出さずに返す。
    pub fn run_independent_step(
        &self,
        operations: Vec<FileOperation>,
        cx: &mut Context<Self>,
    ) -> Task<(Done, Failed)> {
        let writing = shutdown::of(cx).hold();
        let history = self.local_history.clone();
        cx.spawn(async move |this, cx| {
            let (done, failed) = cx
                .background_spawn(async move {
                    let _writing = writing;
                    keeping(history.as_ref(), operations, run_each)
                })
                .await;
            this.update(cx, |this, cx| this.reflect(&done, &Failed::new(), cx))
                .ok();
            (done, failed)
        })
    }

    /// 続けて行った操作 `done` を、1 度に取り消せるように覚える。
    pub fn end_step(&mut self, label: impl Into<OperationLabel>, done: &Done) {
        self.operating -= 1;
        if !done.is_empty() {
            self.undo
                .record(Origin::User, Step::reversing(label.into(), done));
        }
    }

    /// 済んだ操作 `done` をツリーとクリップボードに反映し、ほかに知らせる。失敗は通知に出す。
    fn reflect(&mut self, done: &Done, failed: &Failed, cx: &mut Context<Self>) {
        if let Some((operation, error)) = failed.first() {
            let message = if failed.len() == 1 {
                error.clone()
            } else {
                summarize_failures(failed)
            };
            cx.emit(Notice::error(message).title(operation.failure_title()));
        }
        let mut renamed = HashMap::new();
        let mut rewritten: Vec<PathBuf> = Vec::new();
        let mut shown = None;
        for (operation, result) in done {
            match operation {
                FileOperation::Rename { from, to } => {
                    self.split.renamed(from, to, &self.root, cx);
                    self.reload_around(from, cx);
                    renamed.insert(from.clone(), to.clone());
                    for path in &mut rewritten {
                        if let Some(moved) = rebase(path, from, to) {
                            *path = moved;
                        }
                    }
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
                FileOperation::Rewrite(rewrite) => {
                    rewritten.push(rewrite.path().to_path_buf());
                    continue;
                }
                FileOperation::CreateFile(path) => cx.emit(FileTreeEvent::Open {
                    path: path.clone(),
                    focus: true,
                }),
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
        if !rewritten.is_empty() {
            cx.emit(FileTreeEvent::Rewritten(rewritten));
        }
        update_clipboard(&renamed, cx);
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
            let label = step.label().clone();
            self.perform_as(origin, label, step.operations().to_vec(), window, cx);
        }
    }

    pub(super) fn new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        let title = |dir: &str| {
            tr_format!(
                "{dir} に新しいファイルを作る",
                "New file in {dir}",
                "{dir}에 새 파일 만들기"
            )
        };
        self.prompt_new(title, FileOperation::CreateFile, window, cx);
    }

    pub(super) fn new_directory(
        &mut self,
        _: &NewDirectory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = |dir: &str| {
            tr_format!(
                "{dir} に新しいディレクトリを作る",
                "New directory in {dir}",
                "{dir}에 새 디렉터리 만들기"
            )
        };
        self.prompt_new(title, FileOperation::CreateDirectory, window, cx);
    }

    /// `title` には、作るディレクトリの名前を渡す。
    fn prompt_new(
        &mut self,
        title: fn(&str) -> String,
        operation: fn(PathBuf) -> FileOperation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dir = self.selected_dir();
        self.focus_handle.focus(window, cx);
        let this = cx.entity().downgrade();
        name_dialog::open(
            NamePrompt {
                title: title(&display_name(&dir)).into(),
                initial: String::new(),
                selected: None,
                ok_label: tr!("作成", "Create", "만들기"),
                checkbox: None,
                blank: None,
            },
            move |name, _, window, cx| {
                let operation = operation(file_ops::check_name(&dir, name, true, None)?);
                if name.ends_with('/') && matches!(operation, FileOperation::CreateFile(_)) {
                    return Err(tr!(
                        "ファイルの名前は「/」で終われません",
                        "A file name can't end with “/”",
                        "파일 이름은 ‘/’로 끝날 수 없습니다"
                    )
                    .into());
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
        self.rename_entry(from.clone(), window, cx);
    }

    /// `from` の新しい名前を尋ねて変える。
    pub(super) fn rename_entry(
        &mut self,
        from: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
                title: tr_format!(
                    "{name} の名前を変える",
                    "Rename {name}",
                    "{name} 이름 바꾸기"
                )
                .into(),
                initial: name,
                selected: Some(0..stem),
                ok_label: tr!("名前を変更", "Rename", "이름 바꾸기"),
                checkbox: None,
                blank: None,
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
        let has_dir = paths.iter().any(|path| path.is_dir());
        // まとめた行では、行に出ている上の階層まで消すように見える。
        let kept = self.merged_above(&paths);
        let operations = paths.iter().cloned().map(FileOperation::Trash).collect();
        Self::confirm(
            move || {
                let what = describe_paths(&paths);
                Confirmation {
                    title: tr_format!(
                        "{what}をゴミ箱に移しますか？",
                        "Move {what} to the Trash?",
                        "{what}을(를) 휴지통으로 이동하시겠습니까?"
                    ),
                    description: if let Some(kept) = &kept {
                        tr_format!(
                            "中のファイルもすべて移します。上の {kept} は残ります。ゴミ箱から元に戻せます。",
                            "Everything in it is moved too. {kept} above it stays. You can restore \
                             it from the Trash.",
                            "안의 파일도 모두 이동합니다. 상위의 {kept}은(는) 남습니다. 휴지통에서 복원할 수 \
                             있습니다."
                        )
                    } else if has_dir {
                        tr!(
                            "ディレクトリは、中のファイルもすべて移します。ゴミ箱から元に戻せます。",
                            "Directories are moved with everything in them. You can restore them \
                             from the Trash.",
                            "디렉터리는 안의 파일도 모두 이동합니다. 휴지통에서 복원할 수 있습니다."
                        )
                        .to_owned()
                    } else {
                        tr!(
                            "ゴミ箱から元に戻せます。",
                            "Items in the Trash can be restored.",
                            "휴지통에서 복원할 수 있습니다."
                        )
                        .to_owned()
                    },
                    ok_label: tr!("ゴミ箱に移す", "Move to Trash", "휴지통으로 이동"),
                }
            },
            ButtonVariant::Danger,
            operations,
            window,
            cx,
        );
    }

    /// `paths` がまとめた行の 1 つだけなら、その行の、操作の効かない上の階層の名前。
    pub(super) fn merged_above(&self, paths: &[PathBuf]) -> Option<String> {
        let [path] = paths else { return None };
        let row = self.rows.row(self.rows.exact_position(path)?)?;
        let above = path.parent()?.strip_prefix(row.head()?.parent()?).ok()?;
        row.is_merged()
            .then(|| above.to_string_lossy().into_owned())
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
        let moved: Vec<PathBuf> = operations
            .iter()
            .filter_map(|operation| match operation {
                FileOperation::Rename { from, .. } => Some(from.clone()),
                _ => None,
            })
            .collect();
        if moved.is_empty() {
            return;
        }
        let into = display_name(into);
        let updates_references = self.updates_references;
        Self::confirm(
            move || {
                let what = describe_paths(&moved);
                Confirmation {
                    title: tr_format!(
                        "{what}を「{into}」に移しますか？",
                        "Move {what} to “{into}”?",
                        "{what}을(를) ‘{into}’(으)로 이동하시겠습니까?"
                    ),
                    description: if updates_references {
                        tr!(
                            "ファイルの中の参照（import など）も、言語サーバーの分かる範囲で書き換えます。",
                            "References in files (such as imports) are also updated, as far as the \
                             language server can find them.",
                            "파일 안의 참조(import 등)도 언어 서버가 찾을 수 있는 범위에서 수정합니다."
                        )
                        .to_owned()
                    } else {
                        tr!(
                            "ファイルの中の参照（import など）は書き換えません。",
                            "References in files (such as imports) are not updated.",
                            "파일 안의 참조(import 등)는 수정하지 않습니다."
                        )
                        .to_owned()
                    },
                    ok_label: tr!("移動", "Move", "이동"),
                }
            },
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

    /// 確かめてから `operations` を行う。`text` は、描くたびに呼ぶ。
    fn confirm(
        text: impl Fn() -> Confirmation + 'static,
        variant: ButtonVariant,
        operations: Vec<FileOperation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            let operations = operations.clone();
            let Confirmation {
                title,
                description,
                ok_label,
            } = text();
            alert
                .title(title)
                .description(description)
                .confirm()
                .ok_text(ok_label)
                .ok_variant(variant)
                .cancel_text(tr!("キャンセル", "Cancel", "취소"))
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

    pub(super) fn find_in_directory(
        &mut self,
        _: &FindInDirectory,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(FileTreeEvent::FindIn(self.selected_dir()));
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

impl FileTree {
    /// 選んでいるのがまとめた行なら、その階層。深いものから並ぶ。
    pub(super) fn merged_levels(&self) -> Vec<PathBuf> {
        self.rows
            .selected()
            .and_then(|ix| self.rows.row(ix))
            .filter(|row| row.is_merged())
            .map_or_default(|row| row.levels().map(Path::to_path_buf).collect())
    }

    /// 選んでいるディレクトリの前後の、分けたディレクトリのうち、まとめ直せるもの。上から並べる。
    pub(super) fn mergeable_dirs(&self) -> Vec<PathBuf> {
        let Some(dir) = self
            .rows
            .selected()
            .and_then(|ix| self.rows.row(ix)?.head())
        else {
            return Vec::new();
        };
        let mut dirs = self.split.around(dir);
        dirs.retain(|dir| {
            !self
                .rows
                .exact_position(dir)
                .is_some_and(|ix| self.rows.is_known_to_branch(ix))
        });
        dirs
    }

    pub(super) fn split_row(&mut self, _: &SplitRow, _: &mut Window, cx: &mut Context<Self>) {
        let mut dirs = self.merged_levels();
        if dirs.is_empty() {
            return;
        }
        // 最も深いものは、もともと子とまとまらない。
        dirs.remove(0);
        dirs.reverse();
        self.set_split(&dirs, true, cx);
    }

    pub(super) fn merge_row(&mut self, _: &MergeRow, _: &mut Window, cx: &mut Context<Self>) {
        self.set_split(&self.mergeable_dirs(), false, cx);
    }

    /// `dirs` は上から並べる。
    fn set_split(&mut self, dirs: &[PathBuf], split: bool, cx: &mut Context<Self>) {
        let Some(top) = dirs.first() else { return };
        self.split.set(dirs, split, &self.root, cx);
        self.reload_around(top, cx);
    }

    /// 選んでいるディレクトリのうち、除外できるものと、除外を解除できるもの。プロジェクトの
    /// ルートと、除外しているディレクトリの中にあるものは、どちらにも入らない。
    pub(super) fn exclusion_targets(&self, cx: &App) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let rows = self
            .rows
            .selected_rows()
            .filter(|row| row.depth() > 0 && row.dir_state().is_some());
        let (mut exclude, mut include) = (Vec::new(), Vec::new());
        if self.exclusions.is_none() {
            return (exclude, include);
        }
        for row in rows {
            // まとめた行では、途中の階層を除外していることがある。
            if let Some(dir) = self.excluded_level(row, cx) {
                include.push(dir.to_path_buf());
            } else if let Some(dir) = row.path()
                && self.exclusion(dir, cx).is_none()
            {
                exclude.push(dir.to_path_buf());
            }
        }
        (exclude, include)
    }

    pub(super) fn exclude(&mut self, _: &Exclude, _: &mut Window, cx: &mut Context<Self>) {
        // 中のものは、外側と一緒に外れる。
        let dirs = outermost(self.exclusion_targets(cx).0.iter().map(PathBuf::as_path));
        self.set_excluded(&dirs, true, cx);
    }

    pub(super) fn include(&mut self, _: &Include, _: &mut Window, cx: &mut Context<Self>) {
        let dirs = self.exclusion_targets(cx).1;
        self.set_excluded(&dirs, false, cx);
    }

    fn set_excluded(&self, dirs: &[PathBuf], excluded: bool, cx: &mut Context<Self>) {
        if let Some(link) = self.exclusions.as_ref().filter(|_| !dirs.is_empty()) {
            link.exclusions.update(cx, |exclusions, cx| {
                exclusions.set_excluded(dirs, excluded, cx);
            });
        }
    }
}

fn summarize_failures(failed: &Failed) -> String {
    let mut lines: Vec<String> = failed
        .iter()
        .take(MAX_FAILURES)
        .map(|(operation, error)| format!("{}: {error}", operation.failure_title()))
        .collect();
    if failed.len() > MAX_FAILURES {
        let rest = failed.len() - MAX_FAILURES;
        lines.push(tr_format!(
            "ほか {rest} 件",
            "and {rest} more",
            "외 {rest}개"
        ));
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
