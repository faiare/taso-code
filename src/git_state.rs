//! プロジェクトの Git リポジトリの様子と、そこで実行する操作。
//!
//! 読み込みも操作もバックグラウンドで `git` を呼ぶ。タイトルバーのブランチと Git のツールウィンドウは
//! どちらもこの状態を見て描き、操作が終わると読み直した様子が両方に届く。

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::{App, AppContext as _, Context, EventEmitter, Task};

use crate::file_watcher::FileChanges;
use crate::git::conflict::Conflict;
use crate::git::graph::{self, GraphRow};
use crate::git::{
    Blame, BranchDifference, CommitDetails, Comparison, GitError, HistoryTarget, LogScope,
    Operation, PathHistory, RebaseRange, Ref, Reload, Repository, Snapshot, Stash, StashFiles,
    TreeStatus, UnmergedBranch, WorkingChanges, Worktree,
};
use crate::local_history::LocalHistory;
use crate::localization::tr;
use crate::notifications::Notice;
use crate::shutdown;

/// 一度に読むコミットの数。続きは「さらに読み込む」で同じ数ずつ足す。
pub const LOG_PAGE: usize = 1_000;

/// 読み込んだ様子と、ログの各行のグラフ。
#[derive(Clone, Default)]
pub struct Loaded {
    snapshot: Snapshot,
    tree_status: TreeStatus,
    graph: Vec<GraphRow>,
    /// コミットを指すブランチ・タグの、`snapshot.refs()` での位置。
    refs_by_oid: HashMap<String, Vec<usize>>,
}

impl Loaded {
    fn new(snapshot: Snapshot) -> Self {
        let graph = graph::layout(
            snapshot
                .commits()
                .iter()
                .map(|commit| (commit.oid(), commit.parents().iter().map(String::as_str))),
        );
        let mut refs_by_oid: HashMap<String, Vec<usize>> = HashMap::new();
        for (ix, r) in snapshot.refs().iter().enumerate() {
            refs_by_oid.entry(r.oid().to_owned()).or_default().push(ix);
        }
        Self {
            tree_status: snapshot.tree_status(),
            snapshot,
            graph,
            refs_by_oid,
        }
    }

    /// コミットしていない変更だけを差し替えたもの。
    fn with_changes(&self, changes: WorkingChanges) -> Self {
        let mut loaded = self.clone();
        loaded.snapshot.set_changes(changes);
        loaded.tree_status = loaded.snapshot.tree_status();
        loaded
    }

    /// ファイルツリーに出す、パスごとの状態。
    pub fn tree_status(&self) -> &TreeStatus {
        &self.tree_status
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// ログの `ix` 行目のグラフ。
    pub fn graph_row(&self, ix: usize) -> Option<&GraphRow> {
        self.graph.get(ix)
    }

    /// コミット `oid` を指すブランチ・タグ。
    pub fn refs_at<'a>(&'a self, oid: &str) -> impl Iterator<Item = &'a Ref> + 'a {
        self.refs_by_oid
            .get(oid)
            .into_iter()
            .flatten()
            .filter_map(|ix| self.snapshot.refs().get(*ix))
    }
}

pub struct GitState {
    repository: Repository,
    loaded: Arc<Loaded>,
    log_scope: LogScope,
    log_limit: usize,
    /// 読み込みに失敗したときの知らせ。
    load_error: Option<String>,
    loading: Option<Task<()>>,
    /// 読み込み中に頼まれた読み直し。終わったらもう一度読む。
    reload_pending: Option<Reload>,
    /// 実行中の操作の説明。操作は同時に 1 つだけ。
    running: Option<String>,
    /// すべてを読み直した回数。
    full_reloads: u64,
    /// 操作で失われうる変更を残す所。
    local_history: Option<LocalHistory>,
}

impl EventEmitter<Notice> for GitState {}

/// マージされていないので削除しなかったブランチ。受けた側が、強制的に削除するかを確かめる。
impl EventEmitter<UnmergedBranch> for GitState {}

/// 成功した操作。
pub struct Completed(pub Operation);

impl EventEmitter<Completed> for GitState {}

/// 知らせに出す、`git` やフックの出力の行の数の上限。
const FAILURE_LINES: usize = 20;

/// 操作が成功しなかった理由。
enum Failure {
    Git(GitError),
    /// スタッシュを戻したら競合した。スタッシュは残っている。
    StashConflict,
    /// マージなどが、競合して途中で止まった。
    Conflict,
    /// 対話的なリベースが、競合のほかの理由（フックなど）で途中で止まった。
    Stopped(GitError),
    Unmerged(UnmergedBranch),
}

impl GitState {
    pub fn new(repository: Repository, cx: &mut Context<Self>) -> Self {
        let mut state = Self {
            repository,
            loaded: Arc::default(),
            log_scope: LogScope::All,
            log_limit: LOG_PAGE,
            load_error: None,
            loading: None,
            reload_pending: None,
            running: None,
            full_reloads: 0,
            local_history: None,
        };
        state.refresh(cx);
        state
    }

    /// 作業ツリーを変える操作の直前に、コミットしていない変更を `history` に残す。
    pub fn keep_history(&mut self, history: LocalHistory) {
        self.local_history = Some(history);
    }

    pub fn repository(&self) -> &Repository {
        &self.repository
    }

    pub fn loaded(&self) -> &Arc<Loaded> {
        &self.loaded
    }

    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    pub fn running(&self) -> Option<&str> {
        self.running.as_deref()
    }

    /// すべてを読み直すたびに増える番号。[`Loaded`] に入らないもの（スタッシュなど）を、ファイルの
    /// 変更のたびでなく、ブランチなどが変わりうるときにだけ読み直すのに使う。
    pub fn full_reloads(&self) -> u64 {
        self.full_reloads
    }

    /// リポジトリを読み直す。読み込み中なら、終わってからもう一度読む。
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.reload(Reload::All, cx);
    }

    /// ファイルの変更を受けて、影響する範囲だけを読み直す。
    pub fn files_changed(&mut self, changes: &FileChanges, cx: &mut Context<Self>) {
        let reload = if changes.needs_rescan() {
            Some(Reload::All)
        } else {
            let status = self.loaded.tree_status();
            changes
                .paths()
                .iter()
                .filter_map(|path| self.repository.reload_for(path, status))
                .max()
        };
        if let Some(reload) = reload {
            self.reload(reload, cx);
        }
    }

    fn reload(&mut self, reload: Reload, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            self.reload_pending = self.reload_pending.max(Some(reload));
            return;
        }
        let repository = self.repository.clone();
        let scope = self.log_scope.clone();
        let limit = self.log_limit;
        let current = self.loaded.clone();
        self.loading = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    match reload {
                        Reload::All => repository.snapshot_of(&scope, limit).map(Loaded::new),
                        Reload::Changes => repository
                            .changes()
                            .map(|changes| current.with_changes(changes)),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.loading = None;
                match result {
                    Ok(loaded) => {
                        // 絞っていたブランチがなくなっていた。読み込み中に範囲を変えていれば、
                        // この後に読み直すので触らない。
                        if this.reload_pending != Some(Reload::All) {
                            this.log_scope = loaded.snapshot.scope().clone();
                        }
                        this.loaded = Arc::new(loaded);
                        this.full_reloads += u64::from(reload == Reload::All);
                        this.load_error = None;
                    }
                    Err(error) => this.load_error = Some(error.to_string()),
                }
                if let Some(reload) = this.reload_pending.take() {
                    this.reload(reload, cx);
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// ログに並べる範囲。読み込み中は、読み終えた後の範囲。
    pub fn log_scope(&self) -> &LogScope {
        &self.log_scope
    }

    /// ログに並べる範囲を変えて、先頭から読み直す。
    pub fn set_log_scope(&mut self, scope: LogScope, cx: &mut Context<Self>) {
        if self.log_scope == scope {
            return;
        }
        self.log_scope = scope;
        self.log_limit = LOG_PAGE;
        self.refresh(cx);
    }

    /// ログの続きを、さらに `count` 件読む。
    pub fn load_more(&mut self, count: usize, cx: &mut Context<Self>) {
        self.log_limit += count;
        self.refresh(cx);
    }

    /// 操作を実行し、終わったら結果を知らせて読み直す。ほかの操作の実行中は何もしない。
    pub fn run(&mut self, operation: Operation, cx: &mut Context<Self>) {
        self.run_then(operation, None, cx);
    }

    /// `operation` を実行し、成功したときだけ、続けて `next` を実行する。
    pub fn run_then(
        &mut self,
        operation: Operation,
        next: Option<Operation>,
        cx: &mut Context<Self>,
    ) {
        if self.running.is_some() {
            return;
        }
        self.running = Some(operation.progress_label());
        let repository = self.repository.clone();
        let shutdown = shutdown::of(cx);
        let history = self.local_history.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn({
                    let operation = operation.clone();
                    async move {
                        let restores_stash = matches!(
                            operation,
                            Operation::StashApply { .. } | Operation::StashPop { .. }
                        );
                        let may_conflict = operation.may_conflict();
                        let has_conflicts = || {
                            repository
                                .changes()
                                .is_ok_and(|changes| changes.has_conflicts())
                        };
                        let conflicted_before = may_conflict && has_conflicts();
                        let starts_rebase = matches!(operation, Operation::InteractiveRebase(_))
                            && repository.ongoing().is_none();
                        keep_changes(history.as_ref(), &repository, &operation, &shutdown);
                        repository.perform(&operation, &shutdown).map_err(|error| {
                            if may_conflict && !conflicted_before && has_conflicts() {
                                return if restores_stash {
                                    Failure::StashConflict
                                } else {
                                    Failure::Conflict
                                };
                            }
                            if starts_rebase && repository.ongoing().is_some() {
                                return Failure::Stopped(error);
                            }
                            let unmerged = match &operation {
                                Operation::DeleteBranch { name, force: false } => {
                                    repository.unmerged_branch(name)
                                }
                                _ => None,
                            };
                            unmerged.map_or(Failure::Git(error), Failure::Unmerged)
                        })?;
                        // コミットを直すために止まるなどで、続けても終わっていないことがある。
                        Ok(matches!(operation, Operation::Continue(_))
                            && repository.ongoing().is_some())
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.running = None;
                match result {
                    Ok(is_unfinished) => {
                        if let Some(label) = operation.success_label().filter(|_| !is_unfinished) {
                            cx.emit(Notice::success(label));
                        }
                        cx.emit(Completed(operation));
                        if let Some(next) = next {
                            // 読み直すのは、続きも終わってから。
                            this.run(next, cx);
                            return;
                        }
                    }
                    Err(Failure::Unmerged(branch)) => cx.emit(branch),
                    Err(Failure::StashConflict) => cx.emit(
                        Notice::warning(tr!(
                            "スタッシュは消さずに残しています。競合を解決してから、要らなければ削除してください。",
                            "The stash has been kept. Resolve the conflicts, then delete it if you no longer need it.",
                            "스태시는 삭제하지 않고 남겨 두었습니다. 충돌을 해결한 뒤 필요 없으면 삭제하세요."
                        ))
                        .title(tr!(
                            "スタッシュを戻したら競合しました",
                            "Restoring the stash caused conflicts",
                            "스태시를 복원하는 중 충돌이 발생했습니다"
                        )),
                    ),
                    Err(Failure::Conflict) => cx.emit(
                        Notice::warning(tr!(
                            "競合しているファイルを解決してから、続けてください。中止して、始める前に戻すこともできます。",
                            "Resolve the conflicting files, then continue. You can also abort to return to the state before it.",
                            "충돌하는 파일을 해결한 뒤 계속하세요. 중단하고 시작 전 상태로 되돌릴 수도 있습니다."
                        ))
                        .title(tr!(
                            "競合したので、途中で止まりました",
                            "Stopped because of conflicts",
                            "충돌이 발생하여 도중에 멈췄습니다"
                        )),
                    ),
                    Err(Failure::Stopped(error)) => cx.emit(stopped_notice(&error)),
                    Err(Failure::Git(error)) => {
                        let message = last_lines(&error.to_string(), FAILURE_LINES);
                        cx.emit(Notice::error(message).title(operation.failure_label()));
                    }
                }
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// `paths`（とディレクトリか）を無視するよう、リポジトリの最上位の `.gitignore` に書き足す。
    pub fn ignore(&mut self, paths: Vec<(String, bool)>, cx: &mut Context<Self>) {
        let repository = self.repository.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    paths
                        .iter()
                        .try_for_each(|(path, is_dir)| repository.ignore(path, *is_dir))
                })
                .await;
            this.update(cx, |this, cx| {
                if let Err(error) = result {
                    cx.emit(Notice::error(error.to_string()).title(tr!(
                        ".gitignore に書き足せませんでした",
                        "Couldn't add to .gitignore",
                        ".gitignore에 추가할 수 없습니다"
                    )));
                }
                this.reload(Reload::Changes, cx);
            })
            .ok();
        })
        .detach();
    }

    /// コミット `oid` の詳細をバックグラウンドで読む。
    pub fn commit_details(
        &self,
        oid: String,
        cx: &mut Context<Self>,
    ) -> Task<crate::git::Result<CommitDetails>> {
        let repository = self.repository.clone();
        cx.background_spawn(async move { repository.commit_details(&oid) })
    }

    /// コミット `base` から分かれた後に `head` までで変わったものを、バックグラウンドで読む。
    pub fn branch_difference(
        &self,
        base: String,
        head: String,
        cx: &App,
    ) -> Task<crate::git::Result<BranchDifference>> {
        let repository = self.repository.clone();
        cx.background_spawn(async move { repository.branch_difference(&base, &head) })
    }

    /// 競合しているファイル `path` をバックグラウンドで読む。
    pub fn conflict(&self, path: String, cx: &App) -> Task<crate::git::Result<Option<Conflict>>> {
        let repository = self.repository.clone();
        cx.background_spawn(async move { repository.conflict(&path) })
    }

    /// コミット `oid` から HEAD までを、書き換えるためにバックグラウンドで読む。
    pub fn rebase_range(&self, oid: String, cx: &App) -> Task<crate::git::Result<RebaseRange>> {
        let repository = self.repository.clone();
        cx.background_spawn(async move { repository.rebase_range(&oid) })
    }

    /// スタッシュの一覧をバックグラウンドで読む。
    pub fn stashes(&self, cx: &mut Context<Self>) -> Task<crate::git::Result<Vec<Stash>>> {
        let repository = self.repository.clone();
        cx.background_spawn(async move { repository.stashes() })
    }

    /// `stash` に入っているファイルをバックグラウンドで読む。
    pub fn stash_files(
        &self,
        stash: Stash,
        cx: &mut Context<Self>,
    ) -> Task<crate::git::Result<StashFiles>> {
        let repository = self.repository.clone();
        cx.background_spawn(async move { repository.stash_files(&stash) })
    }

    /// 直そうとするコミット `oid` のメッセージと、プッシュ済みかをバックグラウンドで読む。
    pub fn amend_target(
        &self,
        oid: String,
        cx: &mut Context<Self>,
    ) -> Task<crate::git::Result<(String, bool)>> {
        let repository = self.repository.clone();
        cx.background_spawn(async move {
            let details = repository.commit_details(&oid)?;
            Ok((details.message().to_owned(), repository.is_published(&oid)))
        })
    }

    /// `target` の履歴を、新しい方から `limit` 件、バックグラウンドで読む。
    pub fn path_history(
        &self,
        target: HistoryTarget,
        limit: usize,
        cx: &mut Context<Self>,
    ) -> Task<crate::git::Result<PathHistory>> {
        let repository = self.repository.clone();
        cx.background_spawn(async move { repository.path_history(&target, limit) })
    }

    /// `path` の各行を最後に変えたコミットを、バックグラウンドで読む。
    pub fn blame(&self, path: String, cx: &mut Context<Self>) -> Task<crate::git::Result<Blame>> {
        let repository = self.repository.clone();
        cx.background_spawn(async move { repository.blame(&path) })
    }

    /// コミット `oid` のファイル `path` のテキストを、バックグラウンドで読む。読めなければ `None`。
    pub fn text_at(
        &self,
        oid: String,
        path: String,
        limit: usize,
        cx: &App,
    ) -> Task<Option<String>> {
        let repository = self.repository.clone();
        cx.background_spawn(async move { repository.text_at(&oid, &path, limit) })
    }

    /// 作業ツリーの一覧をバックグラウンドで読む。
    pub fn worktrees(&self, cx: &mut Context<Self>) -> Task<crate::git::Result<Vec<Worktree>>> {
        let repository = self.repository.clone();
        cx.background_spawn(async move { repository.worktrees() })
    }

    /// `comparison` のパッチをバックグラウンドで読む。
    pub fn patch(
        &self,
        comparison: Comparison,
        cx: &mut Context<Self>,
    ) -> Task<crate::git::Result<String>> {
        let repository = self.repository.clone();
        cx.background_spawn(async move { repository.patch(&comparison) })
    }
}

/// `operation` で失われうるコミットしていない変更を、`history` に残す。
fn keep_changes(
    history: Option<&LocalHistory>,
    repository: &Repository,
    operation: &Operation,
    shutdown: &shutdown::Shutdown,
) {
    if let Some(history) = history {
        let _writing = shutdown.hold();
        history.before_git(repository, operation);
    }
}

/// 対話的なリベースが、競合のほかの理由で途中で止まった知らせ。
fn stopped_notice(error: &GitError) -> Notice {
    Notice::warning(last_lines(&error.to_string(), FAILURE_LINES)).title(tr!(
        "リベースが途中で止まりました。原因を直して続けるか、中止してください",
        "The rebase stopped partway. Fix the cause and continue, or abort",
        "리베이스가 도중에 멈췄습니다. 원인을 해결하고 계속하거나 중단하세요"
    ))
}

/// `text` の最後の `limit` 行。フックの失敗の理由は、長い出力の終わりに出る。
fn last_lines(text: &str, limit: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    match lines.len().checked_sub(limit) {
        None | Some(0) => text.to_owned(),
        Some(start) => format!("…\n{}", lines[start..].join("\n")),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::{AppContext as _, Entity, TestAppContext};

    use super::{GitState, last_lines};
    use crate::file_watcher::FileChanges;
    use crate::git::test_repo::{commit, git, init};
    use crate::git::{Head, LogScope, Operation, RefKind, Repository, Stage, UnmergedBranch};
    use crate::notifications::record_notices;

    fn open(cx: &mut TestAppContext, dir: &std::path::Path) -> Entity<GitState> {
        let repository = Repository::discover(dir).unwrap();
        let state = cx.new(|cx| GitState::new(repository, cx));
        cx.run_until_parked();
        state
    }

    #[gpui_kit::test]
    fn loads_the_log_with_its_graph(cx: &mut TestAppContext) {
        let dir = init();
        commit(dir.path(), "a.txt", "Second");
        let state = open(cx, dir.path());

        cx.update(|cx| {
            let state = state.read(cx);
            assert!(!state.is_loading());
            let loaded = state.loaded();
            assert_eq!(loaded.snapshot().commits().len(), 2);
            assert!(loaded.graph_row(1).is_some());
            let head = loaded.snapshot().commits()[0].oid().to_owned();
            let names: Vec<_> = loaded.refs_at(&head).map(|r| r.name().to_owned()).collect();
            assert_eq!(names, ["main"]);
        });
    }

    #[gpui_kit::test]
    fn running_an_operation_reports_and_reloads(cx: &mut TestAppContext) {
        let dir = init();
        let state = open(cx, dir.path());
        let notices = record_notices(&state, cx);

        state.update(cx, |state, cx| {
            state.run(
                Operation::CreateBranch {
                    name: "topic".into(),
                    start: "main".into(),
                    checkout: true,
                },
                cx,
            );
            assert!(state.running().is_some());
        });
        cx.run_until_parked();
        state.update(cx, |state, cx| {
            state.run(
                Operation::Checkout {
                    branch: "missing".into(),
                },
                cx,
            );
        });
        cx.run_until_parked();

        let notices = notices.borrow();
        let [created, failed] = notices.as_slice() else {
            panic!("{notices:?}");
        };
        assert_eq!(created, "ブランチ topic を作りました");
        assert!(
            failed.starts_with("missing をチェックアウトできませんでした: "),
            "{failed}"
        );
        cx.update(|cx| {
            let state = state.read(cx);
            assert!(state.running().is_none());
            assert!(matches!(
                state.loaded().snapshot().head(),
                Head::Branch { name, .. } if name == "topic"
            ));
        });
    }

    #[gpui_kit::test]
    fn deleting_an_unmerged_branch_asks_instead_of_reporting_an_error(cx: &mut TestAppContext) {
        let dir = init();
        git(dir.path(), &["switch", "-q", "-c", "topic"]);
        commit(dir.path(), "a.txt", "On topic");
        git(dir.path(), &["switch", "-q", "main"]);
        let state = open(cx, dir.path());
        let notices = record_notices(&state, cx);
        let asked = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let asked = asked.clone();
            cx.subscribe(&state, move |_, branch: &UnmergedBranch, _| {
                asked.borrow_mut().push(branch.clone());
            })
            .detach();
        });
        let delete = |cx: &mut TestAppContext, name: &str, force| {
            let name = name.to_owned();
            state.update(cx, |state, cx| {
                state.run(Operation::DeleteBranch { name, force }, cx);
            });
            cx.run_until_parked();
        };

        delete(cx, "topic", false);
        let expected = UnmergedBranch {
            name: "topic".into(),
            lost_commits: 1,
        };
        assert_eq!(*asked.borrow(), [expected]);
        assert!(notices.borrow().is_empty(), "{notices:?}");
        cx.read(|cx| assert!(state.read(cx).running().is_none()));

        delete(cx, "topic", true);
        assert_eq!(*notices.borrow(), ["topic を削除しました"]);

        // ほかの理由の失敗は、そのまま知らせる。
        delete(cx, "main", false);
        assert_eq!(asked.borrow().len(), 1);
        assert_eq!(notices.borrow().len(), 2);
    }

    /// `files_changed` を呼び、読み直しを始めたかを返して、終わらせる。
    fn change(cx: &mut TestAppContext, state: &Entity<GitState>, path: &std::path::Path) -> bool {
        let changes = FileChanges::of([path.to_path_buf()]);
        let reading = state.update(cx, |state, cx| {
            state.files_changed(&changes, cx);
            state.is_loading()
        });
        cx.run_until_parked();
        reading
    }

    #[gpui_kit::test]
    fn changed_files_update_the_status_but_ignored_ones_read_nothing(cx: &mut TestAppContext) {
        let dir = init();
        std::fs::write(dir.path().join(".gitignore"), "*.log\n").unwrap();
        std::fs::write(dir.path().join("a.log"), "").unwrap();
        let state = open(cx, dir.path());
        let stage_of = |cx: &mut TestAppContext, path: &str| {
            cx.read(|cx| {
                let status = state.read(cx).loaded().tree_status().get(path);
                status.map(crate::git::PathStatus::stage)
            })
        };
        assert_eq!(stage_of(cx, "README.md"), None);

        assert!(!change(cx, &state, &dir.path().join("a.log")));

        std::fs::write(dir.path().join("README.md"), "changed\n").unwrap();
        assert!(change(cx, &state, &dir.path().join("README.md")));
        assert_eq!(stage_of(cx, "README.md"), Some(Stage::Unstaged));

        crate::git::test_repo::git(dir.path(), &["add", "README.md"]);
        assert!(change(cx, &state, &dir.path().join(".git/index")));
        assert_eq!(stage_of(cx, "README.md"), Some(Stage::Staged));
        cx.read(|cx| assert_eq!(state.read(cx).loaded().snapshot().commits().len(), 1));
    }

    #[gpui_kit::test]
    fn ignoring_several_paths_ignores_all_of_them(cx: &mut TestAppContext) {
        let dir = init();
        std::fs::write(dir.path().join("a.log"), "").unwrap();
        std::fs::create_dir(dir.path().join("out")).unwrap();
        std::fs::write(dir.path().join("out/b.txt"), "").unwrap();
        std::fs::write(dir.path().join("keep.txt"), "").unwrap();
        let state = open(cx, dir.path());

        state.update(cx, |state, cx| {
            state.ignore(vec![("a.log".into(), false), ("out".into(), true)], cx);
        });
        cx.run_until_parked();

        cx.read(|cx| {
            let status = state.read(cx).loaded().tree_status();
            let stage_of = |path| status.get(path).map(crate::git::PathStatus::stage);
            assert_eq!(stage_of("a.log"), Some(Stage::Ignored));
            assert_eq!(stage_of("out/b.txt"), Some(Stage::Ignored));
            assert_eq!(stage_of("keep.txt"), Some(Stage::Untracked));
        });
    }

    #[test]
    fn a_long_failure_keeps_its_last_lines() {
        assert_eq!(last_lines("a\nb", 2), "a\nb");
        assert_eq!(last_lines("a\nb\nc", 2), "…\nb\nc");
    }

    #[gpui_kit::test]
    fn a_conflict_while_popping_is_told_and_keeps_the_stash(cx: &mut TestAppContext) {
        let dir = init();
        std::fs::write(dir.path().join("README.md"), "stashed\n").unwrap();
        git(dir.path(), &["stash", "push", "-q"]);
        commit(dir.path(), "README.md", "Conflicting");
        let state = open(cx, dir.path());
        let notices = record_notices(&state, cx);
        let oid = git(dir.path(), &["rev-parse", "stash@{0}"])
            .trim()
            .to_owned();

        state.update(cx, |state, cx| state.run(Operation::StashPop { oid }, cx));
        cx.run_until_parked();

        let notices = notices.borrow();
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].starts_with("スタッシュを戻したら競合しました: "));
        assert_eq!(git(dir.path(), &["stash", "list"]).lines().count(), 1);
        cx.read(|cx| {
            let changes = state.read(cx).loaded().snapshot().changes().clone();
            assert!(changes.has_conflicts());
        });
    }

    fn subjects(cx: &mut TestAppContext, state: &Entity<GitState>) -> Vec<String> {
        cx.read(|cx| {
            let commits = state.read(cx).loaded().snapshot().commits();
            commits
                .iter()
                .map(|commit| commit.subject().to_owned())
                .collect()
        })
    }

    #[gpui_kit::test]
    fn setting_the_log_scope_reads_the_log_again_and_a_removed_branch_returns_to_all(
        cx: &mut TestAppContext,
    ) {
        let dir = init();
        git(dir.path(), &["switch", "-q", "-c", "topic"]);
        commit(dir.path(), "a.txt", "On topic");
        git(dir.path(), &["switch", "-q", "main"]);
        let state = open(cx, dir.path());
        assert_eq!(subjects(cx, &state), ["On topic", "Initial commit"]);

        state.update(cx, |state, cx| state.set_log_scope(LogScope::Head, cx));
        cx.run_until_parked();
        assert_eq!(subjects(cx, &state), ["Initial commit"]);

        let topic = LogScope::Ref {
            kind: RefKind::LocalBranch,
            name: "topic".into(),
        };
        state.update(cx, |state, cx| state.set_log_scope(topic.clone(), cx));
        // 読み込み中も、選んだ範囲を答える。
        cx.read(|cx| assert_eq!(state.read(cx).log_scope(), &topic));
        cx.run_until_parked();
        assert_eq!(subjects(cx, &state), ["On topic", "Initial commit"]);

        git(dir.path(), &["branch", "-q", "-D", "topic"]);
        state.update(cx, GitState::refresh);
        cx.run_until_parked();

        cx.read(|cx| assert_eq!(state.read(cx).log_scope(), &LogScope::All));
        assert_eq!(subjects(cx, &state), ["Initial commit"]);
    }
}
