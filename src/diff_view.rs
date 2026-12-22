//! 1 つのファイルの新旧を左右に並べて比べるビュー。エディタのタブに出す。
//!
//! 比べるのは Git の 2 つの版で、読むだけで編集はできない。コミットしていない変更の比較は、
//! Git の状態が読み直されるたびに追従する。

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::Path;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{Diff, DiffFile, DiffHunkSeparator, DiffMode, DiffState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Task, WeakEntity, Window, div,
};

use crate::document;
use crate::git::{ChangeKind, Comparison, Revisions, short_rev};
use crate::git_state::{GitState, Loaded};

pub struct DiffView {
    comparison: Comparison,
    /// 弱い参照で持つ。信頼が取り消されて Git の状態が捨てられたら、もう `git` を呼ばない。
    git: WeakEntity<GitState>,
    /// 最後に合わせた Git の状態。
    synced: Arc<Loaded>,
    content: Content,
    /// 出しているパッチのハッシュ。読み直して同じなら、スクロールの位置などを保つために作り直さない。
    patch_hash: Option<u64>,
    load: Option<Task<()>>,
    focus_handle: FocusHandle,
    _git_changes: Subscription,
}

enum Content {
    Loading,
    Diff(Entity<DiffState>),
    /// 並べて見せる行がないときのお知らせ。
    Message(SharedString),
    Failed(SharedString),
}

/// パッチを読んだ結果。
enum Parsed {
    File(DiffFile),
    Message(&'static str),
}

impl DiffView {
    pub fn new(
        comparison: Comparison,
        git: &Entity<GitState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let git_changes = cx.observe_in(git, window, |this, git, window, cx| {
            let loaded = git.read(cx).loaded().clone();
            if !Arc::ptr_eq(&loaded, &this.synced) {
                this.synced = loaded;
                this.sync(window, cx);
            }
        });
        let mut this = Self {
            comparison,
            git: git.downgrade(),
            synced: git.read(cx).loaded().clone(),
            content: Content::Loading,
            patch_hash: None,
            load: None,
            focus_handle: cx.focus_handle(),
            _git_changes: git_changes,
        };
        this.load(window, cx);
        this
    }

    pub fn comparison(&self) -> &Comparison {
        &self.comparison
    }

    /// タブに出す名前。同じファイルのほかの比較や、編集中のタブと見分けられるようにする。
    pub fn title(&self) -> SharedString {
        let path = self.comparison.file().path();
        let name = path.rsplit('/').next().unwrap_or(path);
        let revisions = match self.comparison.revisions() {
            Revisions::Commit { oid, .. } => short_rev(oid),
            Revisions::Staged => "ステージ済み",
            Revisions::Unstaged => "未ステージ",
        };
        format!("{name}（{revisions}）").into()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        match &self.content {
            // 矢印キーなどでスクロールできるようにする。
            Content::Diff(diff) => diff.focus_handle(cx).focus(window, cx),
            _ => self.focus_handle.focus(window, cx),
        }
    }

    /// 読み直した Git の状態に合わせる。コミットの比較は変わらない。
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.comparison.revisions(), Revisions::Commit { .. }) {
            return;
        }
        if let Some(comparison) = self.comparison.updated(self.synced.snapshot().changes()) {
            self.comparison = comparison;
            self.load(window, cx);
        } else {
            self.load = None;
            self.patch_hash = None;
            self.set_content(
                Content::Message("このファイルの変更はなくなりました".into()),
                window,
                cx,
            );
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let comparison = self.comparison.clone();
        let language = document::language_for(Path::new(comparison.file().path()));
        let Ok(patch) = self
            .git
            .update(cx, |git, cx| git.patch(comparison.clone(), cx))
        else {
            return;
        };
        self.load = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match patch.await {
                Ok(patch) => {
                    cx.background_spawn(async move {
                        let mut hasher = DefaultHasher::new();
                        patch.hash(&mut hasher);
                        parse(&patch, comparison.file().path(), language)
                            .map(|parsed| (hasher.finish(), parsed))
                    })
                    .await
                }
                Err(error) => Err(error.to_string()),
            };
            this.update_in(cx, |this, window, cx| {
                this.load = None;
                match result {
                    Ok((hash, _)) if this.patch_hash == Some(hash) => {}
                    Ok((hash, parsed)) => {
                        this.patch_hash = Some(hash);
                        this.show(parsed, window, cx);
                    }
                    Err(error) => {
                        this.patch_hash = None;
                        this.set_content(Content::Failed(error.into()), window, cx);
                    }
                }
            })
            .ok();
        }));
    }

    fn show(&mut self, parsed: Parsed, window: &mut Window, cx: &mut Context<Self>) {
        match (parsed, &self.content) {
            (Parsed::File(file), Content::Diff(diff)) => {
                diff.update(cx, |diff, cx| diff.set_files([file], cx));
                cx.notify();
            }
            (Parsed::File(file), _) => {
                let diff = cx.new(|cx| DiffState::new([file], cx).with_mode(DiffMode::Split));
                self.set_content(Content::Diff(diff), window, cx);
            }
            (Parsed::Message(message), _) => {
                self.set_content(Content::Message(message.into()), window, cx);
            }
        }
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

    /// 左右それぞれの版の名前。左は、比べる版がなければ `None`。
    fn revision_names(&self) -> (Option<SharedString>, SharedString) {
        match self.comparison.revisions() {
            Revisions::Commit { oid, parent } => (
                parent
                    .as_deref()
                    .map(|parent| short_rev(parent).to_owned().into()),
                short_rev(oid).to_owned().into(),
            ),
            Revisions::Staged => (Some("HEAD".into()), "ステージ済み".into()),
            Revisions::Unstaged => (
                match self.comparison.file().kind() {
                    ChangeKind::Untracked => None,
                    ChangeKind::Unmerged => Some("自分の側".into()),
                    _ => Some("ステージ済み".into()),
                },
                "作業ツリー".into(),
            ),
        }
    }

    /// 左右の版の見出しと、変更の間を移るボタン。見出しは下の比較の左右の列に揃える。
    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement {
        let (old_name, new_name) = self.revision_names();
        let file = self.comparison.file();
        let muted = cx.theme().muted_foreground;
        let side = |name: SharedString, path: &str| {
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .px_2()
                .child(div().flex_none().child(name))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(muted)
                        .child(path.to_owned()),
                )
        };
        let buttons = match &self.content {
            Content::Diff(diff) => Some(
                h_flex()
                    .flex_none()
                    .child(change_button(
                        "previous-change",
                        IconName::ArrowUp,
                        "前の変更",
                        diff,
                        DiffState::previous_change,
                    ))
                    .child(change_button(
                        "next-change",
                        IconName::ArrowDown,
                        "次の変更",
                        diff,
                        DiffState::next_change,
                    )),
            ),
            _ => None,
        };
        h_flex()
            .flex_none()
            .h_8()
            .w_full()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_sm()
            .child(match old_name {
                Some(name) => side(name, file.old_path().unwrap_or(file.path())),
                None => side("なし".into(), ""),
            })
            .child(side(new_name, file.path()).children(buttons))
    }

    fn render_content(&self, cx: &Context<Self>) -> AnyElement {
        let (text, color) = match &self.content {
            Content::Diff(diff) => {
                return Diff::new(diff)
                    // 名前は見出しとタブに出している。
                    .header_visible(false)
                    .hunk_separator(DiffHunkSeparator::Simple)
                    .size_full()
                    .into_any_element();
            }
            Content::Loading => ("読み込んでいます…".into(), cx.theme().muted_foreground),
            Content::Message(message) => (message.clone(), cx.theme().muted_foreground),
            Content::Failed(error) => (error.clone(), cx.theme().danger),
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .p_4()
            .text_sm()
            .text_color(color)
            .child(text)
            .into_any_element()
    }
}

fn change_button(
    id: &'static str,
    icon: IconName,
    tooltip: &'static str,
    diff: &Entity<DiffState>,
    go: fn(&mut DiffState, &mut Context<DiffState>),
) -> Button {
    let diff = diff.clone();
    Button::new(id)
        .ghost()
        .xsmall()
        .icon(icon)
        .tooltip(tooltip)
        .on_click(move |_, _, cx| diff.update(cx, go))
}

/// ファイル `name` のパッチを読む。並べて見せる行がなければ、その理由を返す。
fn parse(patch: &str, name: &str, language: &'static str) -> Result<Parsed, String> {
    // 競合しているファイルでは、比べる版がないと `diff --git` の前の知らせだけが出る。
    let has_diff = patch.lines().any(|line| line.starts_with("diff --git "));
    let files = if has_diff {
        DiffFile::parse(patch).map_err(|error| format!("比較を読み取れません: {error}"))?
    } else {
        Vec::new()
    };
    let Some(file) = files.into_iter().find(|file| file.path().as_ref() == name) else {
        return Ok(Parsed::Message("比べられる変更はありません"));
    };
    Ok(if file.is_binary() {
        Parsed::Message("バイナリファイルの中身は比較できません")
    } else if file.additions() + file.deletions() == 0 {
        Parsed::Message("ファイルの中身に変更はありません")
    } else {
        Parsed::File(file.with_language(language))
    })
}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("diff-view")
            .track_focus(&self.focus_handle)
            .size_full()
            .child(self.render_header(cx))
            .child(div().flex_1().min_h_0().child(self.render_content(cx)))
    }
}
