//! issue・プルリクエストを作るタブ。
//!
//! 書いた文は、作れるまで残す。送っている間にタブを閉じても、送るのは止めない。

mod form;
mod pull;
mod source;
mod submit;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IndexPath, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncApp, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _,
    WeakEntity, Window, div, px, rems,
};

use super::client::{self, Failure};
use super::fields::{Field, FieldPicker, fields_of};
use super::visible::visible;
use super::{CONTEXT, Github, GithubEvent, ItemKind, Refresh, RepositoryId};
use crate::localization::{self, tr, tr_format};
use crate::notifications::Notice;
use form::{Form, Template};
use pull::Pull;
use submit::{Created, Draft, Target};

/// 本文の欄の高さ。
const BODY_HEIGHT: f32 = 280.;

pub struct CreatePage {
    repository: RepositoryId,
    kind: ItemKind,
    github: Entity<Github>,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    /// 自動で入れた題と本文。これと違えば、利用者が書いたもの。
    default_title: String,
    default_body: String,
    form: Loading,
    /// 使っている雛形の名前。
    template: Option<String>,
    /// 雛形の既定を決めたか。読み直しでは、選んだものと書いた文に触らない。
    chose_default: bool,
    /// プルリクエストだけが持つもの。
    pull: Option<Pull>,
    pickers: Vec<(Field, Entity<FieldPicker>)>,
    /// 開いている一覧。
    choosing: Option<(Choosing, Entity<CommandState>)>,
    sending: bool,
    /// 作れなかった理由。
    failure: Option<Failure>,
    focus_handle: FocusHandle,
    _git_changes: Option<Subscription>,
}

/// リポジトリの設定の読み込み。
enum Loading {
    Reading { _task: Task<()> },
    Failed(Failure),
    Ready(Form),
}

/// 一覧から 1 つ選ぶもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choosing {
    Base,
    Head,
    Template,
}

impl Choosing {
    fn id(self) -> &'static str {
        match self {
            Self::Base => "choose-base",
            Self::Head => "choose-head",
            Self::Template => "choose-template",
        }
    }
}

impl CreatePage {
    pub fn new(
        repository: RepositoryId,
        kind: ItemKind,
        github: Entity<Github>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            localization::set_placeholder(&mut input, title_label, window, cx);
            input
        });
        let body = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx);
            localization::set_placeholder(&mut input, body_placeholder, window, cx);
            input
        });
        let git = github.read(cx).git().clone();
        let pull = (kind == ItemKind::PullRequest)
            .then(|| Pull::new(repository.clone(), &github, window, cx));
        // 手元のブランチは、プルリクエストだけが使う。
        let git_changes = pull.is_some().then(|| {
            cx.observe_in(&git, window, |this, _, window, cx| {
                this.follow_branches(window, cx);
            })
        });
        let trust = github.read(cx).trust().clone();
        let pickers = fields_of(kind)
            .iter()
            .map(|field| {
                let picker = cx.new(|_| {
                    FieldPicker::new(*field, repository.clone(), trust.clone(), Vec::new())
                });
                (*field, picker)
            })
            .collect();
        let mut this = Self {
            repository,
            kind,
            github,
            title,
            body,
            default_title: String::new(),
            default_body: String::new(),
            form: Loading::Reading {
                _task: Task::ready(()),
            },
            template: None,
            chose_default: false,
            pull,
            pickers,
            choosing: None,
            sending: false,
            failure: None,
            focus_handle: cx.focus_handle(),
            _git_changes: git_changes,
        };
        this.load(window, cx);
        this
    }

    /// タブに出す名前。
    pub fn title(&self) -> SharedString {
        match self.kind {
            ItemKind::Issue => tr!("issue の作成", "New issue", "이슈 만들기"),
            ItemKind::PullRequest => tr!(
                "プルリクエストの作成",
                "New pull request",
                "풀 리퀘스트 만들기"
            ),
        }
        .into()
    }

    /// 閉じると失う、書きかけの文があるか。
    pub fn has_draft(&self, cx: &App) -> bool {
        self.sending
            || *self.title.read(cx).value() != *self.default_title
            || *self.body.read(cx).value() != *self.default_body
    }

    fn form(&self) -> Option<&Form> {
        match &self.form {
            Loading::Ready(form) => Some(form),
            Loading::Reading { .. } | Loading::Failed(_) => None,
        }
    }

    /// 雛形や既定のブランチを読む。書いた文は変えない。
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = client::send(
            form::request(&self.repository, self.kind),
            self.github.read(cx).trust(),
            cx,
        );
        self.form = Loading::Reading {
            _task: cx.spawn_in(window, async move |this, cx| {
                let result = answer
                    .await
                    .and_then(|data| Form::parse(&data).ok_or_else(Failure::unreadable));
                this.update_in(cx, |this, window, cx| this.loaded(result, window, cx))
                    .ok();
            }),
        };
        self.update_pickers(cx);
        cx.notify();
    }

    fn loaded(
        &mut self,
        result: client::Result<Form>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(form) => {
                if let Some(pull) = &mut self.pull {
                    pull.set_default_base(form.default_branch.clone());
                    for (field, picker) in &self.pickers {
                        if *field == Field::Reviewers {
                            let viewer = form.viewer.clone();
                            picker.update(cx, |picker, cx| picker.exclude(viewer, cx));
                        }
                    }
                }
                // どの雛形を使うかは、2 つ以上あれば選ばせる。プルリクエストは、GitHub と同じく最初のものを使う。
                let template = (form.templates.len() == 1
                    || (self.kind == ItemKind::PullRequest && !form.templates.is_empty()))
                .then_some(0);
                self.form = Loading::Ready(form);
                self.update_pickers(cx);
                let first = !std::mem::replace(&mut self.chose_default, true);
                if first && template.is_some() && !self.has_draft(cx) {
                    self.use_template(template, window, cx);
                }
                self.follow_branches(window, cx);
            }
            Err(failure) => self.form = Loading::Failed(failure),
        }
        cx.notify();
    }

    fn refresh(&mut self, _: &Refresh, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sending {
            self.load(window, cx);
        }
    }

    /// 項目を選べるかを、権限と送っている間かに合わせる。
    fn update_pickers(&self, cx: &mut Context<Self>) {
        let disabled = self.sending || !self.form().is_some_and(|form| form.can_triage);
        for (_, picker) in &self.pickers {
            picker.update(cx, |picker, cx| picker.set_disabled(disabled, cx));
        }
    }

    /// 本文を雛形 `ix` のものに替える。`None` なら空にする。
    fn use_template(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let template = ix
            .and_then(|ix| self.form()?.templates.get(ix).cloned())
            .unwrap_or_default();
        self.template = ix.map(|_| template.name.clone());
        let Template {
            title,
            body,
            labels,
            assignees,
            ..
        } = template;
        if self.kind == ItemKind::Issue {
            self.set_default_title(title, window, cx);
            if self.form().is_some_and(|form| form.can_triage) {
                for (field, picker) in &self.pickers {
                    let choices = match field {
                        Field::Labels => labels.clone(),
                        Field::Assignees => assignees.clone(),
                        Field::Reviewers => continue,
                    };
                    picker.update(cx, |picker, cx| picker.set_selected(choices, cx));
                }
            }
        }
        self.body.update(cx, |input, cx| {
            input.set_value(body.clone(), window, cx);
        });
        self.default_body = body;
        cx.notify();
    }

    /// 雛形を選ぶ。書いた本文が消えるなら、先に確かめる。
    fn choose_template(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if *self.body.read(cx).value() == *self.default_body {
            self.use_template(ix, window, cx);
            return;
        }
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .title(tr!(
                    "書いた本文を、雛形に置き換えますか？",
                    "Replace what you wrote with the template?",
                    "작성한 본문을 템플릿으로 바꾸시겠습니까?"
                ))
                .confirm()
                .ok_text(tr!("置き換える", "Replace", "바꾸기"))
                .cancel_text(tr!("キャンセル", "Cancel", "취소"))
                .on_ok(move |_, window, cx| {
                    this.update(cx, |this, cx| this.use_template(ix, window, cx))
                        .ok();
                    true
                })
        });
    }

    /// 利用者が題を書いていなければ、`title` を入れる。
    fn set_default_title(&mut self, title: String, window: &mut Window, cx: &mut Context<Self>) {
        if title == self.default_title || *self.title.read(cx).value() != *self.default_title {
            return;
        }
        self.title.update(cx, |input, cx| {
            input.set_value(title.clone(), window, cx);
        });
        self.default_title = title;
    }

    /// ブランチの様子に合わせて、含まれる変更を読み直す。
    fn follow_branches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 送っている間は、送ったものと違うものを見せない。
        if let Some(pull) = &mut self.pull
            && !self.sending
        {
            pull.follow(window, cx);
        }
        cx.notify();
    }

    /// 一覧を開くか、閉じる。
    fn show_choices(
        &mut self,
        choosing: Option<Choosing>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.choosing = choosing.map(|choosing| {
            let state = cx.new(|cx| CommandState::new(window, cx));
            state.read(cx).focus_handle(cx).focus(window, cx);
            (choosing, state)
        });
        cx.notify();
    }

    /// 開いている一覧に並べる名前。
    fn choices(&self, choosing: Choosing, cx: &App) -> Vec<SharedString> {
        match (choosing, &self.pull) {
            (Choosing::Base, Some(pull)) => pull.bases(cx),
            (Choosing::Head, Some(pull)) => pull.heads(cx),
            (Choosing::Template, _) => std::iter::once(no_template().into())
                .chain(
                    self.form()
                        .into_iter()
                        .flat_map(|form| &form.templates)
                        .map(|template| template.name.clone().into()),
                )
                .collect(),
            (Choosing::Base | Choosing::Head, None) => Vec::new(),
        }
    }

    fn choose(
        &mut self,
        choosing: Choosing,
        row: usize,
        name: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_choices(None, window, cx);
        match (choosing, &mut self.pull) {
            (Choosing::Template, _) => self.choose_template(row.checked_sub(1), window, cx),
            (Choosing::Base, Some(pull)) => pull.set_base(name.to_string()),
            (Choosing::Head, Some(pull)) => pull.set_head(name.to_string()),
            (Choosing::Base | Choosing::Head, None) => {}
        }
        self.follow_branches(window, cx);
    }

    /// いま作れるか。描くたびに呼ぶので、本文を読まない（読むと、全文を複製する）。
    fn can_create(&self, cx: &App) -> bool {
        !self.sending
            && self.form().is_some()
            && !self.title.read(cx).value().trim().is_empty()
            && self.pull.as_ref().is_none_or(Pull::is_ready)
    }

    /// 作るもの。まだ作れなければ `None`。
    fn draft(&self, cx: &App) -> Option<Draft> {
        if !self.can_create(cx) {
            return None;
        }
        let form = self.form()?;
        let target = match &self.pull {
            Some(pull) => pull.target()?,
            None => Target::Issue {
                template: self.template.clone().filter(|_| !form.can_triage),
            },
        };
        let fields = self
            .pickers
            .iter()
            .map(|(field, picker)| (*field, picker.read(cx).selected().to_vec()))
            .filter(|(_, choices)| form.can_triage && !choices.is_empty())
            .collect();
        Some(Draft {
            repository: self.repository.clone(),
            repository_id: form.repository_id.clone(),
            title: self.title.read(cx).value().trim().to_owned(),
            body: self.body.read(cx).value().to_string(),
            target,
            fields,
        })
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.draft(cx) else {
            return;
        };
        self.sending = true;
        self.failure = None;
        self.update_pickers(cx);
        cx.notify();
        let github = self.github.clone();
        let trust = github.read(cx).trust().clone();
        // 画面を閉じても、ラベルなどを付け終えるまで続ける。
        cx.spawn(async move |this, cx| {
            let failure = match submit::create(draft, &trust, cx).await {
                Ok(created) => {
                    announce(&github, created, cx);
                    // このタブは閉じられる。それまでの間に、もう一度作らせない。
                    return;
                }
                Err(failure) => failure,
            };
            let text = failure.text();
            let shown = this.update(cx, |this, cx| {
                this.sending = false;
                this.failure = Some(failure);
                this.update_pickers(cx);
                cx.notify();
            });
            if shown.is_err() {
                github.update(cx, |_, cx| {
                    let notice = Notice::error(text).title(not_created());
                    cx.emit(GithubEvent::Notice(notice));
                });
            }
        })
        .detach();
    }

    /// 1 つ選ぶ一覧の付いたボタン。
    fn render_chooser(
        &self,
        choosing: Choosing,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> Popover {
        let this = cx.entity().downgrade();
        let open = self
            .choosing
            .as_ref()
            .filter(|(open, _)| *open == choosing)
            .map(|(_, state)| state.clone());
        let popover = Popover::new(SharedString::from(format!("{}-popover", choosing.id())))
            .p_0()
            .w(px(360.))
            .open(open.is_some())
            .on_open_change({
                let this = this.clone();
                move |open, window, cx| {
                    this.update(cx, |this, cx| {
                        this.show_choices(open.then_some(choosing), window, cx);
                    })
                    .ok();
                }
            })
            .trigger(
                Button::new(choosing.id())
                    .outline()
                    .small()
                    .label(visible(label))
                    .dropdown_caret(true)
                    .disabled(self.sending),
            );
        match open {
            Some(state) => popover.child(choice_list(
                &state,
                choosing,
                self.choices(choosing, cx),
                this,
            )),
            None => popover,
        }
    }

    /// 雛形の選択と、フォーム形式の雛形の案内。
    fn render_templates(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.form()?;
        let chooser = (!form.templates.is_empty()).then(|| {
            let name = self
                .template
                .clone()
                .unwrap_or_else(|| no_template().to_owned());
            h_flex()
                .gap_2()
                .child(tr!("雛形", "Template", "템플릿"))
                .child(self.render_chooser(Choosing::Template, name, cx))
        });
        let forms = form.has_forms.then(|| {
            let RepositoryId { owner, name } = &self.repository;
            let url = format!("https://github.com/{owner}/{name}/issues/new/choose");
            h_flex()
                .flex_wrap()
                .gap_2()
                .text_color(cx.theme().muted_foreground)
                .child(tr!(
                    "このリポジトリには、フォーム形式の雛形があります。フォームは GitHub で開いてください。",
                    "This repository has issue forms. Open them on GitHub.",
                    "이 저장소에는 양식 템플릿이 있습니다. 양식은 GitHub에서 여십시오."
                ))
                .child(
                    Button::new("open-issue-forms")
                        .outline()
                        .xsmall()
                        .label(open_on_github())
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
        });
        if chooser.is_none() && forms.is_none() {
            return None;
        }
        Some(
            v_flex()
                .gap_2()
                .text_sm()
                .children(forms)
                .children(chooser)
                .into_any_element(),
        )
    }

    fn render_loading(&self, cx: &App) -> Option<impl IntoElement> {
        matches!(self.form, Loading::Reading { .. }).then(|| {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(tr!(
                    "リポジトリの設定を読み込んでいます…",
                    "Loading repository settings…",
                    "저장소 설정을 불러오는 중…"
                ))
        })
    }

    /// 設定を読めなかった理由。
    fn render_load_failure(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Loading::Failed(failure) = &self.form else {
            return None;
        };
        Some(
            v_flex()
                .items_center()
                .child(super::guidance::failure(failure, cx).h_auto())
                .child(
                    Button::new("reload-form")
                        .outline()
                        .small()
                        .label(tr!("読み直す", "Refresh", "새로 고침"))
                        .on_click(cx.listener(|this, _, window, cx| this.load(window, cx))),
                )
                .into_any_element(),
        )
    }

    /// 作れなかった理由。
    fn render_failure(&self, cx: &App) -> Option<AnyElement> {
        let failure = self.failure.as_ref()?;
        let text = failure.text();
        // 送った後に通信が切れたときは、作れたかどうかが分からない。
        let caution = matches!(failure, Failure::Other(_)).then(|| {
            tr!(
                "通信に失敗したときは、作られていることがあります。もう一度作る前に、GitHub で確かめてください。",
                "If the connection failed, it may have been created. Check GitHub before trying again.",
                "통신에 실패한 경우 이미 만들어졌을 수 있습니다. 다시 만들기 전에 GitHub에서 확인하십시오."
            )
        });
        Some(
            v_flex()
                .id("create-failure")
                .role(Role::Alert)
                .test_support()
                .aria_label(text.clone())
                .gap_1()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(not_created())
                .child(text)
                .children(caution.map(|text| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(text)
                }))
                .into_any_element(),
        )
    }

    fn render_fields(&self, cx: &App) -> AnyElement {
        let note = self
            .form()
            .is_some_and(|form| !form.can_triage)
            .then(|| {
                tr!(
                    "このリポジトリでは、ラベルや担当などを付ける権限がありません",
                    "You don't have permission to set labels, assignees, or reviewers in this repository",
                    "이 저장소에서 라벨이나 담당자 등을 설정할 권한이 없습니다"
                )
            });
        v_flex()
            .gap_1()
            .children(note.map(|note| {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(note)
            }))
            .children(self.pickers.iter().map(|(_, picker)| picker.clone()))
            .into_any_element()
    }

    fn render_submit(&self, cx: &mut Context<Self>) -> AnyElement {
        let label = match (self.sending, self.kind) {
            (true, _) => tr!("作成しています…", "Creating…", "만드는 중…"),
            (false, ItemKind::Issue) => tr!("issue を作成", "Create issue", "이슈 만들기"),
            (false, ItemKind::PullRequest) => tr!(
                "プルリクエストを作成",
                "Create pull request",
                "풀 리퀘스트 만들기"
            ),
        };
        let draft = self.pull.as_ref().map(|pull| {
            Checkbox::new("create-as-draft")
                .small()
                .label(tr!(
                    "下書きとして作成",
                    "Create as draft",
                    "초안으로 만들기"
                ))
                .checked(pull.is_draft())
                .disabled(self.sending)
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    if let Some(pull) = &mut this.pull {
                        pull.set_draft(*checked);
                    }
                    cx.notify();
                }))
        });
        h_flex()
            .gap_3()
            .child(
                Button::new("create-item")
                    .primary()
                    .small()
                    .label(label)
                    .loading(self.sending)
                    .disabled(!self.can_create(cx))
                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
            )
            .children(draft)
            .into_any_element()
    }
}

/// 作れたことを各画面に伝え、付けられなかったものを知らせる。
fn announce(github: &Entity<Github>, created: Created, cx: &mut AsyncApp) {
    let Created { id, missed } = created;
    let number = id.number;
    github.update(cx, |github, cx| {
        cx.emit(GithubEvent::Created(id.clone()));
        cx.emit(GithubEvent::Changed(id));
        if missed.is_empty() {
            // 信頼を取り消していると詳細が開かないので、作れたことが分からない。
            if !github.trust().is_valid() {
                cx.emit(GithubEvent::Notice(Notice::success(tr_format!(
                    "#{number} を作りました",
                    "Created #{number}",
                    "#{number}을(를) 만들었습니다"
                ))));
            }
            return;
        }
        let reasons: Vec<String> = missed
            .iter()
            .map(|(field, failure)| format!("{}: {}", field.title(), failure.text()))
            .collect();
        let title = tr_format!(
            "#{number} を作りましたが、設定できなかった項目があります",
            "Created #{number}, but some fields couldn't be set",
            "#{number}을(를) 만들었지만 설정하지 못한 항목이 있습니다"
        );
        let notice = Notice::warning(reasons.join("\n")).title(title);
        cx.emit(GithubEvent::Notice(notice));
    });
}

/// 名前から 1 つ選ぶ、検索できる一覧。
fn choice_list(
    state: &Entity<CommandState>,
    choosing: Choosing,
    names: Vec<SharedString>,
    page: WeakEntity<CreatePage>,
) -> Command {
    let items: Vec<CommandItem> = names
        .iter()
        .map(|name| CommandItem::new().label(visible(name.clone())))
        .collect();
    Command::new(state)
        .items(items)
        .bordered(false)
        .max_h(rems(20.))
        .placeholder(match choosing {
            Choosing::Base | Choosing::Head => {
                tr!("ブランチを検索", "Search branches", "브랜치 검색")
            }
            Choosing::Template => tr!("雛形を検索", "Search templates", "템플릿 검색"),
        })
        .empty(|_, _, cx| {
            div()
                .py_4()
                .text_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(tr!("見つかりません", "Nothing found", "찾을 수 없습니다"))
        })
        .on_confirm(move |index: IndexPath, window, cx| {
            if let Some(name) = names.get(index.row) {
                page.update(cx, |page, cx| {
                    page.choose(choosing, index.row, name, window, cx);
                })
                .ok();
            }
        })
}

fn title_label() -> &'static str {
    tr!("題", "Title", "제목")
}

fn body_label() -> &'static str {
    tr!("説明", "Description", "설명")
}

fn body_placeholder() -> &'static str {
    tr!(
        "説明（マークダウン）",
        "Description (Markdown)",
        "설명(마크다운)"
    )
}

fn no_template() -> &'static str {
    tr!("雛形を使わない", "No template", "템플릿 사용 안 함")
}

fn open_on_github() -> &'static str {
    tr!("GitHub で開く", "Open on GitHub", "GitHub에서 열기")
}

fn not_created() -> &'static str {
    tr!(
        "作成できませんでした",
        "Couldn't create it",
        "만들지 못했습니다"
    )
}

impl Focusable for CreatePage {
    /// 開いたら、すぐ題を打てるようにする。
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.title.focus_handle(cx)
    }
}

impl Render for CreatePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let branches = self.pull.is_some().then(|| self.render_branches(cx));
        let RepositoryId { owner, name } = &self.repository;
        div()
            .id("github-create")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::refresh))
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(900.))
                    .p_4()
                    .gap_3()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{owner}/{name}")),
                    )
                    .children(self.render_loading(cx))
                    .children(self.render_load_failure(cx))
                    .children(branches)
                    .children(self.render_templates(cx))
                    .child(
                        Input::new(&self.title)
                            .disabled(self.sending)
                            .aria_label(title_label()),
                    )
                    .child(
                        Textarea::new(&self.body)
                            .h(px(BODY_HEIGHT))
                            .disabled(self.sending)
                            .aria_label(body_label()),
                    )
                    .child(self.render_fields(cx))
                    .children(self.render_failure(cx))
                    .child(self.render_submit(cx)),
            )
    }
}

#[cfg(test)]
mod tests;
