//! コミットのツールウィンドウ。コミットに入れる変更を選び、メッセージを書いてコミットする。
//! もう 1 つのタブに、スタッシュを並べる。
//!
//! コミットに入るのは、いつもステージ済みの変更だけ。一部だけをステージしたファイルの残りは、
//! 利用者がチェックを付けるまで入れない。

mod saved;
mod stash_list;

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Task, Window, actions, div, px,
};

use crate::editor_tabs::EditorTabs;
use crate::git::{
    ChangeKind, ChangedFile, Head, Ongoing, OngoingKind, Operation, Revisions, WorkingChanges,
};
use crate::git_log::change_list::{ChangeList, ChangeListEvent, Section, SectionKind};
use crate::git_log::change_rows::ChangeLayout;
use crate::git_menus;
use crate::git_state::{Completed, GitState, Loaded};
use crate::localization::{self, tr};
use crate::notifications::Notice;
pub use saved::CommitPanelStore;
use saved::SavedCommitPanel;
use stash_list::StashList;

actions!(
    commit_panel,
    [
        /// ステージ済みの変更をコミットする。
        Commit
    ]
);

pub const CONTEXT: &str = "CommitPanel";
/// 上下と Enter を一覧に効かせる所。メッセージの欄は含まない。
pub const LIST: &str = "CommitList";

const MESSAGE_HEIGHT: f32 = 112.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Changes,
    Stashes,
}

impl Page {
    const ALL: [Self; 2] = [Self::Changes, Self::Stashes];
}

/// 直しているコミット。
struct Amend {
    oid: String,
    /// 直す前のメッセージ。読み終えるまでは `None` で、欄には書きかけを出しておく。
    original: Option<String>,
    /// リモートのブランチに入っているか。
    published: bool,
    _reading: Task<()>,
}

pub struct CommitPanel {
    focus_handle: FocusHandle,
    root: PathBuf,
    state: Entity<GitState>,
    editor: Entity<EditorTabs>,
    /// 最後に合わせた Git の状態。
    shown: Arc<Loaded>,
    full_reloads: u64,
    page: Page,
    layout: ChangeLayout,
    changes: Entity<ChangeList>,
    stashes: Entity<StashList>,
    message: Entity<TextareaState>,
    /// 新しいコミットの、書きかけのメッセージ。直前のコミットを直している間も残す。
    draft: String,
    amend: Option<Amend>,
    /// マージなどの途中に、`git` の用意したメッセージとして欄に入れたもの。
    offered: Option<String>,
    /// 開いているファイルを保存して、コミットを始めるまでの処理。
    starting: Option<Task<()>>,
    _subscriptions: [Subscription; 5],
}

impl EventEmitter<ChangeListEvent> for CommitPanel {}

impl CommitPanel {
    pub fn new(
        root: PathBuf,
        state: Entity<GitState>,
        editor: Entity<EditorTabs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let saved = CommitPanelStore::get(&root, cx)
            .cloned()
            .unwrap_or_default();
        let layout = saved.layout();
        let changes = cx.new(|cx| ChangeList::new(state.clone(), window, cx).with_checkboxes());
        let stashes = cx.new(|cx| StashList::new(state.clone(), window, cx));
        changes.update(cx, |changes, cx| changes.set_layout(layout, cx));
        stashes.update(cx, |stashes, cx| stashes.set_layout(layout, cx));
        let message = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx).default_value(saved.message());
            localization::set_placeholder(&mut input, message_label, window, cx);
            input
        });
        let subscriptions = [
            cx.observe_in(&state, window, |this, _, window, cx| this.sync(window, cx)),
            cx.subscribe_in(&state, window, Self::completed),
            cx.subscribe(&message, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.message_changed(cx);
                }
            }),
            cx.subscribe(&changes, |_, _, event: &ChangeListEvent, cx| {
                cx.emit(event.clone());
            }),
            cx.subscribe(&stashes, |_, _, event: &ChangeListEvent, cx| {
                cx.emit(event.clone());
            }),
        ];
        let mut this = Self {
            focus_handle: cx.focus_handle(),
            root,
            state,
            editor,
            shown: Arc::default(),
            full_reloads: 0,
            page: Page::Changes,
            layout,
            changes,
            stashes,
            message,
            draft: saved.message().to_owned(),
            amend: None,
            offered: None,
            starting: None,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    /// 変更のタブを出し、メッセージの欄にフォーカスを移す。
    pub fn focus_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show(Page::Changes, cx);
        self.message
            .update(cx, |message, cx| message.focus(window, cx));
    }

    /// 変更のタブを出し、一覧で `targets` の中の変更を選ぶ。チェックは変えない。
    pub fn reveal(&mut self, targets: &[String], window: &mut Window, cx: &mut Context<Self>) {
        self.show(Page::Changes, cx);
        self.changes
            .update(cx, |changes, cx| changes.reveal(targets, window, cx));
    }

    /// 出しているタブの、ファイルの一覧。
    pub fn shown_changes<'a>(&'a self, cx: &'a App) -> &'a Entity<ChangeList> {
        match self.page {
            Page::Changes => &self.changes,
            Page::Stashes => self.stashes.read(cx).files(),
        }
    }

    /// スタッシュのタブを出し、一覧にフォーカスを移す。
    pub fn focus_stashes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show(Page::Stashes, cx);
        self.stashes.focus_handle(cx).focus(window, cx);
    }

    fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.stashes.update(cx, |stashes, cx| {
            stashes.set_active(page == Page::Stashes, cx);
        });
        cx.notify();
    }

    /// 読み直した Git の状態に合わせる。
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let state = self.state.read(cx);
        let (loaded, full_reloads) = (state.loaded().clone(), state.full_reloads());
        if Arc::ptr_eq(&loaded, &self.shown) {
            return;
        }
        self.shown = loaded.clone();
        let reloaded_all = std::mem::replace(&mut self.full_reloads, full_reloads) != full_reloads;
        let snapshot = loaded.snapshot();
        let changes = snapshot.changes();
        self.changes
            .update(cx, |list, cx| list.update_sections(sections(changes), cx));

        let head = snapshot.head().oid();
        if let Some(amend) = &self.amend {
            if head != Some(&*amend.oid) || !self.can_amend() {
                self.leave_amend(window, cx);
            } else if reloaded_all {
                self.reread_published(amend.oid.clone(), cx);
            }
        }
        self.offer_message(changes.ongoing().map(|it| it.message.as_str()), window, cx);
    }

    /// マージなどの途中なら、`git` の用意したメッセージを空の欄に入れる。手を加えないまま
    /// 終わったら、取り除く。
    fn offer_message(&mut self, offer: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if self.offered.as_deref() == offer {
            return;
        }
        let before = std::mem::replace(&mut self.offered, offer.map(str::to_owned));
        if self.draft.is_empty() || before.as_deref() == Some(&*self.draft) {
            self.set_draft(offer.unwrap_or_default().to_owned(), window, cx);
        }
    }

    /// 書きかけのメッセージを替える。直前のコミットを直していなければ、欄にも出す。
    fn set_draft(&mut self, draft: String, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = draft;
        if self.amend.is_none() {
            self.set_text(self.draft.clone(), window, cx);
        }
        self.remember(cx);
    }

    fn set_text(&self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.message
            .update(cx, |message, cx| message.set_value(text, window, cx));
    }

    fn message_changed(&mut self, cx: &mut Context<Self>) {
        let amending = self
            .amend
            .as_ref()
            .is_some_and(|amend| amend.original.is_some());
        if !amending {
            self.draft = self.message.read(cx).value().to_string();
            self.remember(cx);
        }
        cx.notify();
    }

    fn remember(&self, cx: &mut Context<Self>) {
        SavedCommitPanel::new(self.draft.clone(), self.layout).record(self.root.clone(), cx);
    }

    fn set_layout(&mut self, layout: ChangeLayout, cx: &mut Context<Self>) {
        self.layout = layout;
        self.changes
            .update(cx, |changes, cx| changes.set_layout(layout, cx));
        self.stashes
            .update(cx, |stashes, cx| stashes.set_layout(layout, cx));
        self.remember(cx);
        cx.notify();
    }

    /// 直前のコミットを直せるか。マージなどの途中では、`git` が断る。
    fn can_amend(&self) -> bool {
        let snapshot = self.shown.snapshot();
        snapshot.head().oid().is_some()
            && snapshot.changes().ongoing().is_none_or(|it| it.can_amend)
    }

    fn set_amend(&mut self, amend: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !amend {
            self.amend = None;
            self.set_text(self.draft.clone(), window, cx);
            cx.notify();
            return;
        }
        let Some(oid) = self.shown.snapshot().head().oid().map(str::to_owned) else {
            return;
        };
        let target = self
            .state
            .update(cx, |state, cx| state.amend_target(oid.clone(), cx));
        let reading = cx.spawn_in(window, async move |this, cx| {
            let result = target.await;
            this.update_in(cx, |this, window, cx| {
                let Some(amend) = &mut this.amend else {
                    return;
                };
                match result {
                    Ok((message, published)) => {
                        amend.original = Some(message.clone());
                        amend.published = published;
                        this.set_text(message, window, cx);
                    }
                    Err(error) => {
                        this.amend = None;
                        this.report(Notice::error(error.to_string()), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.amend = Some(Amend {
            oid,
            original: None,
            published: false,
            _reading: reading,
        });
        cx.notify();
    }

    /// 直している間にほかの所でプッシュしたかもしれないので、調べ直す。
    fn reread_published(&mut self, oid: String, cx: &mut Context<Self>) {
        if self
            .amend
            .as_ref()
            .is_none_or(|amend| amend.original.is_none())
        {
            return;
        }
        let target = self
            .state
            .update(cx, |state, cx| state.amend_target(oid, cx));
        let reading = cx.spawn(async move |this, cx| {
            let result = target.await;
            this.update(cx, |this, cx| {
                if let (Some(amend), Ok((_, published))) = (&mut this.amend, result) {
                    amend.published = published;
                    cx.notify();
                }
            })
            .ok();
        });
        self.amend = self.amend.take().map(|amend| Amend {
            _reading: reading,
            ..amend
        });
    }

    /// 直すつもりのコミットが HEAD でなくなった。手を加えたメッセージは、書きかけがなければ残す。
    fn leave_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let original = self.amend.take().and_then(|amend| amend.original);
        let text = self.message.read(cx).value().to_string();
        let edited = original.is_some_and(|original| original != text);
        let draft = if edited && self.draft.is_empty() {
            text
        } else {
            self.draft.clone()
        };
        self.set_draft(draft, window, cx);
    }

    fn is_ongoing(&self, kind: OngoingKind) -> bool {
        let ongoing: Option<&Ongoing> = self.shown.snapshot().changes().ongoing();
        ongoing.is_some_and(|ongoing| ongoing.kind == kind)
    }

    /// 今コミットできない理由。
    fn obstacle(&self, push: bool, cx: &App) -> Option<&'static str> {
        let snapshot = self.shown.snapshot();
        let changes = snapshot.changes();
        let amend = self.amend.as_ref();
        if self.state.read(cx).running().is_some() || self.starting.is_some() {
            Some(busy())
        } else if amend.is_some_and(|amend| amend.original.is_none()) {
            Some(tr!(
                "直前のコミットのメッセージを読み込んでいます。",
                "The message of the last commit is still loading.",
                "마지막 커밋의 메시지를 불러오는 중입니다."
            ))
        } else if changes.has_conflicts() {
            Some(tr!(
                "競合を解決し、解決済みとしてステージしてください。",
                "Resolve the conflicts and stage the files as resolved.",
                "충돌을 해결하고 해결됨으로 스테이지하세요."
            ))
        } else if changes.ongoing().is_some_and(|it| !it.can_commit) {
            Some(tr!(
                "リベースの途中です。コミットせずに、ウィンドウの上の「続ける」で進めてください。",
                "A rebase is in progress. Instead of committing, use “Continue” at the top of the window.",
                "리베이스가 진행 중입니다. 커밋하지 말고 창 위쪽의 ‘계속’으로 진행하세요."
            ))
        } else if changes.staged().is_empty()
            && amend.is_none()
            // マージは、違いがなくてもコミットできる。
            && !self.is_ongoing(OngoingKind::Merge)
        {
            Some(tr!(
                "コミットするファイルにチェックを付けてください。",
                "Select the files to commit.",
                "커밋할 파일을 선택하세요."
            ))
        } else if self.message.read(cx).value().trim().is_empty() {
            Some(tr!(
                "コミットメッセージを入れてください。",
                "Enter a commit message.",
                "커밋 메시지를 입력하세요."
            ))
        } else if push && amend.is_some_and(|amend| amend.published) {
            Some(tr!(
                "プッシュ済みのコミットを直すと、通常のプッシュでは送れません。「コミット」だけを行ってください。",
                "An amended commit that was already pushed can't be sent with a normal push. Use “Commit” only.",
                "이미 푸시한 커밋을 수정하면 일반 푸시로 보낼 수 없습니다. ‘커밋’만 실행하세요."
            ))
        } else if push && git_menus::push_after_commit(snapshot).is_none() {
            Some(tr!(
                "プッシュする先がありません。ブランチにいることと、リモートがあることを確かめてください。",
                "There is nowhere to push. Make sure you are on a branch and have a remote.",
                "푸시할 곳이 없습니다. 브랜치에 있는지, 원격이 있는지 확인하세요."
            ))
        } else {
            None
        }
    }

    fn report(&self, notice: Notice, cx: &mut Context<Self>) {
        self.state.update(cx, |_, cx| cx.emit(notice));
    }

    fn commit(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Changes {
            return;
        }
        let operation = Operation::Commit {
            message: self.message.read(cx).value().to_string(),
            amend: self.amend.as_ref().map(|amend| amend.oid.clone()),
        };
        if let Some(reason) = self.obstacle(push, cx) {
            let title = operation.failure_label();
            self.report(Notice::warning(reason).title(title), cx);
            return;
        }
        let next = push
            .then(|| git_menus::push_after_commit(self.shown.snapshot()))
            .flatten();
        let started = save_then_run(&self.editor, &self.state, operation, next, window, cx);
        self.starting = Some(cx.spawn(async move |this, cx| {
            started.await;
            this.update(cx, |this, cx| {
                this.starting = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn completed(
        &mut self,
        _: &Entity<GitState>,
        Completed(operation): &Completed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Operation::Commit { message, amend } = operation else {
            return;
        };
        if amend.is_some() {
            self.amend = None;
            self.set_text(self.draft.clone(), window, cx);
        } else if self.draft == *message {
            // コミットしている間に続きを書いていたら、残す。
            self.set_draft(String::new(), window, cx);
        }
        cx.notify();
    }

    /// タブと、右に並べるボタン。
    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement {
        let tree = self.layout == ChangeLayout::Tree;
        h_flex()
            .flex_none()
            .p_1()
            .gap_1()
            .child(
                TabBar::new("commit-pages")
                    .segmented()
                    .xsmall()
                    .selected_index(usize::from(self.page == Page::Stashes))
                    .children(Page::ALL.map(|page| {
                        Tab::new().label(match page {
                            Page::Changes => tr!("変更", "Changes", "변경 사항"),
                            Page::Stashes => tr!("スタッシュ", "Stashes", "스태시"),
                        })
                    }))
                    .on_click(cx.listener(|this, ix: &usize, _, cx| this.show(Page::ALL[*ix], cx))),
            )
            .child(div().flex_1())
            .child(
                Button::new("new-stash")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Inbox)
                    .tooltip(tr!(
                        "変更をスタッシュ…",
                        "Stash changes…",
                        "변경 사항 스태시…"
                    ))
                    .disabled(self.state.read(cx).running().is_some())
                    .on_click(cx.listener(|this, _, window, cx| {
                        prompt_stash(&this.editor, &this.state, window, cx);
                    })),
            )
            .child(
                Button::new("changes-tree")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ListTree)
                    .selected(tree)
                    .toggled(tree)
                    .tooltip(tr!(
                        "ディレクトリごとに表示",
                        "Group by directory",
                        "디렉터리별로 표시"
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let layout = if tree {
                            ChangeLayout::Groups
                        } else {
                            ChangeLayout::Tree
                        };
                        this.set_layout(layout, cx);
                    })),
            )
            .child(
                Button::new("refresh-changes")
                    .ghost()
                    .xsmall()
                    .icon(IconName::RefreshCw)
                    .tooltip(tr!("再読み込み", "Refresh", "새로 고침"))
                    .loading(self.state.read(cx).is_loading())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, GitState::refresh);
                    })),
            )
    }

    /// 気づかないまま進めると困ること。
    fn cautions(&self) -> impl Iterator<Item = &'static str> {
        // リベースの間は、いつもブランチを離れている。
        let detached = matches!(self.shown.snapshot().head(), Head::Detached { .. })
            && !self.is_ongoing(OngoingKind::Rebase);
        let published = self.amend.as_ref().is_some_and(|amend| amend.published);
        [
            published.then(|| {
                tr!(
                    "このコミットはプッシュ済みです。直すと、リモートのブランチと食い違います。",
                    "This commit has already been pushed. Amending it will diverge from the remote branch.",
                    "이 커밋은 이미 푸시되었습니다. 수정하면 원격 브랜치와 달라집니다."
                )
            }),
            detached.then(|| {
                tr!(
                    "ブランチを離れています。コミットは、どのブランチにも入りません。",
                    "You are not on a branch (detached HEAD). The commit won't belong to any branch.",
                    "브랜치에서 벗어난 상태입니다. 커밋이 어떤 브랜치에도 포함되지 않습니다."
                )
            }),
        ]
        .into_iter()
        .flatten()
    }

    fn render_commit_form(&self, cx: &Context<Self>) -> impl IntoElement {
        let busy = self.state.read(cx).running().is_some() || self.starting.is_some();
        v_flex()
            .flex_none()
            .p_2()
            .gap_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                Checkbox::new("amend")
                    .small()
                    .label(tr!(
                        "直前のコミットを直す（amend）",
                        "Amend the last commit",
                        "마지막 커밋 수정(amend)"
                    ))
                    .checked(self.amend.is_some())
                    .disabled(busy || !self.can_amend())
                    .on_click(cx.listener(|this, checked: &bool, window, cx| {
                        this.set_amend(*checked, window, cx);
                    })),
            )
            .children(self.cautions().map(|caution| {
                div()
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child(caution)
            }))
            .child(
                Textarea::new(&self.message)
                    .h(px(MESSAGE_HEIGHT))
                    .aria_label(message_label()),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("commit")
                            .primary()
                            .small()
                            .label(tr!("コミット", "Commit", "커밋"))
                            .tooltip_with_action(
                                tr!(
                                    "チェックの付いた変更をコミット",
                                    "Commit the selected changes",
                                    "선택한 변경 사항 커밋"
                                ),
                                &Commit,
                                Some(CONTEXT),
                            )
                            // できないときも押せるようにし、押したら理由を知らせる。
                            .disabled(busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.commit(false, window, cx)),
                            ),
                    )
                    .child(
                        Button::new("commit-and-push")
                            .small()
                            .label(tr!(
                                "コミットしてプッシュ",
                                "Commit and push",
                                "커밋 및 푸시"
                            ))
                            .disabled(busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.commit(true, window, cx)),
                            ),
                    ),
            )
    }
}

/// ほかの操作の実行中で、始められない理由。
pub fn busy() -> &'static str {
    tr!(
        "ほかの Git の操作が終わるのを待ってください。",
        "Wait for the other Git operation to finish.",
        "다른 Git 작업이 끝날 때까지 기다리세요."
    )
}

fn message_label() -> &'static str {
    tr!("コミットメッセージ", "Commit message", "커밋 메시지")
}

/// コミットしていない変更を、競合・ステージ済み・未ステージ・追跡していないものに分ける。
fn sections(changes: &WorkingChanges) -> Vec<Section> {
    let unstaged = |wanted: fn(ChangeKind) -> bool| -> Vec<ChangedFile> {
        changes
            .unstaged()
            .iter()
            .filter(|file| wanted(file.kind()))
            .cloned()
            .collect()
    };
    [
        (
            SectionKind::Conflicts,
            Revisions::Unstaged,
            unstaged(|kind| kind == ChangeKind::Unmerged),
        ),
        (
            SectionKind::Staged,
            Revisions::Staged,
            changes.staged().to_vec(),
        ),
        (
            SectionKind::Unstaged,
            Revisions::Unstaged,
            unstaged(|kind| !matches!(kind, ChangeKind::Unmerged | ChangeKind::Untracked)),
        ),
        (
            SectionKind::Untracked,
            Revisions::Unstaged,
            unstaged(|kind| kind == ChangeKind::Untracked),
        ),
    ]
    .into_iter()
    .map(|(kind, revisions, files)| Section {
        kind,
        revisions,
        files,
    })
    .collect()
}

/// 開いているファイルの未保存の変更を保存してから、`operation` を（成功したら `next` も）実行する。
/// 保存できない変更が残れば、知らせてやめる。返した処理は、実行を始めると終わる。
pub fn save_then_run(
    editor: &Entity<EditorTabs>,
    state: &Entity<GitState>,
    operation: Operation,
    next: Option<Operation>,
    window: &mut Window,
    cx: &mut App,
) -> Task<()> {
    let (editor, state) = (editor.clone(), state.clone());
    let saved = editor.update(cx, |editor, cx| editor.flush(window, cx));
    cx.spawn(async move |cx| {
        saved.await;
        cx.update(|cx| {
            let unsaved = editor.read(cx).unsaved_count() > 0;
            state.update(cx, |state, cx| {
                // 保存を待つ間に、ほかの操作が始まっているかもしれない。
                if state.running().is_some() {
                    cx.emit(Notice::warning(busy()).title(operation.failure_label()));
                } else if unsaved {
                    cx.emit(
                        Notice::warning(tr!(
                            "保存できていない変更があります。保存してから、もう一度行ってください。",
                            "Some changes couldn't be saved. Save them and try again.",
                            "저장하지 못한 변경 사항이 있습니다. 저장한 뒤 다시 시도하세요."
                        ))
                        .title(operation.failure_label()),
                    );
                } else {
                    state.run_then(operation, next, cx);
                }
            });
        });
    })
}

/// 変更をスタッシュするダイアログを開く。
pub fn prompt_stash(
    editor: &Entity<EditorTabs>,
    state: &Entity<GitState>,
    window: &mut Window,
    cx: &mut App,
) {
    let changes = state.read(cx).loaded().snapshot().changes();
    // 追跡していないファイルしかなければ、含めないと何も移らない。
    let only_untracked = changes.staged().is_empty()
        && changes
            .unstaged()
            .iter()
            .all(|file| file.kind() == ChangeKind::Untracked);
    let (editor, state) = (editor.clone(), state.clone());
    crate::git_dialogs::stash(
        only_untracked,
        move |operation, window, cx| {
            save_then_run(&editor, &state, operation, None, window, cx).detach();
        },
        window,
        cx,
    );
}

impl Focusable for CommitPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.page {
            Page::Changes => self.message.focus_handle(cx),
            Page::Stashes => self.stashes.focus_handle(cx),
        }
    }
}

impl Render for CommitPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = match self.page {
            Page::Changes => self.changes.clone().into_any_element(),
            Page::Stashes => self.stashes.clone().into_any_element(),
        };
        v_flex()
            .id("commit-panel")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &Commit, window, cx| this.commit(false, window, cx)))
            .size_full()
            .child(self.render_header(cx))
            .child(div().key_context(LIST).flex_1().min_h_0().child(list))
            .children((self.page == Page::Changes).then(|| self.render_commit_form(cx)))
    }
}

#[cfg(test)]
mod tests;
