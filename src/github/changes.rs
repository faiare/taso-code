//! プルリクエストの変更のタブ。左に変更したファイル、右に選んだファイルの差分とコメントを出す。
//!
//! 差分は、選んだファイルのものだけを解析して描く。版を確かめたファイルだけを見せ、コメントとレビューには、
//! 必ず見ている版を付けて送る。

mod api;
mod patch;
mod review;
#[cfg(test)]
mod tests;
mod tree;
mod view;

use std::collections::{HashMap, HashSet};

use gpui_kit::component::diff::{DiffMode, DiffSide, DiffState};
use gpui_kit::component::input::TextareaState;
use gpui_kit::{
    App, AppContext as _, AsyncWindowContext, Context, Entity, FocusHandle, Focusable,
    ScrollStrategy, SharedString, Subscription, Task, UniformListScrollHandle, WeakEntity, Window,
};
use serde_json::Value;

use self::api::{
    ChangedFile, FILES_PER_PAGE, FilesPage, MAX_FILES, Overview, PendingReview, Thread,
    ThreadsPage, Verdict,
};
use self::review::{Draft, review_body_label};
use self::tree::Row;
use super::body::{Body, BodyEvent};
use super::client::{self, Failure, Request};
use super::{Github, GithubEvent, ItemId, Refresh};
use crate::git_log::{Activate, SelectNext, SelectPrevious};
use crate::localization::{self, tr, tr_format};
use crate::trust::Trust;

/// 変更したファイルの一覧のキーの文脈。
pub const LIST: &str = "GitHubChanges";

/// 読んでいる間に版が変わったときに、読み直す回数の上限（初めの 1 回を含む）。
const LOAD_ATTEMPTS: usize = 3;

#[expect(clippy::struct_excessive_bools, reason = "互いに関わりのない状態")]
pub struct ChangesPage {
    id: ItemId,
    github: Entity<Github>,
    overview: Option<Overview>,
    /// 変更したファイル。続けて、この版の変更にはなく、コメントだけがあるファイル。
    files: Vec<ChangedFile>,
    /// `files` に続きがないか。初めて読んでいる間は、読めた分だけが入る。
    is_whole: bool,
    threads: Vec<Thread>,
    /// GitHub にためてある、自分のレビュー。
    pending: Option<PendingReview>,
    /// 見ている版より新しい版がある。
    is_behind: bool,
    /// コメントを読み直す。見せているときに行う。
    is_stale: bool,
    load: Option<Task<()>>,
    failure: Option<Failure>,

    rows: Vec<Row>,
    collapsed: HashSet<SharedString>,
    /// 選んでいる行のパス。
    selected: Option<SharedString>,
    /// ファイルごとの、スレッドと書きかけのコメントの数。
    comment_counts: HashMap<SharedString, usize>,
    scroll_handle: UniformListScrollHandle,
    shown: Option<Shown>,

    /// 出したコメントの本文。コメントの ID ごとに、元の文とあわせて持つ。
    bodies: HashMap<SharedString, (SharedString, Entity<Body>)>,
    /// 開いている、解決済みのスレッド。
    opened_threads: HashSet<SharedString>,
    /// この版の行にないスレッドの、見せているページ（0 から）。閉じていれば `None`。
    loose_page: Option<usize>,

    drafts: Vec<Draft>,
    next_draft: u64,
    is_review_open: bool,
    review_body: Entity<TextareaState>,
    verdict: Verdict,
    is_sending: bool,

    focus_handle: FocusHandle,
    _github_events: Subscription,
}

/// 右に出しているファイル。
struct Shown {
    file: ChangedFile,
    /// 並びを変える文字か見えない文字のある行。
    hidden_lines: Vec<(DiffSide, usize)>,
    content: Content,
    _parse: Option<Task<()>>,
}

enum Content {
    Parsing,
    Diff(Entity<DiffState>),
    Failed(SharedString),
}

impl ChangesPage {
    pub fn new(
        id: ItemId,
        github: Entity<Github>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let github_events = cx.subscribe(&github, |this, _, event: &GithubEvent, cx| {
            if matches!(event, GithubEvent::Changed(id) if *id == this.id) {
                this.is_stale = true;
                cx.notify();
            }
        });
        let review_body = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx);
            localization::set_placeholder(&mut input, review_body_label, window, cx);
            input
        });
        let mut this = Self {
            id,
            github,
            overview: None,
            files: Vec::new(),
            is_whole: false,
            threads: Vec::new(),
            pending: None,
            is_behind: false,
            is_stale: false,
            load: None,
            failure: None,
            rows: Vec::new(),
            collapsed: HashSet::new(),
            selected: None,
            comment_counts: HashMap::new(),
            scroll_handle: UniformListScrollHandle::new(),
            shown: None,
            bodies: HashMap::new(),
            opened_threads: HashSet::new(),
            loose_page: None,
            drafts: Vec::new(),
            next_draft: 0,
            is_review_open: false,
            review_body,
            verdict: Verdict::Comment,
            is_sending: false,
            focus_handle: cx.focus_handle(),
            _github_events: github_events,
        };
        this.reload(window, cx);
        this
    }

    /// タブに出す名前。
    pub fn title(&self) -> SharedString {
        let number = self.id.number;
        tr_format!(
            "#{number} の変更",
            "Changes in #{number}",
            "#{number}의 변경 사항"
        )
        .into()
    }

    /// 利用者の求めで、すべてを読み直す。読んでいる間は、`gh` を重ねて動かさないよう何もしない。
    fn refresh(&mut self, _: &Refresh, window: &mut Window, cx: &mut Context<Self>) {
        if self.load.is_none() {
            self.reload(window, cx);
        }
    }

    /// すべてを読み直し、いちばん新しい版を見せる。書きかけのコメントは残す。
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 送っている間に読むと、送る前の状態で上書きしうる。
        if self.is_sending {
            return;
        }
        let id = self.id.clone();
        let trust = self.github.read(cx).trust().clone();
        let is_first = self.overview.is_none();
        self.failure = None;
        self.is_stale = false;
        self.load = Some(cx.spawn_in(window, async move |this, cx| {
            let result = read_all(&this, &id, is_first, &trust, cx).await;
            this.update(cx, |this, cx| this.loaded(result, cx)).ok();
        }));
        cx.notify();
    }

    /// コメントだけを読み直す。見ている版は変えない。
    fn reload_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overview.is_none() {
            self.reload(window, cx);
            return;
        }
        let id = self.id.clone();
        let trust = self.github.read(cx).trust().clone();
        self.failure = None;
        self.load = Some(cx.spawn_in(window, async move |this, cx| {
            let result = async {
                let first = api::read_threads(ask(api::threads(&id, None), &trust, cx).await?)?;
                let threads = read_threads(&id, first, &trust, cx).await?;
                show_threads(&this, &threads, cx);
                Ok(())
            }
            .await;
            this.update(cx, |this, cx| this.loaded(result, cx)).ok();
        }));
    }

    fn loaded(&mut self, result: client::Result<()>, cx: &mut Context<Self>) {
        self.load = None;
        self.failure = result.err();
        cx.notify();
    }

    /// 一覧の行と、コメントの数を作り直す。出しているファイルの中身が変わっていれば、読み直す。
    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.comment_counts.clear();
        let paths = self
            .threads
            .iter()
            .map(|thread| &thread.path)
            .chain(self.drafts.iter().map(|draft| draft.target.path()));
        for path in paths {
            *self.comment_counts.entry(path.clone()).or_default() += 1;
        }
        self.files.retain(|file| file.kind.is_some());
        let known: HashSet<&SharedString> = self.files.iter().map(|file| &file.path).collect();
        let absent: Vec<ChangedFile> = self
            .comment_counts
            .keys()
            // まだ読んでいないだけのファイルを、変更にないものとして出さない。
            .filter(|path| self.is_whole && !known.contains(path))
            .map(|path| ChangedFile {
                path: path.clone(),
                old_path: None,
                kind: None,
                additions: 0,
                deletions: 0,
                patch: None,
            })
            .collect();
        self.files.extend(absent);
        self.rows = tree::rows(&self.files, &self.collapsed);

        let shown = self.shown.as_ref().map(|shown| shown.file.path.clone());
        let file = shown
            .and_then(|path| self.file(&path))
            .or_else(|| {
                self.rows.iter().find_map(|row| match row {
                    Row::File { ix, .. } => self.files.get(*ix),
                    Row::Directory { .. } => None,
                })
            })
            .cloned();
        match file {
            Some(file) if self.shown.as_ref().is_none_or(|shown| shown.file != file) => {
                if self.selected.is_none() || self.selected_row().is_none() {
                    self.selected = Some(file.path.clone());
                }
                self.show(file, window, cx);
            }
            Some(_) => {}
            None => self.shown = None,
        }
        cx.notify();
    }

    /// コメントの本文。中のリンクで、ほかの issue・プルリクエストを開ける。
    fn new_body(&self, markdown: &str, cx: &mut Context<Self>) -> Entity<Body> {
        let trust = self.github.read(cx).trust().clone();
        let body = cx.new(|cx| Body::new(markdown, self.id.repository.clone(), trust, cx));
        cx.subscribe(&body, |this, _, event: &BodyEvent, cx| {
            let BodyEvent::Open(id) = event;
            let id = id.clone();
            this.github
                .update(cx, |_, cx| cx.emit(GithubEvent::Open(id)));
        })
        .detach();
        body
    }

    fn file(&self, path: &str) -> Option<&ChangedFile> {
        self.files.iter().find(|file| file.path.as_ref() == path)
    }

    /// `file` を右に出す。
    fn show(&mut self, file: ChangedFile, window: &mut Window, cx: &mut Context<Self>) {
        // 差分の中にあったフォーカスを、消える欄に残さない。
        if self.focus_handle.contains_focused(window, cx) {
            self.focus_handle.focus(window, cx);
        }
        self.bodies.clear();
        self.loose_page = None;
        let parsed = {
            let file = file.clone();
            cx.background_spawn(async move { (patch::parse(&file), patch::hidden_lines(&file)) })
        };
        let parse = cx.spawn(async move |this, cx| {
            let (parsed, hidden_lines) = parsed.await;
            this.update(cx, |this, cx| {
                let content = match parsed {
                    Ok(file) => Content::Diff(cx.new(|cx| {
                        // コメントを読みやすい幅で出せるよう、1 列に並べる。
                        DiffState::new([file], cx)
                            .with_mode(DiffMode::Unified)
                            .with_context_lines(None)
                    })),
                    Err(error) => Content::Failed(error.into()),
                };
                if let Some(shown) = &mut this.shown {
                    shown.content = content;
                    shown.hidden_lines = hidden_lines;
                }
                cx.notify();
            })
            .ok();
        });
        self.shown = Some(Shown {
            file,
            hidden_lines: Vec::new(),
            content: Content::Parsing,
            _parse: Some(parse),
        });
        cx.notify();
    }

    fn selected_row(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.rows.iter().position(|row| row.path() == selected)
    }

    /// `row` 行目を選ぶ。ファイルなら右に出す。
    fn select(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selected) = self.rows.get(row) else {
            return;
        };
        self.selected = Some(selected.path().clone());
        self.scroll_handle
            .scroll_to_item(row, ScrollStrategy::Nearest);
        if let Row::File { ix, .. } = selected
            && let Some(file) = self.files.get(*ix).cloned()
            && self.shown.as_ref().is_none_or(|shown| shown.file != file)
        {
            self.show(file, window, cx);
        }
        cx.notify();
    }

    fn toggle_directory(&mut self, path: &SharedString, cx: &mut Context<Self>) {
        if !self.collapsed.remove(path) {
            self.collapsed.insert(path.clone());
        }
        self.rows = tree::rows(&self.files, &self.collapsed);
        cx.notify();
    }

    fn select_previous(&mut self, _: &SelectPrevious, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_handle.is_focused(window) {
            cx.propagate();
            return;
        }
        let row = self.selected_row().unwrap_or(self.rows.len());
        if let Some(row) = row.checked_sub(1) {
            self.select(row, window, cx);
        }
    }

    fn select_next(&mut self, _: &SelectNext, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_handle.is_focused(window) {
            cx.propagate();
            return;
        }
        self.select(self.selected_row().map_or(0, |row| row + 1), window, cx);
    }

    /// 選んでいるディレクトリを開閉するか、差分にフォーカスを移す。
    fn activate(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        // 入力欄やボタンで打った Enter は、そちらに任せる。
        if !self.focus_handle.is_focused(window) {
            cx.propagate();
            return;
        }
        match self.selected_row().map(|row| self.rows[row].clone()) {
            Some(Row::Directory { path, .. }) => self.toggle_directory(&path, cx),
            Some(Row::File { .. }) => {
                if let Some(Shown {
                    content: Content::Diff(diff),
                    ..
                }) = &self.shown
                {
                    diff.focus_handle(cx).focus(window, cx);
                }
            }
            None => {}
        }
    }
}

/// `request` を送る。タブを閉じても、送ったものは止めない。
async fn ask(
    request: Request,
    trust: &Trust,
    cx: &mut AsyncWindowContext,
) -> client::Result<Value> {
    let Ok(answer) = cx.update(|_, cx| client::send(request, trust, cx)) else {
        // ウィンドウが閉じているので、どこにも出ない。
        return Err(Failure::Other(String::new()));
    };
    answer.await
}

/// ファイルとコメントを並行して読む。初めてなら、読めた分から見せる。
///
/// 読んでいる間にプッシュされると、ファイルは新しい版のものになる。行コメントが違う行に付かないよう、
/// 版を確かめられたファイルだけを見せる。
async fn read_all(
    this: &WeakEntity<ChangesPage>,
    id: &ItemId,
    is_first: bool,
    trust: &Trust,
    cx: &mut AsyncWindowContext,
) -> client::Result<()> {
    for _ in 0..LOAD_ATTEMPTS {
        let mut other = cx.clone();
        let (start, files) = futures::join!(
            ask(api::start(id), trust, cx),
            read_page(id, 1, trust, &mut other)
        );
        let (overview, threads) = api::read_start(start?)?;
        let files = files?;
        let shows_early = is_first && files.is_of(&overview.head) == Some(true);
        if shows_early {
            let is_whole = is_last(&files, 0, &overview);
            show_files(this, &overview, files.files.clone(), is_whole, cx);
            show_threads(this, &threads, cx);
        }
        let (files, threads) = futures::join!(
            read_files(this, id, &overview, files, shows_early, trust, cx),
            async {
                let threads = read_threads(id, threads, trust, &mut other).await?;
                if shows_early {
                    show_threads(this, &threads, &mut other);
                }
                Ok(threads)
            }
        );
        if let Some(files) = files? {
            show_files(this, &overview, files, true, cx);
            show_threads(this, &threads?, cx);
            return Ok(());
        }
    }
    Err(Failure::Other(
        tr!(
            "読んでいる間に、新しいコミットが続けて届きました。しばらくしてから読み直してください",
            "New commits kept arriving while loading. Refresh in a moment",
            "불러오는 동안 새로운 커밋이 계속 도착했습니다. 잠시 후 새로 고치십시오"
        )
        .to_owned(),
    ))
}

/// 変更したファイルの `page` ページ目（1 から）。
async fn read_page(
    id: &ItemId,
    page: usize,
    trust: &Trust,
    cx: &mut AsyncWindowContext,
) -> client::Result<FilesPage> {
    let data = ask(api::files(id, page), trust, cx).await?;
    cx.background_spawn(async move { api::read_files(data) })
        .await
}

/// `read` 件の後の `page` で、ファイルが終わるか。
fn is_last(page: &FilesPage, read: usize, overview: &Overview) -> bool {
    page.files.len() < FILES_PER_PAGE
        || read + page.files.len() >= overview.changed_files.min(MAX_FILES)
}

/// `overview` の版の、変更したファイル。途中で違う版になれば `None`。`first` は、`overview` と並行して
/// 読んだ最初のページ。
async fn read_files(
    this: &WeakEntity<ChangesPage>,
    id: &ItemId,
    overview: &Overview,
    first: FilesPage,
    shows_early: bool,
    trust: &Trust,
    cx: &mut AsyncWindowContext,
) -> client::Result<Option<Vec<ChangedFile>>> {
    let mut page = first;
    if page.is_of(&overview.head) != Some(true) {
        // `overview` より先に読まれたかもしれないので、前後で版を照らせるよう、後から読む。
        page = read_page(id, 1, trust, cx).await?;
    }
    let mut files = Vec::new();
    let mut is_known = true;
    for next in 2.. {
        match page.is_of(&overview.head) {
            Some(false) => return Ok(None),
            Some(true) => {}
            None => is_known = false,
        }
        let is_last = is_last(&page, files.len(), overview);
        files.append(&mut page.files);
        if is_last || files.len() >= MAX_FILES {
            break;
        }
        if shows_early && is_known && next > 2 {
            show_files(this, overview, files.clone(), false, cx);
        }
        page = read_page(id, next, trust, cx).await?;
    }
    if !is_known {
        // 消したファイルだけのときなど。読み終えた後も同じ版なら、その版のもの。
        let head = api::read_head(ask(api::head(id), trust, cx).await?)?;
        if head != overview.head {
            return Ok(None);
        }
    }
    Ok(Some(files))
}

/// ファイルを見せる。`is_whole` でなければ、まだ続きがある。
fn show_files(
    this: &WeakEntity<ChangesPage>,
    overview: &Overview,
    files: Vec<ChangedFile>,
    is_whole: bool,
    cx: &mut AsyncWindowContext,
) {
    this.update_in(cx, |this, window, cx| {
        this.overview = Some(overview.clone());
        this.is_behind = false;
        this.files = files;
        this.is_whole = is_whole;
        this.rebuild(window, cx);
    })
    .ok();
}

/// コメントを `page` から最後まで読む。
async fn read_threads(
    id: &ItemId,
    mut page: ThreadsPage,
    trust: &Trust,
    cx: &mut AsyncWindowContext,
) -> client::Result<ThreadsPage> {
    while let Some(after) = page.next.take() {
        let next = api::read_threads(ask(api::threads(id, Some(&after)), trust, cx).await?)?;
        page.threads.extend(next.threads);
        page = ThreadsPage {
            threads: page.threads,
            ..next
        };
    }
    Ok(page)
}

/// コメントと、ためてあるレビューを見せる。
fn show_threads(this: &WeakEntity<ChangesPage>, page: &ThreadsPage, cx: &mut AsyncWindowContext) {
    this.update_in(cx, |this, window, cx| {
        this.threads.clone_from(&page.threads);
        this.pending.clone_from(&page.pending);
        this.is_behind = this
            .overview
            .as_ref()
            .is_some_and(|overview| overview.head != page.head);
        this.rebuild(window, cx);
    })
    .ok();
}

impl Focusable for ChangesPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
