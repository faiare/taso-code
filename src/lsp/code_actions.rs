//! コードアクション（カーソルの位置で使える修正や変換）を、言語サーバーに尋ねる。
//!
//! 候補を並べるメニューと、キーを受けて尋ねるところは、エディタの部品が持つ。ここは候補を集め、
//! 選ばれたものを編集とコマンドに直すまでを行う。ディスクへの反映は `Workbench` に頼む。

mod rust_imports;

use std::collections::{HashMap, VecDeque};
use std::ops::Range as ByteRange;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;

use anyhow::{Context as _, Error, Result, bail};
use futures::FutureExt as _;
use futures::future::{Either, join_all, select};
use gpui_kit::component::input::{CodeActionProvider, EditorState, Rope};
use gpui_kit::{App, AsyncApp, Context, Entity, SharedString, Task, WeakEntity, Window};
use lsp_types::request::{CodeActionRequest, CodeActionResolveRequest, ExecuteCommand};
use lsp_types::{
    CodeAction, CodeActionCapabilityResolveSupport, CodeActionClientCapabilities,
    CodeActionContext, CodeActionKind, CodeActionKindLiteralSupport, CodeActionLiteralSupport,
    CodeActionOrCommand, CodeActionParams, CodeActionProviderCapability, CodeActionTriggerKind,
    Command, Diagnostic, ExecuteCommandParams, PartialResultParams, Range, ServerCapabilities,
    TextDocumentIdentifier, TextEdit, Uri, WorkDoneProgressParams, WorkspaceEdit,
};
use serde_json::{Value, json};

use super::cargo_checks::files_fixed;
use super::client::{AcceptedEdits, EditRequest, LanguageServer, exited};
use super::position::{self, Encoding};
use super::problems::EDITOR_ENCODING;
use super::refactoring::{TIMEOUT, ask};
use super::workspace_edit::ProjectEdit;
use super::{LanguageServers, LanguageServersEvent, Server, ServerKind, ServerView};
use crate::localization::tr;
use crate::notifications::Notice;

/// CSS のサーバーが、クライアントに実行させるコマンド。引数は、ファイル・版・編集。
const CSS_EDIT: &str = "_css.applyCodeAction";

/// サーバーに宣言する、扱えること。使えない候補は出さないので、`disabled` は引き受けない。
pub(super) fn client_capabilities() -> CodeActionClientCapabilities {
    let kinds = [
        CodeActionKind::EMPTY,
        CodeActionKind::QUICKFIX,
        CodeActionKind::REFACTOR,
        CodeActionKind::REFACTOR_EXTRACT,
        CodeActionKind::REFACTOR_INLINE,
        CodeActionKind::REFACTOR_REWRITE,
        CodeActionKind::SOURCE,
        CodeActionKind::SOURCE_ORGANIZE_IMPORTS,
        CodeActionKind::SOURCE_FIX_ALL,
    ];
    CodeActionClientCapabilities {
        code_action_literal_support: Some(CodeActionLiteralSupport {
            code_action_kind: CodeActionKindLiteralSupport {
                value_set: kinds.iter().map(|kind| kind.as_str().to_owned()).collect(),
            },
        }),
        is_preferred_support: Some(true),
        data_support: Some(true),
        resolve_support: Some(CodeActionCapabilityResolveSupport {
            properties: vec!["edit".into(), "command".into()],
        }),
        ..CodeActionClientCapabilities::default()
    }
}

/// サーバーがコードアクションについて宣言した能力。
#[derive(Clone, Default)]
pub(super) struct ActionSupport {
    /// `textDocument/codeAction` に答える。
    answers: bool,
    /// 編集を後から尋ねられる（`codeAction/resolve`）。
    resolves: bool,
    /// インポートの整理に答えるかもしれない。種類を宣言しないサーバーには、尋ねてみる。
    organizes: bool,
    /// サーバーが実行するコマンド。これにないものは、クライアントが実装するもの。
    commands: Vec<String>,
}

impl ActionSupport {
    pub fn declared(capabilities: &ServerCapabilities) -> Self {
        let (answers, resolves, kinds) = match &capabilities.code_action_provider {
            None => (false, false, None),
            Some(CodeActionProviderCapability::Simple(answers)) => (*answers, false, None),
            Some(CodeActionProviderCapability::Options(options)) => (
                true,
                options.resolve_provider == Some(true),
                options.code_action_kinds.as_ref(),
            ),
        };
        let organizes = kinds.is_none_or(|kinds| {
            kinds
                .iter()
                .any(|kind| *kind == CodeActionKind::SOURCE || organizes_imports(kind))
        });
        Self {
            answers,
            resolves,
            organizes: answers && organizes,
            commands: capabilities
                .execute_command_provider
                .as_ref()
                .map_or_default(|provider| provider.commands.clone()),
        }
    }

    fn runs(&self, command: &Command) -> bool {
        self.commands.contains(&command.command)
    }

    /// 答えの 1 つを候補にする。使えないものなら `None`。
    fn candidate(&self, answer: CodeActionOrCommand) -> Option<Candidate> {
        let (action, unresolved) = match answer {
            CodeActionOrCommand::Command(command) => (from_command(command), false),
            CodeActionOrCommand::CodeAction(action) => {
                let unresolved = self.resolves && action.edit.is_none();
                (action, unresolved)
            }
        };
        let runnable = action
            .command
            .as_ref()
            .is_none_or(|command| self.runs(command));
        let does_something = action.edit.is_some() || action.command.is_some() || unresolved;
        (action.disabled.is_none() && runnable && does_something)
            .then_some(Candidate { action, unresolved })
    }
}

#[derive(Debug)]
struct Candidate {
    action: CodeAction,
    /// 編集を `codeAction/resolve` で尋ねる。
    unresolved: bool,
}

impl Candidate {
    /// 並べる順。問題を直すもの、その中でもサーバーの勧めるものを先にする。
    fn rank(&self) -> u8 {
        let kind = self.action.kind.as_ref().map_or("", CodeActionKind::as_str);
        let fixes = kind == "quickfix"
            || kind.starts_with("quickfix.")
            || (kind.is_empty() && self.action.diagnostics.is_some());
        match (fixes, self.action.is_preferred == Some(true)) {
            (true, true) => 0,
            (true, false) => 1,
            (false, _) => 2,
        }
    }
}

/// コマンドだけの答えを、候補の形に揃える。
fn from_command(command: Command) -> CodeAction {
    let title = command.title.clone();
    match css_edit(&command) {
        // CSS のサーバーは、診断を直すものしか返さない。
        Some(edit) => CodeAction {
            title,
            kind: Some(CodeActionKind::QUICKFIX),
            edit: Some(edit),
            ..CodeAction::default()
        },
        None => CodeAction {
            title,
            command: Some(command),
            ..CodeAction::default()
        },
    }
}

fn css_edit(command: &Command) -> Option<WorkspaceEdit> {
    if command.command != CSS_EDIT {
        return None;
    }
    let [uri, _version, edits] = command.arguments.as_deref()? else {
        return None;
    };
    let uri: Uri = serde_json::from_value(uri.clone()).ok()?;
    let edits: Vec<TextEdit> = serde_json::from_value(edits.clone()).ok()?;
    file_edit(&uri, &edits)
}

/// 1 つのファイルの編集。`Uri` をキーにする `changes` でなく、並びで持つ。
fn file_edit(uri: &Uri, edits: &[TextEdit]) -> Option<WorkspaceEdit> {
    serde_json::from_value(json!({"documentChanges": [{
        "textDocument": {"uri": uri, "version": null},
        "edits": edits,
    }]}))
    .ok()
}

/// `view` の診断のうち、`range`（エディタの単位）に重なるもの。位置は、サーバーの単位に戻す。
fn overlapping(
    view: &ServerView,
    text: &Rope,
    range: Range,
    encoding: Encoding,
) -> Vec<Diagnostic> {
    let to_server = |position| {
        let offset = position::from_lsp(text, position, EDITOR_ENCODING);
        position::to_lsp(text, offset, encoding)
    };
    let mut found: Vec<Diagnostic> = Vec::new();
    for shown in view.published.iter().chain(&view.pulled) {
        if shown.range.start > range.end || shown.range.end < range.start {
            continue;
        }
        let mut diagnostic = (**shown).clone();
        diagnostic.range = Range::new(to_server(shown.range.start), to_server(shown.range.end));
        if !found.contains(&diagnostic) {
            found.push(diagnostic);
        }
    }
    found
}

/// メニューに出した候補。
pub struct OfferedAction {
    kind: ServerKind,
    server: Rc<LanguageServer>,
    encoding: Encoding,
    support: ActionSupport,
    /// 尋ねたファイルと、尋ねたときの、サーバーに見せているファイルの版。
    path: PathBuf,
    versions: HashMap<PathBuf, i32>,
    /// 位置が古く、使えない（[`LanguageServers::outdated_files`]）。
    outdated: bool,
    candidate: Candidate,
}

impl OfferedAction {
    pub fn title(&self) -> &str {
        &self.candidate.action.title
    }
}

/// 最後にメニューに出した候補。部品には番号だけを渡し、選ばれたらここから引く。
#[derive(Default)]
pub(super) struct Offers {
    next: u64,
    shown: HashMap<u64, Rc<OfferedAction>>,
}

impl Offers {
    fn replace(&mut self, actions: Vec<OfferedAction>) -> Vec<CodeAction> {
        self.shown.clear();
        actions
            .into_iter()
            .map(|action| {
                let id = self.next;
                self.next += 1;
                let item = CodeAction {
                    title: action.title().to_owned(),
                    data: Some(json!(id)),
                    ..CodeAction::default()
                };
                self.shown.insert(id, Rc::new(action));
                item
            })
            .collect()
    }

    fn take(&mut self, item: &CodeAction) -> Option<Rc<OfferedAction>> {
        let id = item.data.as_ref().and_then(Value::as_u64)?;
        self.shown.remove(&id)
    }
}

/// 選ばれた候補の、行うこと。`edit` を済ませてから `command` を実行する。
pub struct ActionPlan {
    pub edit: Option<ProjectEdit>,
    pub command: Option<Command>,
}

/// インポートの整理か。TypeScript 7 は、下位の種類（`source.organizeImports.ts`）で答える。
fn organizes_imports(kind: &CodeActionKind) -> bool {
    kind.as_str()
        .strip_prefix(CodeActionKind::SOURCE_ORGANIZE_IMPORTS.as_str())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// サーバーが実行しているコマンド。これを持っている間だけ、サーバーの求める編集を受け入れる。
pub struct RunningCommand {
    kind: ServerKind,
    encoding: Encoding,
    edits: AcceptedEdits,
    answer: Pin<Box<dyn Future<Output = Result<Option<Value>>>>>,
    /// 答えが届いた。
    finished: Option<Result<()>>,
    /// 最後に渡した編集が届いたときの版。
    versions: HashMap<PathBuf, i32>,
    /// 前の編集を行っている間に届いた編集と、そのときの版。
    queued: VecDeque<(EditRequest, HashMap<PathBuf, i32>)>,
    /// 編集を反映し終えた後の版。
    latest: HashMap<PathBuf, i32>,
}

impl RunningCommand {
    /// サーバーが次に求める編集。コマンドが終わったら `None`。
    pub async fn next_edit(&mut self, cx: &AsyncApp) -> Result<Option<EditRequest>> {
        if let Some((edit, versions)) = self.queued.pop_front() {
            self.versions = versions;
            return Ok(Some(edit));
        }
        self.versions.clone_from(&self.latest);
        if self.finished.is_none() {
            let timeout = cx.background_executor().timer(TIMEOUT);
            let event = select(self.edits.next(), &mut self.answer);
            match select(event, timeout.fuse()).await {
                Either::Left((Either::Left((Some(edit), _)), _)) => return Ok(Some(edit)),
                Either::Left((Either::Left((None, _)), _)) => return Err(exited()),
                Either::Left((Either::Right((answer, _)), _)) => {
                    self.finished = Some(answer.map(|_| ()));
                }
                Either::Right(_) => bail!(tr!(
                    "言語サーバーが時間内に答えませんでした",
                    "The language server didn't respond in time",
                    "언어 서버가 제시간에 응답하지 않았습니다"
                )),
            }
        }
        // 答えより先に求められた編集は、すべて届いている。
        if let Some(edit) = self.edits.received() {
            return Ok(Some(edit));
        }
        self.finished.take().unwrap_or(Ok(())).map(|()| None)
    }
}

/// エディタの部品が候補を尋ね、選ばれたものを渡してくる受け口。
pub(super) struct ActionSource {
    pub servers: WeakEntity<LanguageServers>,
}

impl CodeActionProvider for ActionSource {
    fn id(&self) -> SharedString {
        "language-servers".into()
    }

    fn code_actions(
        &self,
        state: Entity<EditorState>,
        range: ByteRange<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<CodeAction>>> {
        self.servers
            .update(cx, |servers, cx| servers.list_actions(&state, range, cx))
            .unwrap_or_else(|error| Task::ready(Err(error)))
    }

    /// エディタの更新の中で呼ばれるので、エディタには触れない。
    fn perform_code_action(
        &self,
        _: Entity<EditorState>,
        action: CodeAction,
        _: bool,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<()>> {
        Task::ready(self.servers.update(cx, |servers, cx| {
            if let Some(action) = servers.offers.take(&action) {
                cx.emit(LanguageServersEvent::ApplyAction(action));
            }
        }))
    }
}

/// サーバーに送った問い合わせ。
struct Asking<F> {
    /// 尋ねたサーバーごとの答え。
    answers: Vec<F>,
    /// 準備の終わっていないサーバーがあり、尋ねられなかった。
    preparing: bool,
}

/// サーバーの答えをまとめたもの。
struct Gathered {
    offered: Vec<OfferedAction>,
    /// 位置が古いので除いた候補があった。
    outdated: bool,
    /// 最初の失敗。
    failure: Option<Error>,
}

fn gathered(answers: Vec<Result<Vec<OfferedAction>>>) -> Gathered {
    let mut offered = Vec::new();
    let mut failure = None;
    for answer in answers {
        match answer {
            Ok(more) => offered.extend(more),
            Err(error) => failure = failure.or(Some(error)),
        }
    }
    let answered = offered.len();
    offered.retain(|action| !action.outdated);
    Gathered {
        outdated: offered.len() < answered,
        offered,
        failure,
    }
}

impl LanguageServers {
    /// `kind` のサーバーに見せているファイルのうち、`cargo check` が調べた後に本文が変わったもの。
    /// これを書き換える rustc の修正は、別の行を壊しうる。
    fn outdated_files(&self, kind: ServerKind, cx: &App) -> Vec<PathBuf> {
        if kind != ServerKind::RustAnalyzer {
            return Vec::new();
        }
        self.documents
            .iter()
            .filter(|document| document.is_shown_to(kind))
            .filter(|document| {
                let text = document.editor.read(cx).value();
                !self.cargo_checks.describe(&document.path, &text)
            })
            .map(|document| document.path.clone())
            .collect()
    }

    /// `editor` の `range`（バイト）で使える候補を、見せているサーバーのうち `asks` に合うものに
    /// 尋ねる。`only` があれば、その種類だけを求める。
    fn ask_actions(
        &self,
        editor: &Entity<EditorState>,
        range: &ByteRange<usize>,
        only: Option<&CodeActionKind>,
        asks: fn(&ActionSupport) -> bool,
        cx: &Context<Self>,
    ) -> Asking<impl Future<Output = Result<Vec<OfferedAction>>> + use<>> {
        let Some(document) = self
            .documents
            .iter()
            .find(|document| document.editor == *editor)
        else {
            return Asking {
                answers: Vec::new(),
                preparing: false,
            };
        };
        let text = editor.read(cx).text().clone();
        let shown = Range::new(
            position::to_lsp(&text, range.start, EDITOR_ENCODING),
            position::to_lsp(&text, range.end, EDITOR_ENCODING),
        );
        let mut answers = Vec::new();
        let mut preparing = false;
        for view in &document.views {
            let running = match self.servers.get(&view.kind) {
                Some(Server::Running(running)) if running.is_ready() => running,
                Some(Server::Running(_) | Server::Starting | Server::Downloading) => {
                    preparing = true;
                    continue;
                }
                _ => continue,
            };
            if view.provider.is_none() || !asks(&running.actions) {
                continue;
            }
            let encoding = running.encoding;
            let params = CodeActionParams {
                text_document: TextDocumentIdentifier {
                    uri: document.uri.clone(),
                },
                range: Range::new(
                    position::to_lsp(&text, range.start, encoding),
                    position::to_lsp(&text, range.end, encoding),
                ),
                context: CodeActionContext {
                    diagnostics: overlapping(view, &text, shown, encoding),
                    only: only.map(|kind| vec![kind.clone()]),
                    trigger_kind: Some(CodeActionTriggerKind::INVOKED),
                },
                work_done_progress_params: WorkDoneProgressParams::default(),
                partial_result_params: PartialResultParams::default(),
            };
            let (kind, support) = (view.kind, running.actions.clone());
            let (server, versions) = (running.server.clone(), self.versions(kind));
            let path = document.path.clone();
            // 待つ間に新しい結果が届いても、答えは前のものかもしれないので、尋ねる前に調べる。
            let outdated = self.outdated_files(kind, cx);
            let cx = cx.to_async();
            answers.push(async move {
                let answer = ask::<CodeActionRequest>(&server, &params, &cx).await?;
                let offered = answer.unwrap_or_default().into_iter().filter_map(|answer| {
                    let candidate = support.candidate(answer)?;
                    let is_outdated =
                        files_fixed(&candidate.action).any(|path| outdated.contains(&path));
                    Some(OfferedAction {
                        kind,
                        server: server.clone(),
                        encoding,
                        outdated: is_outdated,
                        candidate,
                        support: support.clone(),
                        path: path.clone(),
                        versions: versions.clone(),
                    })
                });
                anyhow::Ok(offered.collect::<Vec<_>>())
            });
        }
        Asking { answers, preparing }
    }

    /// `editor` の `range`（バイト）で使える候補を、見せているすべてのサーバーに尋ねる。候補が
    /// なければ、理由を知らせて空を返す。
    fn list_actions(
        &mut self,
        editor: &Entity<EditorState>,
        range: ByteRange<usize>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<CodeAction>>> {
        if !self.documents.iter().any(|it| it.editor == *editor) {
            return Task::ready(Ok(Vec::new()));
        }
        let asking = self.ask_actions(editor, &range, None, |support| support.answers, cx);
        if asking.answers.is_empty() {
            cx.emit(nothing_to_ask(asking.preparing));
            return Task::ready(Ok(Vec::new()));
        }
        let text = editor.read(cx).text().clone();
        let editor = editor.clone();
        cx.spawn(async move |this, cx| {
            let answers = join_all(asking.answers).await;
            this.update(cx, |this, cx| {
                // 待っている間に編集するかカーソルを動かしたら、もう要らない。
                let state = editor.read(cx);
                if *state.text() != text || state.selected_range() != range {
                    return Vec::new();
                }
                let Gathered {
                    mut offered,
                    outdated,
                    failure,
                } = gathered(answers);
                if offered.is_empty() {
                    cx.emit(match failure {
                        None if outdated => only_outdated(),
                        failure => nothing_offered(failure),
                    });
                }
                offered.sort_by_key(|action| action.candidate.rank());
                this.offers.replace(offered)
            })
        })
    }

    /// `editor` のファイルのインポートを整理する操作を尋ねる。なければ、理由を知らせて `None`。
    ///
    /// 複数のサーバーが答えたら、先に並ぶサーバーのものを使う（同じ所を重ねて書き換えないため）。
    pub fn organize_imports(
        &mut self,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) -> Task<Option<Rc<OfferedAction>>> {
        if self.documents.iter().any(|document| {
            let mut views = document.views.iter();
            document.editor == *editor && views.any(|view| view.kind == ServerKind::RustAnalyzer)
        }) {
            return self.organize_rust_imports(editor, cx);
        }
        let text = editor.read(cx).text().clone();
        let kind = CodeActionKind::SOURCE_ORGANIZE_IMPORTS;
        let organizes: fn(&ActionSupport) -> bool = |support| support.organizes;
        let asking = self.ask_actions(editor, &(0..text.len()), Some(&kind), organizes, cx);
        let preparing = asking.preparing;
        if asking.answers.is_empty() {
            cx.emit(cannot_organize(preparing));
            return Task::ready(None);
        }
        let editor = editor.clone();
        cx.spawn(async move |this, cx| {
            let answers = join_all(asking.answers).await;
            this.update(cx, |_, cx| {
                if *editor.read(cx).text() != text {
                    cx.emit(edited_while_organizing());
                    return None;
                }
                let Gathered {
                    offered, failure, ..
                } = gathered(answers);
                // `only` を見ずに、ほかの種類も答えるサーバーがある。
                let found = offered.into_iter().find(|action| {
                    let kind = action.candidate.action.kind.as_ref();
                    kind.is_some_and(organizes_imports)
                });
                if found.is_none() {
                    cx.emit(match failure {
                        None if preparing => cannot_organize(true),
                        failure => nothing_to_organize(failure),
                    });
                }
                found.map(Rc::new)
            })
            .ok()
            .flatten()
        })
    }

    /// 選ばれた候補の行うことを決める。編集がまだなければ、サーバーに尋ねる。
    pub fn plan_action(
        action: Rc<OfferedAction>,
        cx: &mut Context<Self>,
    ) -> Task<Result<ActionPlan>> {
        cx.spawn(async move |this, cx| {
            this.update(cx, |this, _| this.check_current(&action))??;
            let chosen = if action.candidate.unresolved {
                ask::<CodeActionResolveRequest>(&action.server, &action.candidate.action, cx)
                    .await?
            } else {
                action.candidate.action.clone()
            };
            this.update(cx, |this, _| {
                this.check_current(&action)?;
                let edit = chosen
                    .edit
                    .map(|edit| {
                        let mut project = ProjectEdit::new(this.root.clone(), Vec::new());
                        project.add(edit, action.encoding)?;
                        this.check_unedited(action.kind, &action.versions, &project)?;
                        anyhow::Ok(project)
                    })
                    .transpose()?;
                // 後から付いてきた、サーバーの実行しないコマンドは、編集があればなくてもよい。
                let command = chosen
                    .command
                    .filter(|command| action.support.runs(command));
                if edit.is_none() && command.is_none() {
                    bail!(tr!(
                        "言語サーバーが、行うことを答えませんでした",
                        "The language server returned nothing to apply",
                        "언어 서버가 적용할 내용을 반환하지 않았습니다"
                    ));
                }
                Ok(ActionPlan { edit, command })
            })?
        })
    }

    /// 候補を出してから、サーバーも、尋ねたファイルの中身も変わっていないことを確かめる。
    fn check_current(&self, action: &OfferedAction) -> Result<()> {
        let same_server = matches!(
            self.servers.get(&action.kind),
            Some(Server::Running(running)) if Rc::ptr_eq(&running.server, &action.server)
        );
        let now = self.versions(action.kind);
        if !same_server || now.get(&action.path) != action.versions.get(&action.path) {
            bail!(tr!(
                "候補を出した後にファイルが変わりました。もう一度行ってください",
                "The file changed after the actions were listed. Try again",
                "목록을 표시한 후 파일이 변경되었습니다. 다시 시도하세요"
            ));
        }
        Ok(())
    }

    /// `action` を出したサーバーに、`command` を実行させる。
    pub fn run_command(&self, action: &OfferedAction, command: Command) -> Result<RunningCommand> {
        let edits = action.server.accept_edits().context(tr!(
            "前に選んだ操作が終わっていません",
            "The previous action is still running",
            "이전에 선택한 작업이 아직 끝나지 않았습니다"
        ))?;
        let answer = action
            .server
            .request::<ExecuteCommand>(&ExecuteCommandParams {
                command: command.command,
                arguments: command.arguments.unwrap_or_default(),
                work_done_progress_params: WorkDoneProgressParams::default(),
            });
        Ok(RunningCommand {
            kind: action.kind,
            encoding: action.encoding,
            edits,
            answer: Box::pin(answer),
            finished: None,
            versions: HashMap::new(),
            queued: VecDeque::new(),
            latest: self.versions(action.kind),
        })
    }

    /// 実行しているコマンドのために、サーバーが求めた編集。
    pub fn requested_edit(
        &self,
        running: &RunningCommand,
        edit: WorkspaceEdit,
    ) -> Result<ProjectEdit> {
        let mut project = ProjectEdit::new(self.root.clone(), Vec::new());
        project.add(edit, running.encoding)?;
        self.check_unedited(running.kind, &running.versions, &project)?;
        Ok(project)
    }

    /// 求められた編集を、エディタにも反映し終えた。すでに届いている編集は、前の中身に対するもの。
    pub fn edit_applied(&self, running: &mut RunningCommand) {
        while let Some(edit) = running.edits.received() {
            running.queued.push_back((edit, running.latest.clone()));
        }
        running.latest = self.versions(running.kind);
    }
}

fn still_preparing() -> &'static str {
    tr!(
        "言語サーバーを準備しています。終わってから、もう一度行ってください。",
        "The language server is still getting ready. Try again when it's done.",
        "언어 서버를 준비하고 있습니다. 완료된 후 다시 시도하세요."
    )
}

/// 候補を尋ねられるサーバーがないことの知らせ。
fn nothing_to_ask(preparing: bool) -> Notice {
    Notice::info(if preparing {
        still_preparing()
    } else {
        tr!(
            "このファイルの言語サーバーは、修正や変換の候補を出せません。",
            "The language server for this file doesn't provide code actions.",
            "이 파일의 언어 서버는 코드 작업을 제공하지 않습니다."
        )
    })
}

/// 候補がなかったことの知らせ。`failure` は、尋ねるのに失敗した理由。
fn nothing_offered(failure: Option<Error>) -> Notice {
    match failure {
        Some(error) => Notice::error(error.to_string()).title(tr!(
            "修正や変換の候補を調べられません",
            "Couldn't get code actions",
            "코드 작업을 가져올 수 없습니다"
        )),
        None => Notice::info(tr!(
            "ここで使える修正や変換の候補はありません。",
            "No code actions available here.",
            "여기에서 사용할 수 있는 코드 작업이 없습니다."
        )),
    }
}

/// 候補が、位置の古い rustc の修正だけだったことの知らせ。
fn only_outdated() -> Notice {
    Notice::info(tr!(
        "編集する前の cargo check による修正しかないため、使えません。保存した後の cargo check が\
         終わってから、もう一度行ってください。",
        "The only fixes here come from a cargo check that ran before your edits. Save the file \
         and try again when cargo check is done.",
        "편집하기 전의 cargo check에서 나온 수정만 있어 사용할 수 없습니다. 저장 후 cargo \
         check가 완료되면 다시 시도하세요."
    ))
}

/// インポートの整理を尋ねられるサーバーがないことの知らせ。
fn cannot_organize(preparing: bool) -> Notice {
    Notice::info(if preparing {
        still_preparing()
    } else {
        tr!(
            "このファイルの言語サーバーは、インポートの整理に対応していません。",
            "The language server for this file can't organize imports.",
            "이 파일의 언어 서버는 import 정리를 지원하지 않습니다."
        )
    })
}

/// 整理の操作が返ってこなかったことの知らせ。`failure` は、尋ねるのに失敗した理由。
fn nothing_to_organize(failure: Option<Error>) -> Notice {
    match failure {
        Some(error) => Notice::error(error.to_string()).title(tr!(
            "インポートを整理できません",
            "Couldn't organize imports",
            "import를 정리할 수 없습니다"
        )),
        None => Notice::info(tr!(
            "整理するインポートはありません。",
            "There are no imports to organize.",
            "정리할 import가 없습니다."
        )),
    }
}

fn edited_while_organizing() -> Notice {
    Notice::warning(tr!(
        "整理の方法を調べている間に編集されたため、何も変えませんでした。もう一度行ってください。",
        "The file was edited in the meantime, so its imports weren't organized. Try again.",
        "그동안 파일이 편집되어 import를 정리하지 않았습니다. 다시 시도하세요."
    ))
}
