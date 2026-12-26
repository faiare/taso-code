//! ファイルの中身の検索と置換。置換は、名前の変更と同じくファイルツリーの操作としてディスクに行う。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gpui_kit::{App, AppContext as _, Context, Entity, Focusable as _, Subscription, Window};
use lsp_types::Position;

use super::Workbench;
use super::refactoring::undo_hint;
use super::tool_window::ToolWindow;
use crate::file_ops::{Done, FileOperation, OperationLabel};
use crate::file_tree::FileTree;
use crate::localization::{plural, tr, tr_format};
use crate::lsp::Encoding;
use crate::notifications::Notice;
use crate::text_search::{Dismiss, OpenMatch, Replacement, Target, TextSearch};
use crate::windows::{FindInFiles, ReplaceInFiles};

/// 置き換えなかったファイルを並べる数。
const MAX_LEFT: usize = 5;

impl Workbench {
    /// 検索のツールウィンドウからの、移動・置換・閉じる頼み・知らせを受ける。
    pub(super) fn watch_text_search(
        search: &Entity<TextSearch>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        Subscription::join(
            Subscription::join(
                cx.subscribe_in(search, window, Self::open_match),
                cx.subscribe_in(search, window, Self::replace_matches),
            ),
            Subscription::join(
                cx.subscribe_in(search, window, Self::dismiss_text_search),
                Self::show_notices(search, window, cx),
            ),
        )
    }

    /// 検索のツールウィンドウの中にフォーカスがあるか。
    pub(super) fn text_search_contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.text_search
            .focus_handle(cx)
            .contains_focused(window, cx)
    }

    /// ⌘⇧F。検索のツールウィンドウを開いて、入力欄にフォーカスを移す。エディタで選んでいる文が
    /// あれば、それを探す。
    pub(super) fn find_in_files(
        &mut self,
        _: &FindInFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_text_search(false, window, cx);
    }

    /// ⌘⇧R。[`Self::find_in_files`] と同じで、置換後の文の欄も出す。
    pub(super) fn replace_in_files(
        &mut self,
        _: &ReplaceInFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_text_search(true, window, cx);
    }

    fn open_text_search(&mut self, replacing: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.show_text_search(window, cx) {
            return;
        }
        // 検索の入力欄にいるときは、打った文を残す。
        let selected = self
            .editor
            .read(cx)
            .active_editor()
            .filter(|editor| editor.focus_handle(cx).contains_focused(window, cx))
            .map(|editor| editor.read(cx).selected_value());
        // 行をまたぐ文は探せない。
        let text = selected
            .as_ref()
            .and_then(|text| text.lines().next())
            .filter(|line| !line.trim().is_empty());
        self.text_search.update(cx, |search, cx| {
            search.set_replacing(replacing, cx);
            search.open(text, window, cx);
        });
    }

    /// 検索のツールウィンドウを開いて、`dir` の中だけを探す。
    pub(super) fn find_in_directory(
        &mut self,
        dir: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.show_text_search(window, cx) {
            self.text_search
                .update(cx, |search, cx| search.open_in(dir, window, cx));
        }
    }

    /// 検索のツールウィンドウを開き、検索できるかを返す。
    fn show_text_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.layout.is_open(ToolWindow::Search);
        if !self.trusted {
            // 使えない理由を見せるだけなので、フォーカスは移さない。
            if !open {
                self.toggle_tool(ToolWindow::Search, window, cx);
            }
            return false;
        }
        if !open {
            self.layout.toggle(ToolWindow::Search);
            cx.notify();
        }
        true
    }

    fn open_match(
        &mut self,
        _: &Entity<TextSearch>,
        found: &OpenMatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = Position::new(found.line, found.column);
        self.jump_to(
            &found.path,
            position,
            Encoding::Utf8,
            found.tenure,
            window,
            cx,
        );
    }

    /// 検索のツールウィンドウを閉じて、エディタに戻る。
    fn dismiss_text_search(
        &mut self,
        search: &Entity<TextSearch>,
        _: &Dismiss,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = search.focus_handle(cx);
        self.toggle_focused(ToolWindow::Search, &focus, window, cx);
    }

    /// 検索のツールウィンドウで決めた置換を行う。
    fn replace_matches(
        &mut self,
        _: &Entity<TextSearch>,
        replacement: &Replacement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.trusted {
            return;
        }
        let replacement = replacement.clone();
        let target = replacement.target();
        let saved = self
            .editor
            .update(cx, |editor, cx| editor.flush(window, cx));
        let tree = self.file_tree.clone();
        tree.update(cx, |tree, _| tree.begin_step());
        let waiting = Self::tell_when_slow(
            tr!(
                "ファイルを置き換えています…",
                "Replacing in files…",
                "파일에서 바꾸는 중…"
            ),
            window,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            saved.await;
            // 待つ間に信頼を取り消していたら、行わない。
            let unsaved = this
                .update(cx, |this, cx| {
                    let editor = this.editor.read(cx);
                    let unsaved = replacement.paths().filter(|path| editor.is_unsaved(path));
                    this.trusted
                        .then(|| unsaved.map(Path::to_path_buf).collect::<BTreeSet<_>>())
                })
                .ok()
                .flatten();
            let mut report = Report::default();
            let mut done = Done::new();
            if let Some(unsaved) = unsaved {
                let plan = cx
                    .background_spawn(async move { replacement.plan(&unsaved) })
                    .await;
                report.left = plan.left;
                let mut places = BTreeMap::new();
                let mut operations = Vec::new();
                for (operation, count) in plan.rewrites {
                    if let FileOperation::Rewrite(rewrite) = &operation {
                        places.insert(rewrite.path().to_path_buf(), count);
                    }
                    operations.push(operation);
                }
                let run = tree.update(cx, |_, cx| FileTree::run_independent_step(operations, cx));
                let (written, failed) = run.await;
                for (operation, error) in failed {
                    if let FileOperation::Rewrite(rewrite) = operation {
                        report.left.push((rewrite.path().to_path_buf(), error));
                    }
                }
                report.files = written.len();
                report.places = written
                    .iter()
                    .filter_map(|(_, path)| places.get(path.as_ref()?))
                    .sum();
                done = written;
            }
            drop(waiting);
            tree.update(cx, |tree, _| {
                tree.end_step(OperationLabel::Replacement(report.places), &done);
            });
            this.update_in(cx, |this, window, cx| {
                if let Some(notice) = report.notice(&this.root, target, cx) {
                    this.notify_user(notice, window, cx);
                }
                this.text_search
                    .update(cx, |search, cx| search.refresh(window, cx));
            })
            .ok();
        })
        .detach();
    }
}

/// 置換の結果。
#[derive(Default)]
struct Report {
    places: usize,
    files: usize,
    /// 置き換えなかったファイル（またはその一部）と、その理由。
    left: Vec<(PathBuf, String)>,
}

impl Report {
    /// 利用者に知らせること。1 行の置換は、済んだことが一覧で分かるので、残ったときだけ知らせる。
    fn notice(&self, root: &Path, target: Target, cx: &App) -> Option<Notice> {
        let Self { places, files, .. } = self;
        let matches = plural(*places, "match", "matches");
        let files_noun = plural(*files, "file", "files");
        let hint = undo_hint(cx);
        let done = tr_format!(
            "{places} か所（{files} ファイル）を置き換えました。{hint}",
            "Replaced {places} {matches} in {files} {files_noun}. {hint}",
            "파일 {files}개에서 {places}곳을 바꿨습니다. {hint}"
        );
        if self.left.is_empty() {
            let is_line = matches!(target, Target::Line { .. });
            return (self.places > 0 && !is_line).then(|| Notice::success(done));
        }
        let mut lines = Vec::new();
        if self.places > 0 {
            lines.push(done);
        }
        lines.extend(self.left.iter().take(MAX_LEFT).map(|(path, reason)| {
            let path = path.strip_prefix(root).unwrap_or(path);
            format!("{}: {reason}", path.display())
        }));
        if self.left.len() > MAX_LEFT {
            let rest = self.left.len() - MAX_LEFT;
            let files = plural(rest, "file", "files");
            lines.push(tr_format!(
                "ほか {rest} ファイル",
                "and {rest} more {files}",
                "외 파일 {rest}개"
            ));
        }
        Some(Notice::warning(lines.join("\n")).title(tr!(
            "置き換えていない所があります",
            "Some matches were not replaced",
            "바꾸지 않은 곳이 있습니다"
        )))
    }
}
