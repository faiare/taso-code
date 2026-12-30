//! 1 つのファイルの新旧を左右に並べて比べるビュー。エディタのタブに出す。
//!
//! 比べるのは Git の 2 つの版で、本文は編集できない。コミットしていない変更の比較は、Git の状態が
//! 読み直されるたびに追従し、塊や行ごとにステージできる（`staging`）。

mod staging;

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

use crate::git::{
    ChangeKind, Comparison, Revisions, patch_fingerprint, short_rev, stageable_blocks,
};
use crate::git_state::{GitState, Loaded};
use crate::languages;
use crate::localization::{tr, tr_format};
use staging::Blocks;

pub struct DiffView {
    comparison: Comparison,
    /// 弱い参照で持つ。信頼が取り消されて Git の状態が捨てられたら、もう `git` を呼ばない。
    git: WeakEntity<GitState>,
    /// 最後に合わせた Git の状態。
    synced: Arc<Loaded>,
    content: Content,
    /// 出しているパッチのハッシュ。読み直して同じなら、スクロールの位置などを保つために作り直さない。
    patch_hash: Option<u64>,
    /// 出しているパッチの、ステージできる塊。
    blocks: Blocks,
    load: Option<Task<()>>,
    focus_handle: FocusHandle,
    _git_changes: Subscription,
    /// 行の選択に合わせて、ボタンを描き直す。
    selection_changes: Option<Subscription>,
}

enum Content {
    Loading,
    Diff(Entity<DiffState>),
    Nothing(Nothing),
    Failed(SharedString),
}

/// パッチを読んだ結果。
enum Parsed {
    File(DiffFile),
    Nothing(Nothing),
}

/// 並べて見せる行がない理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Nothing {
    /// コミットしていない変更が、読み直したらなくなっていた。
    Vanished,
    /// 比べる版がない。
    NotComparable,
    Binary,
    SameContent,
}

impl Nothing {
    fn text(self) -> &'static str {
        match self {
            Self::Vanished => tr!(
                "このファイルの変更はなくなりました",
                "This file no longer has any changes",
                "이 파일에는 더 이상 변경 사항이 없습니다"
            ),
            Self::NotComparable => tr!(
                "比べられる変更はありません",
                "There are no changes to compare",
                "비교할 변경 사항이 없습니다"
            ),
            Self::Binary => tr!(
                "バイナリファイルの中身は比較できません",
                "The contents of a binary file can't be compared",
                "바이너리 파일의 내용은 비교할 수 없습니다"
            ),
            Self::SameContent => tr!(
                "ファイルの中身に変更はありません",
                "The contents of the file have not changed",
                "파일 내용에 변경 사항이 없습니다"
            ),
        }
    }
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
            // 操作の実行中は、ステージのボタンを押せなくする。
            cx.notify();
        });
        let mut this = Self {
            comparison,
            git: git.downgrade(),
            synced: git.read(cx).loaded().clone(),
            content: Content::Loading,
            patch_hash: None,
            blocks: None,
            load: None,
            focus_handle: cx.focus_handle(),
            _git_changes: git_changes,
            selection_changes: None,
        };
        this.load(window, cx);
        this
    }

    pub fn comparison(&self) -> &Comparison {
        &self.comparison
    }

    /// タブに出す名前。同じファイルのほかの比較や、編集中のタブと見分けられるようにする。
    pub fn title(&self) -> SharedString {
        let (_, name) = self.comparison.file().dir_and_name();
        let revisions = match self.comparison.revisions() {
            Revisions::Commit { oid, .. } => short_rev(oid),
            Revisions::Staged => tr!("ステージ済み", "Staged", "스테이지됨"),
            Revisions::Unstaged => tr!("未ステージ", "Unstaged", "스테이지되지 않음"),
        };
        tr_format!(
            "{name}（{revisions}）",
            "{name} ({revisions})",
            "{name}({revisions})"
        )
        .into()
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
            self.blocks = None;
            self.set_content(Content::Nothing(Nothing::Vanished), window, cx);
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let comparison = self.comparison.clone();
        let language = languages::language_for(Path::new(comparison.file().path()));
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
                        let parsed = parse(&patch, comparison.file().path(), language)?;
                        let blocks = stageable_blocks(&comparison, &patch);
                        Ok((patch_fingerprint(&patch), parsed, blocks))
                    })
                    .await
                }
                Err(error) => Err(error.to_string()),
            };
            this.update_in(cx, |this, window, cx| {
                this.load = None;
                match result {
                    Ok((hash, ..)) if this.patch_hash == Some(hash) => {}
                    Ok((hash, parsed, blocks)) => {
                        this.patch_hash = Some(hash);
                        this.blocks = blocks.map(Into::into);
                        this.show(parsed, window, cx);
                    }
                    Err(error) => {
                        this.patch_hash = None;
                        this.blocks = None;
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
                // 部品は先頭に戻すので、見ていたあたりの変更を出し直す。
                let line = self.visible_line(diff.read(cx));
                let reveal = line.and_then(|line| self.block_to_reveal(line));
                diff.update(cx, |diff, cx| {
                    diff.set_files([file], cx);
                    if let Some(position) = reveal {
                        diff.scroll_to_line(position, cx);
                    }
                });
                cx.notify();
            }
            (Parsed::File(file), _) => {
                let diff = cx.new(|cx| DiffState::new([file], cx).with_mode(DiffMode::Split));
                self.selection_changes = Some(Self::follow_selection(&diff, cx));
                self.set_content(Content::Diff(diff), window, cx);
            }
            (Parsed::Nothing(nothing), _) => {
                self.set_content(Content::Nothing(nothing), window, cx);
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
        let staged = SharedString::from(tr!("ステージ済み", "Staged", "스테이지됨"));
        match self.comparison.revisions() {
            Revisions::Commit { oid, parent } => (
                parent
                    .as_deref()
                    .map(|parent| short_rev(parent).to_owned().into()),
                short_rev(oid).to_owned().into(),
            ),
            Revisions::Staged => (Some("HEAD".into()), staged),
            Revisions::Unstaged => (
                match self.comparison.file().kind() {
                    ChangeKind::Untracked => None,
                    ChangeKind::Unmerged => Some(tr!("自分の側", "Ours", "현재 브랜치 쪽").into()),
                    _ => Some(staged),
                },
                tr!("作業ツリー", "Working tree", "작업 트리").into(),
            ),
        }
    }

    /// 左右の版の見出しと、変更の間を移るボタン。見出しは下の比較の左右の列に揃える。狭くてボタンが
    /// 入らないときだけ、右の見出しを左に広げる。
    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement {
        let (old_name, new_name) = self.revision_names();
        let file = self.comparison.file();
        let muted = cx.theme().muted_foreground;
        let side = |name: SharedString, path: &str| {
            h_flex()
                .flex_1()
                .gap_2()
                .px_2()
                .child(div().flex_none().child(name))
                .child(
                    // 長いパスで見出しが広がらないよう、幅の計算から外して重ねる。
                    div().relative().flex_1().self_stretch().child(
                        h_flex().absolute().inset_0().child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .child(path.to_owned()),
                        ),
                    ),
                )
        };
        let buttons = match &self.content {
            Content::Diff(diff) => Some(
                h_flex()
                    .flex_none()
                    .children(self.picked_lines_button(cx))
                    .child(change_button(
                        "previous-change",
                        IconName::ArrowUp,
                        tr!("前の変更", "Previous change", "이전 변경 사항"),
                        diff,
                        DiffState::previous_change,
                    ))
                    .child(change_button(
                        "next-change",
                        IconName::ArrowDown,
                        tr!("次の変更", "Next change", "다음 변경 사항"),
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
            .child(
                match old_name {
                    Some(name) => side(name, file.old_path().unwrap_or(file.path())),
                    None => side(tr!("なし", "None", "없음").into(), ""),
                }
                .min_w_0()
                .overflow_hidden(),
            )
            .child(side(new_name, file.path()).children(buttons))
    }

    fn render_content(&self, cx: &Context<Self>) -> AnyElement {
        let (text, color) = match &self.content {
            Content::Diff(diff) => {
                return self
                    .with_block_buttons(side_by_side(diff), cx)
                    .into_any_element();
            }
            Content::Loading => (
                tr!("読み込んでいます…", "Loading…", "불러오는 중…").into(),
                cx.theme().muted_foreground,
            ),
            Content::Nothing(nothing) => (nothing.text().into(), cx.theme().muted_foreground),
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

/// 新旧を並べた比較の見た目。
pub fn side_by_side(diff: &Entity<DiffState>) -> Diff {
    Diff::new(diff)
        // 名前は見出しとタブに出している。
        .header_visible(false)
        .hunk_separator(DiffHunkSeparator::Simple)
        .size_full()
}

/// 変更の間を移るボタン。
pub fn change_button(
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
        DiffFile::parse(patch).map_err(|error| {
            tr_format!(
                "比較を読み取れません: {error}",
                "Couldn't read the diff: {error}",
                "차이를 읽을 수 없습니다: {error}"
            )
        })?
    } else {
        Vec::new()
    };
    let Some(file) = files.into_iter().find(|file| file.path().as_ref() == name) else {
        return Ok(Parsed::Nothing(Nothing::NotComparable));
    };
    Ok(if file.is_binary() {
        Parsed::Nothing(Nothing::Binary)
    } else if file.additions() + file.deletions() == 0 {
        Parsed::Nothing(Nothing::SameContent)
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui_kit::component::diff::{DiffLineRange, DiffSide, DiffState};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds,
        WindowOptions, point, px, size,
    };

    use super::{Content, DiffView, Parsed, parse};
    use crate::git::test_repo::{commit, git, init};
    use crate::git::{Comparison, Operation, Repository, Revisions};
    use crate::git_state::GitState;
    use crate::localization::{self, Language};
    use crate::notifications::record_notices;
    use crate::settings::Settings;

    /// コミットしていない変更のうち、`path` の比較。
    fn working(repo: &Repository, revisions: Revisions, path: &str) -> Comparison {
        let snapshot = repo.snapshot(10).unwrap();
        let files = match revisions {
            Revisions::Staged => snapshot.changes().staged(),
            Revisions::Unstaged => snapshot.changes().unstaged(),
            Revisions::Commit { .. } => panic!("not a working change"),
        };
        let file = files.iter().find(|file| file.path() == path);
        Comparison::new(revisions, file.expect("changed file").clone())
    }

    fn write(dir: &Path, file: &str, contents: impl AsRef<[u8]>) {
        std::fs::write(dir.join(file), contents).unwrap();
    }

    /// 実際の `git` のパッチを読んだ結果。お知らせならその文、行を出すなら `None`。
    fn message_for(dir: &Path, side: Revisions, path: &str) -> Option<&'static str> {
        let repo = Repository::discover(dir).unwrap();
        let output = repo.patch(&working(&repo, side, path)).unwrap();
        match parse(&output, path, "text").unwrap() {
            Parsed::Nothing(nothing) => Some(nothing.text()),
            Parsed::File(file) => {
                assert_eq!(file.path().as_ref(), path);
                None
            }
        }
    }

    const BINARY: &str = "バイナリファイルの中身は比較できません";
    const NO_CONTENT_CHANGE: &str = "ファイルの中身に変更はありません";
    const NOTHING: &str = "比べられる変更はありません";

    #[test]
    fn an_empty_patch_has_nothing_to_compare() {
        assert!(matches!(
            parse("", "a.txt", "text"),
            Ok(Parsed::Nothing(nothing)) if nothing.text() == NOTHING
        ));
        assert!(matches!(
            parse("* Unmerged path a.txt\n", "a.txt", "text"),
            Ok(Parsed::Nothing(nothing)) if nothing.text() == NOTHING
        ));
    }

    #[test]
    fn a_binary_file_is_reported() {
        let dir = init();
        write(dir.path(), "blob.bin", [0, 1, 2, 0, 255]);

        assert_eq!(
            message_for(dir.path(), Revisions::Unstaged, "blob.bin"),
            Some(BINARY)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_mode_only_change_is_reported() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = init();
        std::fs::set_permissions(
            dir.path().join("README.md"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();

        assert_eq!(
            message_for(dir.path(), Revisions::Unstaged, "README.md"),
            Some(NO_CONTENT_CHANGE)
        );
    }

    #[test]
    fn a_rename_without_edits_and_an_empty_new_file_have_no_content_change() {
        let dir = init();
        git(dir.path(), &["mv", "README.md", "NEW.md"]);
        write(dir.path(), "empty.txt", "");

        assert_eq!(
            message_for(dir.path(), Revisions::Staged, "NEW.md"),
            Some(NO_CONTENT_CHANGE)
        );
        assert_eq!(
            message_for(dir.path(), Revisions::Unstaged, "empty.txt"),
            Some(NO_CONTENT_CHANGE)
        );
    }

    #[test]
    fn files_with_unusual_names_are_shown() {
        let dir = init();
        let names = [
            "日本語.txt",
            "with space.txt",
            "新しい ファイル.txt",
            "a b/c d.txt",
            "quote\"d.txt",
        ];
        std::fs::create_dir(dir.path().join("a b")).unwrap();
        for name in names {
            write(dir.path(), name, "text\n");
        }

        for name in names {
            assert_eq!(
                message_for(dir.path(), Revisions::Unstaged, name),
                None,
                "{name}"
            );
        }
    }

    #[test]
    fn deleted_and_conflicted_files_are_shown() {
        let dir = init();
        git(dir.path(), &["switch", "-q", "-c", "other"]);
        commit(dir.path(), "README.md", "theirs");
        git(dir.path(), &["switch", "-q", "main"]);
        commit(dir.path(), "README.md", "ours");
        commit(dir.path(), "gone.txt", "Add gone");
        std::fs::remove_file(dir.path().join("gone.txt")).unwrap();
        assert_eq!(
            message_for(dir.path(), Revisions::Unstaged, "gone.txt"),
            None
        );

        let repo = Repository::discover(dir.path()).unwrap();
        assert!(
            repo.run_operation(&Operation::Merge {
                rev: "other".into()
            })
            .is_err()
        );
        assert_eq!(
            message_for(dir.path(), Revisions::Unstaged, "README.md"),
            None
        );
    }

    /// `path` の未ステージの変更を比べるビューのウィンドウを開き、読み込みを終える。
    async fn open(
        cx: &mut TestAppContext,
        dir: &Path,
        path: &str,
    ) -> (AnyWindowHandle, Entity<GitState>, Entity<DiffView>) {
        cx.update(gpui_kit::init);
        let repo = Repository::discover(dir).unwrap();
        let comparison = working(&repo, Revisions::Unstaged, path);
        let git = cx.new(|cx| GitState::new(repo, cx));
        let (handle, view) = cx
            .update(|cx| {
                let git = git.clone();
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(900.), px(600.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    move |window, cx| cx.new(|cx| DiffView::new(comparison, &git, window, cx)),
                )
            })
            .await
            .expect("open test window");
        settle(cx, handle);
        (handle, git, view)
    }

    fn settle(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    fn refresh(cx: &mut TestAppContext, handle: AnyWindowHandle, git: &Entity<GitState>) {
        git.update(cx, GitState::refresh);
        settle(cx, handle);
    }

    fn diff_of(cx: &TestAppContext, view: &Entity<DiffView>) -> Entity<DiffState> {
        cx.read(|cx| match &view.read(cx).content {
            Content::Diff(diff) => diff.clone(),
            Content::Loading => panic!("still loading"),
            Content::Nothing(nothing) => panic!("{nothing:?}"),
            Content::Failed(message) => panic!("{message}"),
        })
    }

    fn message_of(cx: &TestAppContext, view: &Entity<DiffView>) -> String {
        cx.read(|cx| match &view.read(cx).content {
            Content::Nothing(nothing) => nothing.text().to_owned(),
            _ => panic!("not a message"),
        })
    }

    /// 右の版（作業ツリー）の行。
    fn new_lines(cx: &TestAppContext, view: &Entity<DiffView>) -> Vec<String> {
        let diff = diff_of(cx, view);
        cx.read(|cx| {
            diff.read(cx).files()[0]
                .source_lines()
                .filter(|(position, _)| position.side() == DiffSide::Modified)
                .map(|(_, text)| text.trim_end().to_owned())
                .collect()
        })
    }

    #[gpui_kit::test]
    async fn the_buttons_fit_in_a_narrow_split(cx: &mut TestAppContext) {
        let dir = init();
        let path = format!("{}.md", "long-name-".repeat(12));
        write(dir.path(), &path, "first\n");
        git(dir.path(), &["add", "."]);
        write(dir.path(), &path, "second\n");
        let (handle, _git, _view) = open(cx, dir.path(), &path).await;
        let mut place = |width: f32| {
            cx.simulate_window_resize(handle, size(px(width), px(600.)));
            settle(cx, handle);
            cx.update_window(handle, |_, window, _| {
                let picked = window.find("toggle-picked-lines").bounds();
                (picked.left(), window.find("next-change").bounds().right())
            })
            .unwrap()
        };

        for width in [360., 460., 900.] {
            let (left, right) = place(width);
            assert!(
                left > px(0.) && right <= px(width),
                "{width}: {left} {right}"
            );
        }
        // 広ければ、右の見出しは右の列の中に収まる。
        assert!(place(900.).0 > px(450.));
    }

    #[gpui_kit::test]
    async fn refresh_updates_the_diff_in_place(cx: &mut TestAppContext) {
        let dir = init();
        write(dir.path(), "README.md", "first\n");
        let (handle, git, view) = open(cx, dir.path(), "README.md").await;
        assert_eq!(new_lines(cx, &view), ["first"]);
        let diff = diff_of(cx, &view);

        write(dir.path(), "README.md", "second\n");
        refresh(cx, handle, &git);

        assert_eq!(new_lines(cx, &view), ["second"]);
        assert_eq!(diff_of(cx, &view), diff);
    }

    #[gpui_kit::test]
    async fn refresh_without_changes_keeps_the_diff_state(cx: &mut TestAppContext) {
        let dir = init();
        write(dir.path(), "README.md", "first\n");
        let (handle, git, view) = open(cx, dir.path(), "README.md").await;
        let diff = diff_of(cx, &view);

        refresh(cx, handle, &git);

        assert_eq!(diff_of(cx, &view), diff);
        assert_eq!(new_lines(cx, &view), ["first"]);
    }

    #[gpui_kit::test]
    async fn a_vanished_change_is_reported_and_shown_again_when_it_returns(
        cx: &mut TestAppContext,
    ) {
        let dir = init();
        write(dir.path(), "README.md", "first\n");
        let (handle, git, view) = open(cx, dir.path(), "README.md").await;

        git_checkout(dir.path());
        refresh(cx, handle, &git);
        assert_eq!(message_of(cx, &view), "このファイルの変更はなくなりました");

        // 言語を変えたら、出したままのお知らせも変わる。
        cx.update(|cx| {
            Settings::init_with_file(None, cx);
            localization::follow_settings(cx);
        });
        cx.update(|cx| Settings::set_language(Some(Language::English), cx));
        assert_eq!(message_of(cx, &view), "This file no longer has any changes");

        // 前と同じ内容に戻っても、もう一度出る。
        write(dir.path(), "README.md", "first\n");
        refresh(cx, handle, &git);
        assert_eq!(new_lines(cx, &view), ["first"]);
    }

    /// 出しているパッチの塊の、新しい版の行。
    fn block_lines(cx: &TestAppContext, view: &Entity<DiffView>) -> Option<Vec<(usize, usize)>> {
        cx.read(|cx| {
            let blocks = view.read(cx).blocks.as_ref()?;
            Some(
                blocks
                    .iter()
                    .map(|block| (block.new.start, block.new.end))
                    .collect(),
            )
        })
    }

    #[gpui_kit::test]
    async fn an_outdated_diff_stages_nothing_and_is_read_again(cx: &mut TestAppContext) {
        let dir = init();
        write(dir.path(), "README.md", "first\n");
        let (handle, git_state, view) = open(cx, dir.path(), "README.md").await;
        let notices = record_notices(&git_state, cx);
        assert_eq!(block_lines(cx, &view), Some(vec![(1, 2)]));
        write(dir.path(), "README.md", "new\nsecond\n");

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("toggle-block:new:1", cx);
        })
        .unwrap();
        settle(cx, handle);

        assert_eq!(notices.borrow().len(), 1, "{notices:?}");
        assert!(notices.borrow()[0].contains("もう一度選んでください"));
        assert_eq!(git(dir.path(), &["show", ":README.md"]), "Initial commit\n");
        assert_eq!(new_lines(cx, &view), ["new", "second"]);

        cx.update_window(handle, |_, window, cx| {
            window.click("toggle-block:new:1", cx);
        })
        .unwrap();
        settle(cx, handle);
        assert_eq!(git(dir.path(), &["show", ":README.md"]), "new\nsecond\n");
        assert_eq!(message_of(cx, &view), "このファイルの変更はなくなりました");
    }

    #[gpui_kit::test]
    async fn picking_lines_needs_a_changed_line(cx: &mut TestAppContext) {
        let dir = init();
        write(dir.path(), "README.md", "Initial commit\nnew\n");
        let (_handle, _git, view) = open(cx, dir.path(), "README.md").await;
        let diff = diff_of(cx, &view);
        let toggle = |cx: &mut TestAppContext, line| {
            diff.update(cx, |diff, cx| {
                let range = DiffLineRange::new("README.md", DiffSide::Modified, line, line);
                diff.set_selected_lines(Some(range), cx);
            });
            let result = view.update(cx, DiffView::toggle_picked_lines);
            cx.run_until_parked();
            result
        };

        assert_eq!(toggle(cx, 1), Err("選んだ行に変更がありません。"));
        assert_eq!(toggle(cx, 2), Ok(()));
        assert_eq!(
            git(dir.path(), &["show", ":README.md"]),
            "Initial commit\nnew\n"
        );
    }

    #[gpui_kit::test]
    async fn conflicted_files_offer_no_lines_to_stage(cx: &mut TestAppContext) {
        let dir = init();
        git(dir.path(), &["switch", "-q", "-c", "other"]);
        commit(dir.path(), "README.md", "theirs");
        git(dir.path(), &["switch", "-q", "main"]);
        commit(dir.path(), "README.md", "ours");
        let repo = Repository::discover(dir.path()).unwrap();
        let merge = Operation::Merge {
            rev: "other".into(),
        };
        assert!(repo.run_operation(&merge).is_err());

        let (_handle, _git, view) = open(cx, dir.path(), "README.md").await;

        assert_eq!(block_lines(cx, &view), None);
        assert!(view.update(cx, DiffView::toggle_picked_lines).is_err());
    }

    fn git_checkout(dir: &Path) {
        git(dir, &["checkout", "-q", "--", "README.md"]);
    }

    #[gpui_kit::test]
    async fn the_title_names_the_file_and_the_compared_version(cx: &mut TestAppContext) {
        let dir = init();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        write(dir.path(), "sub/new.txt", "text\n");
        let (_handle, _git, view) = open(cx, dir.path(), "sub/new.txt").await;

        cx.read(|cx| assert_eq!(view.read(cx).title().as_ref(), "new.txt（未ステージ）"));
    }
}
