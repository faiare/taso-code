//! プルリクエストの作成の、先と元のブランチと、含まれる変更。

use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TestSupportExt as _, Window, div, px,
};

use super::source::{self, Place, Problem, Push, Source};
use super::submit::Target;
use super::{Choosing, CreatePage};
use crate::git::{BranchDifference, Operation, RefKind, Revisions};
use crate::git_log::change_list::{ChangeList, ChangeListEvent, Section, SectionKind};
use crate::git_log::change_rows::ChangeLayout;
use crate::git_state::GitState;
use crate::github::visible::visible;
use crate::github::{Github, GithubEvent, RepositoryId};
use crate::localization::{plural, tr, tr_format};
use crate::{git_dialogs, git_log};

/// 変更したファイルの一覧の高さ。
const FILES_HEIGHT: f32 = 220.;

pub(super) struct Pull {
    repository: RepositoryId,
    git: Entity<GitState>,
    /// 先のブランチ。
    base: Option<String>,
    /// 元にする、手元のブランチ。
    head: Option<String>,
    draft: bool,
    /// 元のブランチの様子。Git の状態を読むまでは `None`。
    source: Option<Result<Source, Problem>>,
    /// 比べている（比べた）先と元のコミット。
    compared: Option<(String, String)>,
    difference: Difference,
    files: Entity<ChangeList>,
    _opened: Subscription,
}

enum Difference {
    /// 先のブランチを手元で追っていないので、分からない。
    Unknown,
    Reading {
        _task: Task<()>,
    },
    Failed(String),
    /// 含まれるコミットの数。
    Ready(usize),
}

impl Pull {
    pub fn new(
        repository: RepositoryId,
        github: &Entity<Github>,
        window: &mut Window,
        cx: &mut Context<CreatePage>,
    ) -> Self {
        let git = github.read(cx).git().clone();
        let files = cx.new(|cx| {
            let mut files = ChangeList::new(git.clone(), window, cx);
            files.set_layout(ChangeLayout::Tree, cx);
            files
        });
        let opened = {
            let github = github.clone();
            cx.subscribe(&files, move |_, _, event: &ChangeListEvent, cx| {
                let event = event.clone();
                github.update(cx, |_, cx| cx.emit(GithubEvent::LocalChange(event)));
            })
        };
        Self {
            repository,
            git,
            base: None,
            head: None,
            draft: false,
            source: None,
            compared: None,
            difference: Difference::Unknown,
            files,
            _opened: opened,
        }
    }

    /// 先のブランチをまだ選んでいなければ、`branch` にする。
    pub fn set_default_base(&mut self, branch: Option<String>) {
        if self.base.is_none() {
            self.base = branch;
        }
    }

    pub fn set_base(&mut self, branch: String) {
        self.base = Some(branch);
    }

    pub fn set_head(&mut self, branch: String) {
        self.head = Some(branch);
    }

    pub fn is_draft(&self) -> bool {
        self.draft
    }

    pub fn set_draft(&mut self, draft: bool) {
        self.draft = draft;
    }

    /// 先のリポジトリを指すリモートの名前。
    fn base_remote(&self, cx: &App) -> Option<String> {
        let loaded = self.git.read(cx).loaded();
        loaded
            .snapshot()
            .github_remotes()
            .iter()
            .find(|remote| {
                RepositoryId::parse(remote.repository())
                    .is_some_and(|repository| repository.is_same(&self.repository))
            })
            .map(|remote| remote.name().to_owned())
    }

    /// 先に選べるブランチ。
    pub fn bases(&self, cx: &App) -> Vec<SharedString> {
        let Some(remote) = self.base_remote(cx) else {
            return Vec::new();
        };
        let loaded = self.git.read(cx).loaded();
        source::remote_branches(loaded.snapshot(), &remote)
            .map(|(name, _)| name.to_owned().into())
            .collect()
    }

    /// 元に選べる、手元のブランチ。
    pub fn heads(&self, cx: &App) -> Vec<SharedString> {
        let loaded = self.git.read(cx).loaded();
        loaded
            .snapshot()
            .refs()
            .iter()
            .filter(|r| r.kind() == RefKind::LocalBranch)
            .map(|r| r.name().to_owned().into())
            .collect()
    }

    /// Git の状態と選んだブランチに合わせる。比べるコミットが変わったときだけ、変更を読み直す。
    pub fn follow(&mut self, window: &mut Window, cx: &mut Context<CreatePage>) {
        let git = self.git.read(cx);
        if git.full_reloads() == 0 {
            return;
        }
        let loaded = git.loaded().clone();
        let snapshot = loaded.snapshot();
        if self.head.is_none() {
            self.head = snapshot.head().branch().map(str::to_owned);
        }
        let Some(base) = self.base.clone() else {
            return;
        };
        let place = Place {
            repository: &self.repository,
            branch: &base,
        };
        let source = match &self.head {
            Some(head) => source::find(snapshot, head, place),
            None => Err(Problem::NoBranch),
        };
        let base = self
            .base_remote(cx)
            .and_then(|remote| source::remote_branch(snapshot, &remote, &base))
            .map(|base| base.oid().to_owned());
        let commits = base.zip(source.as_ref().ok().map(|source| source.oid.clone()));
        self.source = Some(source);
        if commits == self.compared && commits.is_some() {
            return;
        }
        self.compared.clone_from(&commits);
        let Some((base, head)) = commits else {
            self.difference = Difference::Unknown;
            if let Some(Ok(source)) = &self.source {
                let title = source.branch.clone();
                cx.defer_in(window, |page, window, cx| {
                    page.set_default_title(title, window, cx);
                });
            }
            return;
        };
        let reading = self.git.read(cx).branch_difference(base, head.clone(), cx);
        self.difference = Difference::Reading {
            _task: cx.spawn_in(window, async move |page, cx| {
                let result = reading.await;
                page.update_in(cx, |page, window, cx| {
                    let title = page
                        .pull
                        .as_mut()
                        .and_then(|pull| pull.compared(&head, result, cx));
                    if let Some(title) = title {
                        page.set_default_title(title, window, cx);
                    }
                    cx.notify();
                })
                .ok();
            }),
        };
    }

    /// 比べた結果を見せ、題の既定を返す。コミットが 1 つならその件名、ほかはブランチの名前。
    fn compared(
        &mut self,
        head: &str,
        result: crate::git::Result<BranchDifference>,
        cx: &mut App,
    ) -> Option<String> {
        let branch = match &self.source {
            Some(Ok(source)) => Some(source.branch.clone()),
            _ => None,
        };
        match result {
            Ok(difference) => {
                let section = Section {
                    kind: SectionKind::Commit,
                    revisions: Revisions::Commit {
                        oid: head.to_owned(),
                        parent: Some(difference.merge_base),
                    },
                    files: difference.files,
                };
                self.files
                    .update(cx, |files, cx| files.show(vec![section], cx));
                self.difference = Difference::Ready(difference.commits);
                difference.subject.or(branch)
            }
            Err(error) => {
                self.difference = Difference::Failed(error.to_string());
                branch
            }
        }
    }

    /// 作れるか。元のブランチが GitHub にないか、含まれるコミットがなければ作れない。
    pub fn is_ready(&self) -> bool {
        let is_pushed = matches!(&self.source, Some(Ok(source)) if source.push == Push::Done);
        is_pushed
            && self.base.is_some()
            && !matches!(
                self.difference,
                Difference::Ready(0) | Difference::Reading { .. }
            )
    }

    /// 作るもの。作れなければ `None`。
    pub fn target(&self) -> Option<Target> {
        let Some(Ok(source)) = &self.source else {
            return None;
        };
        if !self.is_ready() {
            return None;
        }
        Some(Target::PullRequest {
            base: self.base.clone()?,
            head_repository: source.repository.clone(),
            head: source.branch.clone(),
            draft: self.draft,
        })
    }
}

impl CreatePage {
    pub(super) fn render_branches(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(pull) = &self.pull else {
            return div().into_any_element();
        };
        let unset = || tr!("ブランチを選ぶ", "Choose a branch", "브랜치 선택").to_owned();
        let base = pull.base.clone().unwrap_or_else(unset);
        let head = pull.head.clone().unwrap_or_else(unset);
        // フォークからなら、どこのブランチかが分かるようにする。
        let head = match &pull.source {
            Some(Ok(source)) if !source.repository.is_same(&self.repository) => {
                let owner = &source.repository.owner;
                format!("{owner}:{head}")
            }
            _ => head,
        };
        v_flex()
            .gap_2()
            .text_sm()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(tr!("先", "Base", "대상"))
                    .child(self.render_chooser(Choosing::Base, base, cx))
                    .child("←")
                    .child(tr!("元", "Compare", "원본"))
                    .child(self.render_chooser(Choosing::Head, head, cx)),
            )
            .children(pull.render_push(self.sending, cx))
            .children(pull.render_difference(cx))
            .into_any_element()
    }
}

impl Pull {
    /// 元のブランチを使うのに、要ること。
    fn render_push(&self, sending: bool, cx: &App) -> Option<AnyElement> {
        let source = match self.source.as_ref()? {
            Ok(source) => source,
            Err(problem) => return Some(note("source-problem", problem_text(*problem), cx)),
        };
        let branch = visible(source.branch.clone());
        let (operation, ahead) = match &source.push {
            Push::Done => return None,
            Push::Diverged => {
                let text = tr_format!(
                    "「{branch}」は、GitHub のブランチと分かれています。取り込んでからプッシュしてください",
                    "“{branch}” has diverged from the branch on GitHub. Pull it, then push",
                    "‘{branch}’이(가) GitHub의 브랜치와 갈라졌습니다. 풀한 다음 푸시하십시오"
                );
                return Some(note("source-problem", text, cx));
            }
            Push::Needed { operation, ahead } => (operation.clone(), *ahead),
        };
        let text = match ahead {
            Some(ahead) => {
                let commits = plural(ahead, "commit", "commits");
                tr_format!(
                    "「{branch}」に、プッシュしていないコミットが {ahead} 件あります",
                    "“{branch}” has {ahead} {commits} that haven't been pushed",
                    "‘{branch}’에 푸시하지 않은 커밋이 {ahead}개 있습니다"
                )
            }
            None => tr_format!(
                "「{branch}」は、まだプッシュされていません",
                "“{branch}” hasn't been pushed yet",
                "‘{branch}’이(가) 아직 푸시되지 않았습니다"
            ),
        };
        let git = self.git.clone();
        let busy = sending || git.read(cx).running().is_some();
        Some(
            h_flex()
                .flex_wrap()
                .gap_2()
                .child(note("source-problem", text, cx))
                .child(
                    Button::new("push-source")
                        .outline()
                        .xsmall()
                        .label(tr!("プッシュ…", "Push…", "푸시…"))
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            let ahead = ahead.unwrap_or_default();
                            git_dialogs::push(git.clone(), operation.clone(), ahead, window, cx);
                        }),
                )
                .into_any_element(),
        )
    }

    /// 含まれるコミットの数と、変更したファイル。
    fn render_difference(&self, cx: &App) -> Option<AnyElement> {
        let Some(Ok(_)) = &self.source else {
            return None;
        };
        let muted = cx.theme().muted_foreground;
        Some(match &self.difference {
            Difference::Unknown => {
                let git = self.git.clone();
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(note(
                        "base-unknown",
                        tr!(
                            "先のブランチを手元に取得していないので、含まれる変更を出せません",
                            "The base branch hasn't been fetched, so the changes can't be shown",
                            "대상 브랜치를 가져오지 않아 포함된 변경 사항을 표시할 수 없습니다"
                        ),
                        cx,
                    ))
                    .child(
                        Button::new("fetch-base")
                            .outline()
                            .xsmall()
                            .label(tr!("フェッチ", "Fetch", "페치"))
                            .disabled(git.read(cx).running().is_some())
                            .on_click(move |_, _, cx| {
                                git.update(cx, |git, cx| git.run(Operation::Fetch, cx));
                            }),
                    )
                    .into_any_element()
            }
            Difference::Reading { .. } => div()
                .text_color(muted)
                .child(tr!(
                    "変更を読み込んでいます…",
                    "Loading changes…",
                    "변경 사항을 불러오는 중…"
                ))
                .into_any_element(),
            Difference::Failed(error) => note("difference-failed", error.clone(), cx),
            Difference::Ready(0) => note(
                "no-commits",
                tr!(
                    "先のブランチにないコミットがありません",
                    "There are no commits that the base branch doesn't have",
                    "대상 브랜치에 없는 커밋이 없습니다"
                ),
                cx,
            ),
            Difference::Ready(commits) => {
                let unit = plural(*commits, "commit", "commits");
                v_flex()
                    .gap_1()
                    .child(tr_format!(
                        "コミット: {commits} 件",
                        "{commits} {unit}",
                        "커밋: {commits}개"
                    ))
                    .child(
                        div()
                            // 一覧の中を、Git のツールウィンドウと同じキーで動けるようにする。
                            .key_context(git_log::CONTEXT)
                            .h(px(FILES_HEIGHT))
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded(cx.theme().radius)
                            .child(self.files.clone()),
                    )
                    .into_any_element()
            }
        })
    }
}

fn problem_text(problem: Problem) -> &'static str {
    match problem {
        Problem::NoBranch => tr!(
            "元のブランチを選んでください",
            "Choose the branch to merge from",
            "원본 브랜치를 선택하십시오"
        ),
        Problem::NoRemote => tr!(
            "プッシュできる GitHub のリモートがありません",
            "There is no GitHub remote to push to",
            "푸시할 수 있는 GitHub 원격 저장소가 없습니다"
        ),
        Problem::SameAsBase => tr!(
            "先と元が同じブランチです。ほかのブランチを選んでください",
            "Both are the same branch. Choose another branch",
            "대상과 원본이 같은 브랜치입니다. 다른 브랜치를 선택하십시오"
        ),
    }
}

/// 作る前に直すことなどの、ひとこと。
fn note(id: &'static str, text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Label)
        .test_support()
        .aria_label(text.clone())
        .text_color(cx.theme().warning)
        .child(text)
        .into_any_element()
}
