//! 1 つのファイルの競合を解決するビュー。エディタのタブに出す。
//!
//! 競合ごとに残す側を選び、すべて選んだら、書き込んでステージする。途中まで選んで、残りをエディタで
//! 直すこともできる。バイナリや片方で削除されたファイルは、どちらかの側を丸ごと選ぶ。
//!
//! 書き込むのは、見せている中身からファイルが変わっておらず、エディタに未保存の変更もないときだけ。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{
    Diff, DiffConflictResolution, DiffEvent, DiffFile, DiffMode, DiffState,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncWindowContext, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _,
    WeakEntity, Window, div,
};

use crate::commit_panel;
use crate::document::{self, SaveOverError};
use crate::editor_tabs::EditorTabs;
use crate::file_watcher::FileChanges;
use crate::git::conflict::{
    self, Choice, Conflict, Region, Side, WholeReason, carry_choices, changed_outside,
};
use crate::git::{ChangedFile, Head, Ongoing, OngoingKind, Operation, short_rev};
use crate::git_dialogs::{self, Confirmation};
use crate::git_state::{GitState, Loaded};
use crate::languages;
use crate::local_history::Reason;
use crate::localization::{tr, tr_format};
use crate::notifications::Notice;
use crate::shutdown;

pub struct ConflictView {
    /// リポジトリの最上位からの相対パス。
    path: String,
    /// 弱い参照で持つ。信頼が取り消されて Git の状態が捨てられたら、もう `git` を呼ばない。
    git: WeakEntity<GitState>,
    editor: WeakEntity<EditorTabs>,
    /// 最後に合わせた Git の状態。
    synced: Arc<Loaded>,
    content: Content,
    load: Option<Task<()>>,
    /// 解決を書き込んでいる処理。
    applying: Option<Task<()>>,
    focus_handle: FocusHandle,
    _git_changes: Subscription,
}

enum Content {
    Loading,
    /// 競合ごとに選ぶ。
    Regions(Regions),
    /// 印がなくなっている。手で直した後。
    Unmarked,
    /// 印の並びが崩れている。
    Unclear,
    Whole {
        exists: [bool; 2],
        reason: WholeReason,
        fingerprint: Option<u64>,
        is_edited: bool,
    },
    Submodule,
    /// もう競合していない。
    Resolved,
    Failed(SharedString),
}

struct Regions {
    /// 読んだままの中身。
    text: String,
    marked: Vec<Region>,
    diff: Entity<DiffState>,
    _choices: Subscription,
}

impl Regions {
    fn choices(&self, path: &str, cx: &App) -> Vec<Option<Choice>> {
        let diff = self.diff.read(cx);
        (0..self.marked.len())
            .map(|ix| match diff.conflict_resolution(path, ix)? {
                DiffConflictResolution::Current => Some(Choice::Ours),
                DiffConflictResolution::Incoming => Some(Choice::Theirs),
                DiffConflictResolution::Both => Some(Choice::Both),
                // 部品に選び方が増えても、分からないものは選んでいないとみなす。
                _ => None,
            })
            .collect()
    }
}

/// 競合の片側が何かと、その名前。
struct SideName {
    role: &'static str,
    /// ブランチの名前かコミット。分からなければ `None`。
    name: Option<String>,
}

impl SideName {
    fn text(&self) -> String {
        let role = self.role;
        match &self.name {
            Some(name) => format!("{role} {name}"),
            None => role.to_owned(),
        }
    }
}

/// コミット `oid` の、ブランチかタグの名前があればそれ、なければ短いハッシュ。
fn commit_name(loaded: &Loaded, oid: &str) -> String {
    loaded
        .refs_at(oid)
        // ローカルのブランチを先に選ぶ。
        .min_by_key(|name| name.kind())
        .map_or_else(|| short_rev(oid).to_owned(), |name| name.name().to_owned())
}

/// 自分の側と相手の側の名前。リベースでは、自分の側がリベース先になる。
fn side_names(loaded: &Loaded) -> [SideName; 2] {
    let current = || SideName {
        role: tr!("現在のブランチ", "current branch", "현재 브랜치"),
        name: match loaded.snapshot().head() {
            Head::Detached { oid } => Some(short_rev(oid).to_owned()),
            head @ Head::Branch { .. } => head.branch().map(str::to_owned),
        },
    };
    let Some(ongoing) = loaded.snapshot().changes().ongoing() else {
        return [
            current(),
            SideName {
                role: tr!(
                    "戻そうとした変更",
                    "changes being applied",
                    "적용하려던 변경 사항"
                ),
                name: None,
            },
        ];
    };
    let Ongoing {
        kind,
        incoming,
        branch,
        onto,
        ..
    } = ongoing;
    let short = incoming.as_deref().map(|oid| short_rev(oid).to_owned());
    match kind {
        OngoingKind::Merge => [
            current(),
            SideName {
                role: tr!("マージする側", "being merged", "병합할 쪽"),
                name: incoming.as_deref().map(|oid| commit_name(loaded, oid)),
            },
        ],
        OngoingKind::Rebase => [
            SideName {
                role: tr!("リベース先", "rebasing onto", "리베이스 대상"),
                name: onto.as_deref().map(|oid| commit_name(loaded, oid)),
            },
            SideName {
                role: tr!(
                    "リベースしているコミット",
                    "commit being rebased",
                    "리베이스 중인 커밋"
                ),
                name: match (branch, short) {
                    (Some(branch), Some(short)) => Some(format!("{branch} ({short})")),
                    (branch, short) => branch.clone().or(short),
                },
            },
        ],
        OngoingKind::CherryPick => [
            current(),
            SideName {
                role: tr!(
                    "チェリーピックするコミット",
                    "commit being cherry-picked",
                    "체리픽할 커밋"
                ),
                name: short,
            },
        ],
        OngoingKind::Revert => [
            current(),
            SideName {
                role: tr!(
                    "取り消すコミットの前の状態",
                    "state before the reverted commit",
                    "되돌릴 커밋의 이전 상태"
                ),
                name: short,
            },
        ],
    }
}

/// 解決した後に行うこと。
#[derive(Clone, Copy, PartialEq, Eq)]
enum After {
    Stage,
    OpenEditor,
}

impl ConflictView {
    pub fn new(
        path: String,
        git: &Entity<GitState>,
        editor: WeakEntity<EditorTabs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let git_changes = cx.observe_in(git, window, |this, git, window, cx| {
            let loaded = git.read(cx).loaded().clone();
            if !Arc::ptr_eq(&loaded, &this.synced) {
                this.synced = loaded;
                this.load(window, cx);
            }
            // ほかの操作の実行中は、ボタンを押せなくする。
            cx.notify();
        });
        let mut this = Self {
            path,
            git: git.downgrade(),
            editor,
            synced: git.read(cx).loaded().clone(),
            content: Content::Loading,
            load: None,
            applying: None,
            focus_handle: cx.focus_handle(),
            _git_changes: git_changes,
        };
        this.load(window, cx);
        this
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// タブに出す名前。
    pub fn title(&self) -> SharedString {
        let name = Path::new(&self.path)
            .file_name()
            .map_or_else(|| self.path.clone().into(), |name| name.to_string_lossy());
        tr_format!("{name}（競合）", "{name} (conflicts)", "{name}(충돌)").into()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        match &self.content {
            // 矢印キーなどでスクロールできるようにする。
            Content::Regions(shown) => shown.diff.focus_handle(cx).focus(window, cx),
            _ => self.focus_handle.focus(window, cx),
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let Ok(conflict) = self.git.update(cx, |git, cx| git.conflict(path, cx)) else {
            return;
        };
        self.load = Some(cx.spawn_in(window, async move |this, cx| {
            let conflict = conflict.await;
            this.update_in(cx, |this, window, cx| {
                this.load = None;
                match conflict {
                    Ok(Some(conflict)) => this.show(conflict, window, cx),
                    Ok(None) => this.set_content(Content::Resolved, window, cx),
                    Err(error) => {
                        this.set_content(Content::Failed(error.to_string().into()), window, cx);
                    }
                }
            })
            .ok();
        }));
    }

    fn show(&mut self, conflict: Conflict, window: &mut Window, cx: &mut Context<Self>) {
        let content = match conflict.content {
            conflict::Content::Text {
                regions: Err(_), ..
            } => Content::Unclear,
            conflict::Content::Text {
                text,
                regions: Ok(regions),
            } => {
                if regions.is_empty() {
                    Content::Unmarked
                } else {
                    self.show_regions(text, regions, window, cx);
                    return;
                }
            }
            conflict::Content::Whole {
                reason,
                fingerprint,
                is_edited,
            } => Content::Whole {
                exists: conflict.exists,
                reason,
                fingerprint,
                is_edited,
            },
            conflict::Content::Submodule => Content::Submodule,
        };
        self.set_content(content, window, cx);
    }

    fn show_regions(
        &mut self,
        text: String,
        regions: Vec<Region>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut choices = Vec::new();
        if let Content::Regions(shown) = &self.content {
            // 同じ中身なら、スクロールの位置などを保つために作り直さない。
            if shown.text == text {
                return;
            }
            choices = carry_choices(
                (&shown.text, &shown.marked, &shown.choices(&self.path, cx)),
                (&text, &regions),
            );
        }
        let names = side_names(&self.synced);
        let names = [&names[0], &names[1]].map(|side| side.name.as_deref());
        let labeled = conflict::relabel(&text, &regions, names);
        let Some(file) = DiffFile::parse_conflicts(self.path.clone(), &labeled)
            .ok()
            // 部品の読み取りが食い違えば、選んだものと違う所を書き換えてしまう。
            .filter(|file| {
                file.conflicts()
                    .iter()
                    .map(|conflict| conflict.lines().start - 1..conflict.lines().end - 1)
                    .eq(regions.iter().map(|region| region.lines.clone()))
            })
        else {
            self.set_content(Content::Unclear, window, cx);
            return;
        };
        let file = file.with_language(languages::language_for(Path::new(&self.path)));
        let path = self.path.clone();
        let restore = move |diff: &mut DiffState, cx: &mut Context<DiffState>| {
            for (ix, choice) in choices.iter().enumerate() {
                let resolution = choice.map(|choice| match choice {
                    Choice::Ours => DiffConflictResolution::Current,
                    Choice::Theirs => DiffConflictResolution::Incoming,
                    Choice::Both => DiffConflictResolution::Both,
                });
                if resolution.is_some() {
                    diff.resolve_conflict(&path, ix, resolution, cx);
                }
            }
        };
        if let Content::Regions(shown) = &mut self.content {
            shown.text = text;
            shown.marked = regions;
            shown.diff.update(cx, |diff, cx| {
                diff.set_files([file], cx);
                restore(diff, cx);
            });
            cx.notify();
            return;
        }
        let diff = cx.new(|cx| DiffState::new([file], cx).with_mode(DiffMode::Unified));
        let chosen = cx.subscribe(&diff, |_, _, event: &DiffEvent, cx| {
            if matches!(event, DiffEvent::ConflictResolved(..)) {
                cx.notify();
            }
        });
        let shown = Regions {
            text,
            marked: regions,
            diff,
            _choices: chosen,
        };
        self.set_content(Content::Regions(shown), window, cx);
    }

    /// 中身を入れ替える。フォーカスがあれば、新しい中身に移す。
    fn set_content(&mut self, content: Content, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus_handle.contains_focused(window, cx);
        self.content = content;
        if focused {
            self.focus(window, cx);
        }
        cx.notify();
    }

    /// 選んだとおりに書き込み、`after` を行う。選んでいない競合は、印ごと残す。
    fn apply(&mut self, after: After, window: &mut Window, cx: &mut Context<Self>) {
        if self.applying.is_some() {
            return;
        }
        let change = match &self.content {
            Content::Regions(shown) => {
                let choices = shown.choices(&self.path, cx);
                choices.iter().any(Option::is_some).then(|| {
                    let resolved = conflict::resolve(&shown.text, &shown.marked, &choices);
                    (shown.text.clone(), resolved)
                })
            }
            _ => None,
        };
        self.start(window, cx, async move |target, cx| {
            if let Some((shown, resolved)) = change {
                target.write(shown, resolved, cx).await?;
            }
            match after {
                After::Stage => target.run(
                    Operation::Stage {
                        paths: vec![target.path.clone()],
                    },
                    cx,
                ),
                After::OpenEditor => {
                    let full = target.full.clone();
                    target
                        .editor
                        .update_in(cx, |editor, window, cx| editor.open(full, window, cx))
                        .ok()
                }
            }
        });
    }

    /// `side` の版で解決する。手直しが失われるなら、先に確かめる。
    fn take(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let Content::Whole {
            fingerprint,
            is_edited,
            ..
        } = self.content
        else {
            return;
        };
        let operation = Operation::TakeSide {
            path: self.path.clone(),
            side,
            fingerprint,
        };
        self.start(window, cx, async move |target, cx| {
            if !is_edited {
                return target.run(operation, cx);
            }
            let git = target.git.upgrade()?;
            let path = target.path.clone();
            let text = move || Confirmation {
                title: tr_format!(
                    "「{path}」の手直しを捨てますか？",
                    "Discard your edits to “{path}”?",
                    "‘{path}’에서 직접 수정한 내용을 버리시겠습니까?"
                ),
                description: tr!(
                    "作業ツリーのファイルは、どちらの側とも違う中身になっています。選んだ側に\
                     置き換えると、元に戻せません。",
                    "The file in the working tree differs from both sides. Replacing it with the \
                     chosen side can't be undone.",
                    "작업 트리의 파일이 어느 쪽과도 다릅니다. 선택한 쪽으로 바꾸면 되돌릴 수 \
                     없습니다."
                )
                .to_owned(),
                ok_label: tr!("置き換える", "Replace", "바꾸기"),
            };
            cx.update(|window, cx| git_dialogs::confirm(git, text, operation, window, cx))
                .ok()
        });
    }

    /// エディタの変更を保存してから `work` を行う。保存できない変更があれば、知らせてやめる。
    fn start(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl AsyncFnOnce(&Target, &mut AsyncWindowContext) -> Option<()> + 'static,
    ) {
        let Some(git) = self.git.upgrade() else {
            return;
        };
        let target = Target {
            full: git.read(cx).repository().full_path(&self.path),
            path: self.path.clone(),
            git: self.git.clone(),
            editor: self.editor.clone(),
        };
        self.applying = Some(cx.spawn_in(window, async move |this, cx| {
            if target.is_ready(cx).await {
                work(&target, cx).await;
            }
            this.update_in(cx, |this, window, cx| {
                this.applying = None;
                // 書かなかったときも、いまの中身に合わせる。
                this.load(window, cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 次に解決するファイル。
    fn next_path(&self) -> Option<String> {
        let changes = self.synced.snapshot().changes();
        let paths: Vec<&str> = changes.conflicts().map(ChangedFile::path).collect();
        let others = || paths.iter().filter(|path| **path != self.path);
        others()
            .find(|path| **path > self.path.as_str())
            .or_else(|| others().next())
            .map(|path| (*path).to_owned())
    }

    fn open_next(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(path), Some(git)) = (self.next_path(), self.git.upgrade()) else {
            return;
        };
        let editor = self.editor.clone();
        // エディタは、開いているタブを探すためにこのビューも読む。
        window.defer(cx, move |window, cx| {
            editor
                .update(cx, |editor, cx| {
                    editor.open_conflict(path, &git, window, cx);
                })
                .ok();
        });
    }

    fn is_busy(&self, cx: &App) -> bool {
        self.applying.is_some()
            || self
                .git
                .upgrade()
                .is_none_or(|git| git.read(cx).running().is_some())
    }

    fn edit_button(&self, cx: &Context<Self>) -> Button {
        Button::new("edit-conflict")
            .small()
            .label(tr!("エディタで直す", "Edit by hand", "편집기에서 수정"))
            .tooltip(tr!(
                "選んだところまでを書き込み、残りをエディタで直します",
                "Write what you have chosen so far and edit the rest in the editor",
                "지금까지 선택한 내용을 기록하고 나머지를 편집기에서 수정합니다"
            ))
            .disabled(self.is_busy(cx))
            .on_click(cx.listener(|this, _, window, cx| {
                this.apply(After::OpenEditor, window, cx);
            }))
    }

    fn resolve_button(&self, is_ready: bool, cx: &Context<Self>) -> Button {
        Button::new("mark-resolved")
            .small()
            .primary()
            .label(tr!("解決済みにする", "Mark as resolved", "해결됨으로 표시"))
            .disabled(!is_ready || self.is_busy(cx))
            .on_click(cx.listener(|this, _, window, cx| this.apply(After::Stage, window, cx)))
    }

    /// 見出し。どちらの側が何かと、残りの数、書き込むボタン。
    fn render_header(&self, shown: &Regions, cx: &Context<Self>) -> impl IntoElement + use<> {
        let choices = shown.choices(&self.path, cx);
        let total = choices.len();
        let left = choices.iter().filter(|choice| choice.is_none()).count();
        let summary = SharedString::from(tr_format!(
            "残りの競合: {left} / {total}",
            "Conflicts left: {left} of {total}",
            "남은 충돌: {left} / {total}"
        ));
        let [ours, theirs] = side_names(&self.synced).map(|side| side.text());
        let muted = cx.theme().muted_foreground;
        let step = |id, icon, tooltip, go: fn(&mut DiffState, &mut Context<DiffState>)| {
            let diff = shown.diff.clone();
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(tooltip)
                .on_click(move |_, _, cx| diff.update(cx, go))
        };
        v_flex()
            .flex_none()
            .w_full()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_sm()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .id("conflicts-left")
                            .role(Role::Status)
                            .aria_label(summary.clone())
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(summary),
                    )
                    .child(step(
                        "previous-conflict",
                        IconName::ArrowUp,
                        tr!("前の競合", "Previous conflict", "이전 충돌"),
                        DiffState::previous_change,
                    ))
                    .child(step(
                        "next-conflict",
                        IconName::ArrowDown,
                        tr!("次の競合", "Next conflict", "다음 충돌"),
                        DiffState::next_change,
                    ))
                    .child(self.edit_button(cx))
                    .child(self.resolve_button(left == 0, cx)),
            )
            // 「現在の変更」「入力側の変更」は、部品が競合ごとに出す見出しの言葉。
            .child(div().text_xs().text_color(muted).child(tr_format!(
                "現在の変更 = {ours}",
                "Current change = {ours}",
                "현재 변경 사항 = {ours}"
            )))
            .child(div().text_xs().text_color(muted).child(tr_format!(
                "入力側の変更 = {theirs}",
                "Incoming change = {theirs}",
                "수신 변경 사항 = {theirs}"
            )))
    }

    /// 次の競合しているファイルへ進むボタン。もうなければ `None`。
    fn next_button(&self, cx: &Context<Self>) -> Option<Button> {
        self.next_path().map(|_| {
            Button::new("next-conflicted-file")
                .small()
                .primary()
                .label(tr!(
                    "次の競合しているファイル",
                    "Next conflicting file",
                    "다음 충돌 파일"
                ))
                .on_click(cx.listener(|this, _, window, cx| this.open_next(window, cx)))
        })
    }

    /// 選ぶ競合のないときの、説明とボタン。
    fn render_message(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let (text, color, buttons): (SharedString, _, Vec<Button>) = match &self.content {
            Content::Regions(_) | Content::Loading => (
                tr!("読み込んでいます…", "Loading…", "불러오는 중…").into(),
                muted,
                Vec::new(),
            ),
            Content::Unmarked => (
                tr!(
                    "競合の印は残っていません。中身を確かめて、解決済みにしてください。",
                    "No conflict markers are left. Check the contents, then mark the file as \
                     resolved.",
                    "충돌 표시가 남아 있지 않습니다. 내용을 확인한 뒤 해결됨으로 표시하세요."
                )
                .into(),
                muted,
                vec![self.edit_button(cx), self.resolve_button(true, cx)],
            ),
            Content::Unclear => (
                tr!(
                    "競合の印の並びを読み取れないので、ここでは選べません。エディタで直してください。",
                    "The conflict markers can't be read, so you can't choose here. Edit the file \
                     by hand.",
                    "충돌 표시를 읽을 수 없어 여기에서는 선택할 수 없습니다. 편집기에서 수정하세요."
                )
                .into(),
                muted,
                vec![self.edit_button(cx)],
            ),
            Content::Whole {
                exists,
                reason,
                fingerprint,
                is_edited,
            } => {
                let mut buttons = self.side_buttons(*exists, cx);
                if *is_edited && fingerprint.is_some() {
                    buttons.push(
                        self.resolve_button(true, cx)
                            .label(tr!(
                                "今の中身で解決済みにする",
                                "Resolve with current contents",
                                "현재 내용으로 해결"
                            )),
                    );
                }
                (whole_text(*reason, *exists).into(), muted, buttons)
            }
            Content::Submodule => (
                tr!(
                    "サブモジュールの競合は、ここでは選べません。サブモジュールの中で使うコミットを\
                     チェックアウトしてから、変更の一覧で解決済みとしてステージしてください。",
                    "Submodule conflicts can't be resolved here. Check out the commit to use \
                     inside the submodule, then stage it as resolved from the change list.",
                    "서브모듈의 충돌은 여기에서 해결할 수 없습니다. 서브모듈 안에서 사용할 커밋을 \
                     체크아웃한 뒤 변경 목록에서 해결됨으로 스테이지하세요."
                )
                .into(),
                muted,
                Vec::new(),
            ),
            Content::Resolved => (
                tr!(
                    "このファイルの競合は解決済みです",
                    "The conflicts in this file are resolved",
                    "이 파일의 충돌은 해결되었습니다"
                )
                .into(),
                muted,
                self.next_button(cx).into_iter().collect(),
            ),
            Content::Failed(error) => (error.clone(), cx.theme().danger, Vec::new()),
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p_4()
            .text_sm()
            .child(div().text_color(color).child(text))
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_2()
                    .children(buttons),
            )
    }

    /// 側ごとの、丸ごと選ぶボタン。
    fn side_buttons(&self, exists: [bool; 2], cx: &Context<Self>) -> Vec<Button> {
        let names = side_names(&self.synced);
        Side::ALL
            .into_iter()
            .zip(exists)
            .zip(&names)
            .zip(["take-ours", "take-theirs"])
            // どちらの側でも削除されていれば、選べるのは削除だけ。
            .take(if exists == [false, false] { 1 } else { 2 })
            .map(|(((side, exists), name), id)| {
                let name = name.text();
                let label = if exists {
                    tr_format!(
                        "{name} の版を使う",
                        "Use version from {name}",
                        "{name} 버전 사용"
                    )
                } else {
                    tr_format!(
                        "削除する（{name}）",
                        "Delete ({name})",
                        "삭제({name})"
                    )
                };
                Button::new(id)
                    .small()
                    .label(label)
                    .disabled(self.is_busy(cx))
                    .on_click(cx.listener(move |this, _, window, cx| this.take(side, window, cx)))
            })
            .collect()
    }
}

fn whole_text(reason: WholeReason, exists: [bool; 2]) -> &'static str {
    match reason {
        WholeReason::Deleted if exists == [false, false] => tr!(
            "このファイルは、両方の側で削除されたか、別の名前に変えられています。",
            "This file was deleted or renamed on both sides.",
            "이 파일은 양쪽에서 삭제되었거나 이름이 변경되었습니다."
        ),
        WholeReason::Deleted => tr!(
            "このファイルは、片方の側で変更され、もう片方で削除されています。残すかを選んでください。",
            "This file was changed on one side and deleted on the other. Choose whether to keep it.",
            "이 파일은 한쪽에서 변경되고 다른 쪽에서 삭제되었습니다. 유지할지 선택하세요."
        ),
        WholeReason::Binary => tr!(
            "UTF-8 のテキストではないので、部分ごとには選べません。使う版を選んでください。",
            "This isn't UTF-8 text, so you can't choose part by part. Choose the version to use.",
            "UTF-8 텍스트가 아니므로 부분별로 선택할 수 없습니다. 사용할 버전을 선택하세요."
        ),
        WholeReason::TooLarge => tr!(
            "ファイルが大きすぎるので、部分ごとには選べません。使う版を選んでください。",
            "The file is too large to choose part by part. Choose the version to use.",
            "파일이 너무 커서 부분별로 선택할 수 없습니다. 사용할 버전을 선택하세요."
        ),
        WholeReason::Special => tr!(
            "シンボリックリンクなので、部分ごとには選べません。使う版を選んでください。",
            "This is a symbolic link, so you can't choose part by part. Choose the version to use.",
            "심볼릭 링크이므로 부분별로 선택할 수 없습니다. 사용할 버전을 선택하세요."
        ),
        WholeReason::Unmarked => tr!(
            "Git が競合の印を付けていないので、部分ごとには選べません。使う版を選んでください。",
            "Git left no conflict markers, so you can't choose part by part. Choose the version to \
             use.",
            "Git이 충돌 표시를 남기지 않아 부분별로 선택할 수 없습니다. 사용할 버전을 선택하세요."
        ),
        WholeReason::Missing => tr!(
            "作業ツリーにファイルがありません。使う版を選んでください。",
            "The file is missing from the working tree. Choose the version to use.",
            "작업 트리에 파일이 없습니다. 사용할 버전을 선택하세요."
        ),
    }
}

/// 解決を書き込む先。
struct Target {
    path: String,
    full: PathBuf,
    git: WeakEntity<GitState>,
    editor: WeakEntity<EditorTabs>,
}

impl Target {
    /// 解決できなかったことを知らせる。
    fn warn(&self, message: &str, cx: &mut AsyncWindowContext) {
        let path = &self.path;
        let title = tr_format!(
            "{path} の競合を解決できませんでした",
            "Couldn't resolve {path}",
            "{path}의 충돌을 해결할 수 없습니다"
        );
        let notice = Notice::warning(message.to_owned()).title(title);
        self.git.update(cx, |_, cx| cx.emit(notice)).ok();
    }

    /// 待っている自動保存を済ませ、書き込んでよいかを確かめる。
    async fn is_ready(&self, cx: &mut AsyncWindowContext) -> bool {
        let Ok(saved) = self.editor.update_in(cx, EditorTabs::flush) else {
            return false;
        };
        saved.await;
        let Ok(is_unsaved) = self
            .editor
            .update(cx, |editor, _| editor.is_unsaved(&self.full))
        else {
            return false;
        };
        let Ok(is_running) = self.git.update(cx, |git, _| git.running().is_some()) else {
            return false;
        };
        if is_unsaved {
            self.warn(
                tr!(
                    "エディタに、保存できていない変更があります。保存してから、もう一度行ってください。",
                    "The editor has changes that couldn't be saved. Save them and try again.",
                    "편집기에 저장하지 못한 변경 사항이 있습니다. 저장한 뒤 다시 시도하세요."
                ),
                cx,
            );
        } else if is_running {
            self.warn(commit_panel::busy(), cx);
        }
        !is_unsaved && !is_running
    }

    /// ファイルが `shown` のままなら `resolved` に書き換え、開いているエディタに反映する。
    async fn write(
        &self,
        shown: String,
        resolved: String,
        cx: &mut AsyncWindowContext,
    ) -> Option<()> {
        let hold = cx.update(|_, cx| shutdown::of(cx).hold()).ok()?;
        let full = self.full.clone();
        let history = self
            .editor
            .read_with(cx, |editor, _| editor.local_history().cloned())
            .ok()?;
        let written = cx
            .background_spawn(async move {
                let _hold = hold;
                document::save_over(&full, &resolved, |current| {
                    let is_shown = current == shown;
                    if is_shown && let Some(history) = &history {
                        history.keep(&full, current, Reason::Git);
                    }
                    is_shown
                })
            })
            .await;
        match written {
            Ok(()) => {}
            Err(SaveOverError::Changed(_)) => {
                self.warn(changed_outside(), cx);
                return None;
            }
            Err(SaveOverError::Failed(error)) => {
                self.warn(&error.to_string(), cx);
                return None;
            }
        }
        let changes = FileChanges::of([self.full.clone()]);
        let reloads = self
            .editor
            .update_in(cx, |editor, window, cx| editor.reload(&changes, window, cx))
            .ok()?;
        for reload in reloads {
            reload.await;
        }
        Some(())
    }

    fn run(&self, operation: Operation, cx: &mut AsyncWindowContext) -> Option<()> {
        let is_running = self.git.update(cx, |git, _| git.running().is_some()).ok()?;
        if is_running {
            // 書き込んでいる間に、ほかの操作が始まった。
            self.warn(commit_panel::busy(), cx);
            return None;
        }
        self.git.update(cx, |git, cx| git.run(operation, cx)).ok()
    }
}

impl Focusable for ConflictView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ConflictView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content: AnyElement = match &self.content {
            Content::Regions(shown) => v_flex()
                .size_full()
                .child(self.render_header(shown, cx))
                .child(div().flex_1().min_h_0().child(
                    Diff::new(&shown.diff)
                            // 名前はタブに出している。
                            .header_visible(false)
                            .size_full(),
                ))
                .into_any_element(),
            _ => self.render_message(cx).into_any_element(),
        };
        div()
            .id("conflict-view")
            .track_focus(&self.focus_handle)
            .size_full()
            .child(content)
    }
}
