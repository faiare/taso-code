//! キー・どこでも検索・ポップアップから行う Git の操作。
//!
//! 対象のファイルは、フォーカスのあるファイルツリー・Git・コミットの一覧で選んでいるもの。ほかの所に
//! フォーカスがあれば、前面のタブのファイル。

use gpui_kit::{App, Window, actions};
use gpui_kit::{ClipboardItem, Context, Div, Entity, Focusable as _, InteractiveElement as _};

use super::{GitIntegration, ToolWindow, Workbench};
use crate::diff_view::DiffView;
use crate::file_tree::history_target;
use crate::git::{Comparison, HistoryTarget, Operation, Revisions, Rollback, rollback};
use crate::git_log::change_list::ChangeList;
use crate::git_state::GitState;
use crate::localization::tr;
use crate::notifications::Notice;
use crate::{commit_panel, git_dialogs, git_menus};

actions!(
    git_actions,
    [
        /// 対象のファイルを選んだ状態で、コミットのツールウィンドウを開く。
        CommitFile,
        /// Git の操作のポップアップを開く。
        OpenGitPopup,
        /// 今のブランチに上流の変更を取り込む。
        PullBranch,
        /// 今のブランチをプッシュするかを確かめる。
        PushBranch,
        /// すべてのリモートから取ってくる。
        FetchRemotes,
        /// 対象のファイルの変更を、最後のコミットに戻すかを確かめる。
        RollBackChanges,
        /// 対象のファイルの、コミットしていない変更を比べる。
        CompareChanges,
        /// 前面の比較で選んだ行をステージする、またはステージを取り消す。
        ToggleLinesStaged,
        /// 対象のファイルの履歴を Git のツールウィンドウに出す。
        ShowFileHistory,
        /// 前面のエディタに、行ごとの最後のコミットを出すか、消す。
        ToggleBlame,
        /// ブランチのメニューを開く。
        ShowBranches,
        /// 新しいブランチの名前を尋ねる。
        CreateBranch,
        /// 作業ツリーを選んで、プロジェクトとして開く。
        ShowWorktrees,
        /// 今のブランチの名前をクリップボードに入れる。
        CopyBranchName
    ]
);

impl Workbench {
    /// Git のアクションを `element` で受ける。
    pub(super) fn on_git_actions(element: Div, cx: &Context<Self>) -> Div {
        Self::on_ongoing_actions(Self::on_commit_actions(element, cx), cx)
            .on_action(cx.listener(Self::open_git_popup))
            .on_action(cx.listener(Self::rebase_interactively))
            .on_action(cx.listener(Self::show_branches))
            .on_action(cx.listener(Self::show_worktrees))
            .on_action(cx.listener(|this, _: &PullBranch, window, cx| {
                this.run_git(git_menus::pull, no_upstream, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FetchRemotes, window, cx| {
                this.run_git(git_menus::fetch, no_remote, window, cx);
            }))
            .on_action(cx.listener(Self::commit_file))
            .on_action(cx.listener(Self::push_branch))
            .on_action(cx.listener(Self::roll_back_changes))
            .on_action(cx.listener(Self::compare_changes))
            .on_action(cx.listener(Self::toggle_lines_staged))
            .on_action(cx.listener(Self::show_file_history))
            .on_action(cx.listener(Self::toggle_blame))
            .on_action(cx.listener(Self::create_branch))
            .on_action(cx.listener(Self::copy_branch_name))
    }

    /// Git の状態。リポジトリでなければ `None`。
    pub(super) fn git_state(&self) -> Option<&Entity<GitState>> {
        match &self.git {
            GitIntegration::Repository { state, .. } => Some(state),
            _ => None,
        }
    }

    /// Git の状態。使えなければ、その理由を知らせる。
    pub(super) fn usable_git(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<GitState>> {
        let reason = match &self.git {
            GitIntegration::Repository { state, .. } => return Some(state.clone()),
            GitIntegration::Discovering => return None,
            GitIntegration::Restricted => tr!(
                "制限モードでは、Git を使えません。",
                "Git is unavailable in restricted mode.",
                "제한 모드에서는 Git을 사용할 수 없습니다."
            ),
            GitIntegration::None => tr!(
                "このプロジェクトは Git のリポジトリではありません。",
                "This project is not a Git repository.",
                "이 프로젝트는 Git 저장소가 아닙니다."
            ),
        };
        self.show_notice(Notice::info(reason), window, cx);
        None
    }

    /// リポジトリを変える操作を始められる Git の状態。使えないか、ほかの操作の実行中なら、知らせる。
    pub(super) fn idle_git(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<GitState>> {
        let state = self.usable_git(window, cx)?;
        if state.read(cx).running().is_some() {
            self.show_notice(Notice::info(commit_panel::busy()), window, cx);
            return None;
        }
        Some(state)
    }

    /// フォーカスのある、Git かコミットのツールウィンドウの、ファイルの一覧。
    fn focused_changes<'a>(&'a self, window: &Window, cx: &'a App) -> Option<&'a ChangeList> {
        let GitIntegration::Repository { log, commit, .. } = &self.git else {
            return None;
        };
        let changes = match self.focused_tool(window, cx)? {
            ToolWindow::Git => log.read(cx).changes(),
            ToolWindow::Commit => commit.as_ref()?.0.read(cx).shown_changes(cx),
            _ => return None,
        };
        Some(changes.read(cx))
    }

    /// 対象のファイルかディレクトリ（リポジトリの最上位からの相対パスと、ディレクトリか）。
    fn git_targets(&self, window: &Window, cx: &App) -> Vec<(String, bool)> {
        let Some(state) = self.git_state() else {
            return Vec::new();
        };
        let repository = state.read(cx).repository();
        if self.file_tree.focus_handle(cx).contains_focused(window, cx) {
            let selected = self.file_tree.read(cx).selected_in_repository(repository);
            if !selected.is_empty() {
                return selected;
            }
        } else if let Some(selected) = self
            .focused_changes(window, cx)
            .and_then(ChangeList::selected_path)
        {
            return vec![selected];
        }
        self.active_repository_path(cx)
            .map(|path| (path, false))
            .into_iter()
            .collect()
    }

    /// 前面のタブで開いているか比べているファイルの、リポジトリの最上位からの相対パス。
    fn active_repository_path(&self, cx: &App) -> Option<String> {
        let repository = self.git_state()?.read(cx).repository();
        let editor = self.editor.read(cx);
        if let Some(comparison) = editor.active_comparison(cx) {
            return Some(comparison.file().path().to_owned());
        }
        if let Some(path) = editor.active_conflict(cx) {
            return Some(path.to_owned());
        }
        repository.repo_path(editor.active_path()?)
    }

    pub(super) fn target_paths(&self, window: &Window, cx: &App) -> Vec<String> {
        let targets = self.git_targets(window, cx).into_iter();
        targets.map(|(path, _)| path).collect()
    }

    pub(super) fn rollback_plan(&self, window: &Window, cx: &App) -> Option<Rollback> {
        let loaded = self.git_state()?.read(cx).loaded();
        rollback(loaded.snapshot().changes(), &self.target_paths(window, cx))
    }

    /// コミットしていない変更のある対象。なければ `None`。
    pub(super) fn commit_targets(&self, window: &Window, cx: &App) -> Option<Vec<String>> {
        let targets = self.target_paths(window, cx);
        let changes = self.git_state()?.read(cx).loaded().snapshot().changes();
        changes
            .staged()
            .iter()
            .chain(changes.unstaged())
            .any(|file| file.is_in(&targets))
            .then_some(targets)
    }

    fn commit_file(&mut self, _: &CommitFile, window: &mut Window, cx: &mut Context<Self>) {
        if self.usable_git(window, cx).is_none() {
            return;
        }
        let Some(targets) = self.commit_targets(window, cx) else {
            self.show_notice(Notice::info(no_changes()), window, cx);
            return;
        };
        if let Some(panel) = self.show_commit_panel(window, cx) {
            panel.update(cx, |panel, cx| panel.reveal(&targets, window, cx));
        }
    }

    /// 比べるもの。変更の一覧で選んでいるもののほかは、ステージしていない変更を先に選ぶ。
    pub(super) fn target_comparison(&self, window: &Window, cx: &App) -> Option<Comparison> {
        let state = self.git_state()?;
        if let Some(selected) = self
            .focused_changes(window, cx)
            .and_then(ChangeList::selected_comparison)
        {
            return Some(selected.clone());
        }
        let targets = self.git_targets(window, cx);
        let [(path, false)] = targets.as_slice() else {
            return None;
        };
        let changes = state.read(cx).loaded().snapshot().changes();
        let unstaged = changes.unstaged_file(path);
        let (revisions, file) = unstaged
            .map(|file| (Revisions::Unstaged, file))
            .or_else(|| Some((Revisions::Staged, changes.staged_file(path)?)))?;
        Some(Comparison::new(revisions, file.clone()))
    }

    pub(super) fn target_history(&self, window: &Window, cx: &App) -> Option<HistoryTarget> {
        let targets = self.git_targets(window, cx);
        let [(path, is_dir)] = targets.as_slice() else {
            return None;
        };
        history_target(self.git_state()?, path, *is_dir, cx)
    }

    /// 注釈を付けるファイル。コミットしたことがないか、大きすぎれば `None`。
    pub(super) fn blame_target(&self, cx: &App) -> Option<String> {
        if !self.editor.read(cx).can_annotate(cx) {
            return None;
        }
        let path = self.active_repository_path(cx)?;
        history_target(self.git_state()?, &path, false, cx)?;
        Some(path)
    }

    fn run_git(
        &self,
        operation: fn(&crate::git::Snapshot) -> Option<Operation>,
        unavailable: fn() -> &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.idle_git(window, cx) else {
            return;
        };
        let operation = operation(state.read(cx).loaded().snapshot());
        match operation {
            Some(operation) => state.update(cx, |state, cx| state.run(operation, cx)),
            None => self.show_notice(Notice::info(unavailable()), window, cx),
        }
    }

    fn push_branch(&mut self, _: &PushBranch, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.idle_git(window, cx) else {
            return;
        };
        let loaded = state.read(cx).loaded().clone();
        let snapshot = loaded.snapshot();
        match git_menus::push_head(snapshot) {
            Some(push) => {
                let ahead = git_menus::current_branch(snapshot).map_or(0, crate::git::Ref::ahead);
                git_dialogs::push(state, push, ahead, window, cx);
            }
            None => self.show_notice(Notice::info(no_remote()), window, cx),
        }
    }

    fn roll_back_changes(
        &mut self,
        _: &RollBackChanges,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.idle_git(window, cx) else {
            return;
        };
        let Some(plan) = self.rollback_plan(window, cx) else {
            self.show_notice(Notice::info(no_changes()), window, cx);
            return;
        };
        // 待っている自動保存が、戻した後に書かれないようにする。
        self.editor
            .update(cx, |editor, cx| editor.flush(window, cx))
            .detach();
        git_dialogs::roll_back(state, plan, window, cx);
    }

    fn compare_changes(&mut self, _: &CompareChanges, window: &mut Window, cx: &mut Context<Self>) {
        if self.usable_git(window, cx).is_none() {
            return;
        }
        let Some(comparison) = self.target_comparison(window, cx) else {
            self.show_notice(Notice::info(no_changes()), window, cx);
            return;
        };
        self.open_comparison(comparison, window, cx);
    }

    fn toggle_lines_staged(
        &mut self,
        _: &ToggleLinesStaged,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.idle_git(window, cx).is_none() {
            return;
        }
        let diff = self.editor.read(cx).active_diff().cloned();
        let result = diff.map_or_else(
            || {
                Err(tr!(
                    "コミットしていない変更の比較を開いて、行を選んでください。",
                    "Open the diff of an uncommitted change and select lines in it.",
                    "커밋하지 않은 변경 사항의 차이를 열고 줄을 선택하세요."
                ))
            },
            |diff| diff.update(cx, DiffView::toggle_picked_lines),
        );
        if let Err(reason) = result {
            self.show_notice(Notice::info(reason), window, cx);
        }
    }

    fn show_file_history(
        &mut self,
        _: &ShowFileHistory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.usable_git(window, cx).is_none() {
            return;
        }
        match self.target_history(window, cx) {
            Some(target) => self.show_history(target, window, cx),
            None => self.show_notice(Notice::info(never_committed()), window, cx),
        }
    }

    fn toggle_blame(&mut self, _: &ToggleBlame, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.read(cx).is_annotated() {
            self.editor
                .update(cx, crate::editor_tabs::EditorTabs::close_annotations);
            return;
        }
        let Some(state) = self.usable_git(window, cx) else {
            return;
        };
        match self.blame_target(cx) {
            Some(path) => self.editor.update(cx, |editor, cx| {
                editor.annotate(path, &state, window, cx);
            }),
            None => self.show_notice(
                Notice::info(tr!(
                    "注釈は、コミットしたことのある、大きすぎないファイルのエディタに付けられます。",
                    "Annotations are available in the editor for committed files that aren't \
                     too large.",
                    "주석은 커밋된 적이 있고 너무 크지 않은 파일의 편집기에서 사용할 수 있습니다."
                )),
                window,
                cx,
            ),
        }
    }

    fn create_branch(&mut self, _: &CreateBranch, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.idle_git(window, cx) else {
            return;
        };
        let loaded = state.read(cx).loaded().clone();
        let head = loaded.snapshot().head();
        match head.oid() {
            Some(oid) => {
                let start = head.branch().unwrap_or(oid).to_owned();
                git_dialogs::new_branch(state, start, window, cx);
            }
            None => self.show_notice(
                Notice::info(tr!(
                    "まだコミットがないため、ブランチを作れません。",
                    "There are no commits yet to create a branch from.",
                    "아직 커밋이 없어 브랜치를 만들 수 없습니다."
                )),
                window,
                cx,
            ),
        }
    }

    fn copy_branch_name(
        &mut self,
        _: &CopyBranchName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.usable_git(window, cx) else {
            return;
        };
        let branch = state.read(cx).loaded().snapshot().head().branch();
        match branch.filter(|name| !name.is_empty()).map(str::to_owned) {
            Some(branch) => cx.write_to_clipboard(ClipboardItem::new_string(branch)),
            None => self.show_notice(
                Notice::info(tr!(
                    "ブランチを離れているため、コピーする名前がありません。",
                    "There is no branch name to copy because no branch is checked out.",
                    "브랜치를 벗어나 있어 복사할 이름이 없습니다."
                )),
                window,
                cx,
            ),
        }
    }
}

fn no_upstream() -> &'static str {
    tr!(
        "今のブランチに上流がないため、プルできません。",
        "Couldn't pull because the current branch has no upstream.",
        "현재 브랜치에 업스트림이 없어 풀할 수 없습니다."
    )
}

fn no_remote() -> &'static str {
    tr!(
        "リモートがないか、ブランチを離れているため、できません。",
        "This needs a remote and a checked-out branch.",
        "원격이 없거나 브랜치를 벗어나 있어 실행할 수 없습니다."
    )
}

fn no_changes() -> &'static str {
    tr!(
        "対象のファイルに、コミットしていない変更はありません。",
        "The selected file has no uncommitted changes.",
        "대상 파일에 커밋하지 않은 변경 사항이 없습니다."
    )
}

fn never_committed() -> &'static str {
    tr!(
        "コミットしたことのあるファイルを 1 つ選ぶと、履歴を表示できます。",
        "Select one committed file to show its history.",
        "커밋된 적이 있는 파일 하나를 선택하면 기록을 볼 수 있습니다."
    )
}
