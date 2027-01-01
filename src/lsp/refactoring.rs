//! 名前の変更と、ファイルを移したときの参照の書き換えを、言語サーバーに尋ねる。
//!
//! ここでは編集を集めるだけで、ディスクには書かない。サーバーごとの違いは次のとおり。
//!
//! - TypeScript: 移す前に尋ねる。移すものごとに独立に答えるので、[`moved_imports`] でまとめる。
//!   開いているファイルのプロジェクトしか調べないので、移すファイルを一時的に見せる。vtsls は
//!   `willRenameFiles` に答えないので、中の tsserver に直接尋ねる。
//! - rust-analyzer: 移す前に尋ねる。モジュールのファイルの名前の変更だけに答え、別の
//!   ディレクトリへの移動には答えない。
//! - php-taso-lsp: 移す前に、移すものすべてを 1 度に尋ねる（一緒に移すファイルの間の参照も
//!   書き換えるため）。書き換えられない参照は、サーバーが `window/showMessage` で知らせてくる。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::{Either, select};
use gpui_kit::component::input::{EditorState, Rope, RopeExt as _};
use gpui_kit::{App, AppContext as _, AsyncApp, Context, Entity, Task, WeakEntity};
use lsp_types::notification::{DidCloseTextDocument, DidOpenTextDocument};
use lsp_types::request::{ExecuteCommand, PrepareRenameRequest, Rename, Request, WillRenameFiles};
use lsp_types::{
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, ExecuteCommandParams, FileRename,
    Position, Range, RenameFilesParams, RenameParams, TextDocumentIdentifier, TextDocumentItem,
    TextDocumentPositionParams, TextEdit, Uri, WorkDoneProgressParams,
};
use serde::Deserialize;
use serde_json::json;

use super::client::{ContentModified, LanguageServer};
use super::file_requests::FileFeatures;
use super::moved_imports::{self, FileEdits};
use super::position::{self, Encoding};
use super::workspace_edit::{Move, ProjectEdit, text_edits};
use super::{LanguageServers, Running, Server, ServerKind, laravel, servers, uri, vue};
use crate::document;
use crate::file_ops::display_name;
use crate::languages;
use crate::localization::{tr, tr_format};

/// サーバーの準備や答えを待つ上限。
pub(super) const TIMEOUT: Duration = Duration::from_mins(1);

/// 内容が変わったと断られたときに、尋ね直す回数。
const RETRIES: usize = 3;

/// 移すディレクトリの中を調べる、ファイルとディレクトリの数の上限。
const SURVEY_LIMIT: usize = 20_000;

/// 移すディレクトリの中で、調べないディレクトリ。
const SKIPPED: [&str; 4] = [".git", "node_modules", "target", "vendor"];

/// エディタで名前を変えるか、使用箇所を探すもの。
#[derive(Clone)]
pub struct Symbol {
    pub(super) kind: ServerKind,
    pub(super) editor: Entity<EditorState>,
    /// 名前の始まり（バイト）。
    start: usize,
    pub name: String,
}

impl Symbol {
    /// `editor` のカーソルの位置の、`kind` の言語での名前。
    pub(super) fn at_cursor(
        kind: ServerKind,
        editor: &Entity<EditorState>,
        cx: &App,
    ) -> Option<Self> {
        let state = editor.read(cx);
        let range = name_range(state.text(), state.cursor(), kind)?;
        Some(Self {
            kind,
            editor: editor.clone(),
            start: range.start,
            name: state.text().slice(range).to_string(),
        })
    }

    /// 名前の始まりの位置。編集されて、そこに名前がなくなっていれば `None`。
    pub(super) fn position(&self, encoding: Encoding, cx: &App) -> Option<Position> {
        let text = self.editor.read(cx).text();
        let end = self.start + self.name.len();
        let unchanged = text.to_string().get(self.start..end) == Some(self.name.as_str());
        unchanged.then(|| position::to_lsp(text, self.start, encoding))
    }
}

/// ファイルを移すときに行うこと。
pub struct MovePlan {
    /// 移すのと一緒に行う編集。
    pub edit: ProjectEdit,
    /// 参照を書き換えられない理由。
    pub warnings: Vec<String>,
}

/// 使える状態のサーバー。
pub(super) struct Connection {
    pub(super) server: Rc<LanguageServer>,
    pub(super) encoding: Encoding,
    will_rename: bool,
    pub(super) finds_references: bool,
    pub(super) file_features: FileFeatures,
}

enum Readiness {
    Ready(Connection),
    Wait(oneshot::Receiver<()>),
    Unavailable,
}

/// 移すものの中の、言語ごとのファイル。
#[derive(Default)]
struct Survey {
    /// 移すものの番号と、その中の 1 つのファイル。
    vue: Vec<(usize, PathBuf)>,
    typescript: Vec<(usize, PathBuf)>,
    rust: Vec<(usize, PathBuf)>,
    php: Vec<(usize, PathBuf)>,
}

impl LanguageServers {
    /// `editor` のカーソルの位置の名前。名前を変えられる言語でないか、名前がなければ `None`。
    pub fn symbol_at_cursor(&self, editor: &Entity<EditorState>, cx: &App) -> Option<Symbol> {
        let document = self
            .documents
            .iter()
            .find(|document| document.editor == *editor)?;
        let kind = self
            .kinds_at_cursor(document, cx)
            .into_iter()
            .find(|kind| renames_symbols(*kind))?;
        Symbol::at_cursor(kind, editor, cx)
    }

    /// `symbol` の名前を変えられるかを尋ねる。変えられなければ、答えは理由のエラーになる。
    ///
    /// 先に尋ねられないサーバーと、準備の終わっていないサーバーでは `None`（名前を入れる前に
    /// 待たせないため。変えられないことは [`Self::rename_symbol`] で分かる）。
    pub fn prepare_rename(&self, symbol: &Symbol, cx: &App) -> Option<Task<Result<()>>> {
        let Some(Server::Running(running)) = self.servers.get(&symbol.kind) else {
            return None;
        };
        if !running.prepares_rename || !running.is_ready() {
            return None;
        }
        let document = self
            .documents
            .iter()
            .find(|document| document.editor == symbol.editor)?;
        let params = TextDocumentPositionParams {
            text_document: TextDocumentIdentifier {
                uri: document.uri.clone(),
            },
            position: symbol.position(running.encoding, cx)?,
        };
        let server = running.server.clone();
        Some(cx.spawn(async move |cx| {
            ask::<PrepareRenameRequest>(&server, &params, cx)
                .await?
                .map(drop)
                .context(tr!(
                    "ここにある名前は変えられません",
                    "The name here can't be changed",
                    "여기에 있는 이름은 바꿀 수 없습니다"
                ))
        }))
    }

    /// `symbol` の名前を `new_name` に変える編集を尋ねる。
    pub fn rename_symbol(
        symbol: Symbol,
        new_name: &str,
        cx: &mut Context<Self>,
    ) -> Task<Result<ProjectEdit>> {
        let kind = symbol.kind;
        let new_name = complete_name(kind, &symbol.name, new_name);
        cx.spawn(async move |this, cx| {
            let path = this.update(cx, |this, _| {
                this.documents
                    .iter()
                    .find(|document| document.editor == symbol.editor)
                    .map(|document| document.path.clone())
            })?;
            let path = path.context(tr!(
                "ファイルが閉じられました",
                "The file was closed",
                "파일이 닫혔습니다"
            ))?;
            let connection = Self::connect(&this, kind, &path, cx).await?;
            let (versions, position, root) = this
                .update(cx, |this, cx| {
                    let position = symbol.position(connection.encoding, cx)?;
                    Some((this.versions(kind), position, this.root.clone()))
                })?
                .context(tr!(
                    "待っている間にファイルが編集されました。もう一度行ってください",
                    "The file was edited in the meantime. Try again",
                    "기다리는 동안 파일이 편집되었습니다. 다시 시도하세요"
                ))?;
            let uri = uri::from_path(&path).context(tr!(
                "パスを URI にできません",
                "The path can't be converted to a URI",
                "경로를 URI로 변환할 수 없습니다"
            ))?;
            let answer = ask::<Rename>(
                &connection.server,
                &RenameParams {
                    text_document_position: TextDocumentPositionParams {
                        text_document: TextDocumentIdentifier { uri },
                        position,
                    },
                    new_name,
                    work_done_progress_params: WorkDoneProgressParams::default(),
                },
                cx,
            )
            .await?;
            let mut edit = ProjectEdit::new(root, Vec::new());
            if let Some(answer) = answer {
                edit.add(answer, connection.encoding)?;
            }
            // rust-analyzer は、モジュールの名前を変えるとファイルの名前の変更だけを答える。参照の
            // 編集は、続けて `willRenameFiles` で尋ねさせる。
            if kind == ServerKind::RustAnalyzer && !edit.renames().is_empty() {
                let params = rename_files(edit.renames())?;
                if let Some(answer) =
                    ask::<WillRenameFiles>(&connection.server, &params, cx).await?
                {
                    edit.add(answer, connection.encoding)?;
                }
            }
            this.update(cx, |this, _| this.check_unedited(kind, &versions, &edit))??;
            Ok(edit)
        })
    }

    /// `moves` を移すときの、参照の書き換えを尋ねる。まだ移さずに呼ぶ。尋ねられなければ、
    /// 移すだけの編集と、その理由を返す。
    pub fn plan_move(&mut self, moves: Vec<Move>, cx: &mut Context<Self>) -> Task<MovePlan> {
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let (moves, survey) = cx
                .background_spawn({
                    let root = root.clone();
                    async move {
                        let moves = with_module_dirs(moves);
                        let survey = survey(&moves, &root);
                        (moves, survey)
                    }
                })
                .await;
            let mut plan = MovePlan {
                edit: ProjectEdit::new(root, moves.clone()),
                warnings: Vec::new(),
            };
            let scripts = this
                .update(cx, |this, _| {
                    this.by_script_server(survey.vue, survey.typescript)
                })
                .unwrap_or_default();
            for (kind, samples) in scripts {
                if let Err(error) =
                    Self::add_typescript(&this, kind, &moves, samples, &mut plan.edit, cx).await
                {
                    plan.warnings.push(format!("TypeScript: {error:#}"));
                }
            }
            if !survey.rust.is_empty()
                && let Err(error) =
                    Self::add_rust(&this, &moves, &survey.rust, &mut plan.edit, cx).await
            {
                plan.warnings.push(format!("Rust: {error:#}"));
            }
            if !survey.php.is_empty()
                && let Err(error) =
                    Self::add_php(&this, &moves, &survey.php, &mut plan.edit, cx).await
            {
                plan.warnings.push(format!("PHP: {error:#}"));
            }
            plan
        })
    }

    /// 移すものの中の Vue と TypeScript のファイルを、参照を尋ねるサーバーごとに分ける。
    ///
    /// Vue のプラグインを入れた vtsls は、TypeScript のファイルへの参照も Vue のファイルの中まで
    /// 調べられるので、Vue のプロジェクトですでに動いているときは、そちらに尋ねる。Vue のファイルも
    /// 移すなら、すべてをそちらに尋ねる（答えは組ごとにまとめるので、分けると、一緒に移すファイルの
    /// 間の参照が食い違う）。
    fn by_script_server(
        &self,
        vue: Vec<(usize, PathBuf)>,
        typescript: Vec<(usize, PathBuf)>,
    ) -> Vec<(ServerKind, Vec<(usize, PathBuf)>)> {
        let runs_vue = matches!(
            self.servers.get(&ServerKind::VueTypeScript),
            Some(Server::Running(_))
        );
        let moves_vue = !vue.is_empty();
        let (mut with_plugin, mut plain) = (vue, Vec::new());
        for (ix, path) in typescript {
            if with_plugin.iter().any(|(other, _)| *other == ix) {
                continue;
            }
            let knows_vue = moves_vue
                || servers::typescript_kind(&path, &self.root) == ServerKind::VueTypeScript
                || (runs_vue && vue::uses_vue(&path, &self.root));
            if knows_vue {
                with_plugin.push((ix, path));
            } else {
                plain.push((ix, path));
            }
        }
        [
            (ServerKind::VueTypeScript, with_plugin),
            (ServerKind::TypeScript, plain),
        ]
        .into_iter()
        .filter(|(_, samples)| !samples.is_empty())
        .collect()
    }

    async fn add_typescript(
        this: &WeakEntity<Self>,
        kind: ServerKind,
        moves: &[Move],
        samples: Vec<(usize, PathBuf)>,
        edit: &mut ProjectEdit,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let connection = Self::connect(this, kind, &samples[0].1, cx).await?;
        let versions = this.update(cx, |this, _| this.versions(kind))?;
        let shown = Self::show_temporarily(this, &connection, &samples, cx).await?;
        let moves: Vec<Move> = samples.iter().map(|(ix, _)| moves[*ix].clone()).collect();
        let mut answers = Vec::with_capacity(moves.len());
        for step in &moves {
            let answer = if connection.will_rename {
                let params = rename_files(std::slice::from_ref(step))?;
                ask::<WillRenameFiles>(&connection.server, &params, cx)
                    .await
                    .and_then(|answer| answer.map_or_else(|| Ok(Vec::new()), text_edits))
            } else {
                ask_tsserver(&connection.server, step, cx).await
            };
            answers.push(answer);
        }
        for uri in shown {
            connection
                .server
                .notify::<DidCloseTextDocument>(&DidCloseTextDocumentParams {
                    text_document: TextDocumentIdentifier { uri },
                });
        }
        let answers = answers.into_iter().collect::<Result<Vec<_>>>()?;
        let mut found = ProjectEdit::new(this.update(cx, |this, _| this.root.clone())?, Vec::new());
        for (path, edits) in moved_imports::merge(&moves, answers) {
            found.add_file(path, edits, connection.encoding)?;
        }
        this.update(cx, |this, _| this.check_unedited(kind, &versions, &found))??;
        edit.absorb(found);
        Ok(())
    }

    /// 開いていない `samples` を、ディレクトリごとに 1 つ `didOpen` で見せる。見せたものを返す。
    async fn show_temporarily(
        this: &WeakEntity<Self>,
        connection: &Connection,
        samples: &[(usize, PathBuf)],
        cx: &mut AsyncApp,
    ) -> Result<Vec<Uri>> {
        let open: BTreeSet<PathBuf> = this.update(cx, |this, _| {
            this.documents
                .iter()
                .map(|document| document.path.clone())
                .collect()
        })?;
        let mut dirs = BTreeSet::new();
        let closed: Vec<PathBuf> = samples
            .iter()
            .map(|(_, path)| path)
            .filter(|path| dirs.insert(path.parent()) && !open.contains(*path))
            .cloned()
            .collect();
        let files = cx
            .background_spawn(async move {
                closed
                    .into_iter()
                    .filter_map(|path| {
                        let text = document::load(&path).ok()?;
                        Some((uri::from_path(&path)?, path, text))
                    })
                    .collect::<Vec<_>>()
            })
            .await;
        Ok(files
            .into_iter()
            .map(|(uri, path, text)| {
                connection
                    .server
                    .notify::<DidOpenTextDocument>(&DidOpenTextDocumentParams {
                        text_document: TextDocumentItem {
                            uri: uri.clone(),
                            language_id: servers::language_id(
                                &path,
                                languages::language_for(&path),
                            )
                            .to_owned(),
                            version: 0,
                            text,
                        },
                    });
                uri
            })
            .collect())
    }

    async fn add_rust(
        this: &WeakEntity<Self>,
        moves: &[Move],
        files: &[(usize, PathBuf)],
        edit: &mut ProjectEdit,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let kind = ServerKind::RustAnalyzer;
        let (in_place, elsewhere): (Vec<_>, Vec<_>) = files
            .iter()
            .partition(|(ix, _)| moves[*ix].from.parent() == moves[*ix].to.parent());
        if let Some((_, first)) = in_place.first() {
            let connection = Self::connect(this, kind, first, cx).await?;
            let asked: Vec<Move> = in_place.iter().map(|(ix, _)| moves[*ix].clone()).collect();
            Self::add_will_rename(this, kind, &connection, &asked, edit, cx).await?;
        }
        if !elsewhere.is_empty() {
            bail!(tr!(
                "rust-analyzer は、別のディレクトリへの移動では参照を書き換えません。mod の宣言などを直してください",
                "rust-analyzer doesn't update references when a file moves to another directory. Fix the mod declarations and paths yourself",
                "rust-analyzer는 다른 디렉터리로 이동할 때 참조를 업데이트하지 않습니다. mod 선언 등을 직접 수정하세요"
            ));
        }
        Ok(())
    }

    async fn add_php(
        this: &WeakEntity<Self>,
        moves: &[Move],
        files: &[(usize, PathBuf)],
        edit: &mut ProjectEdit,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let connection = Self::connect(this, ServerKind::Php, &files[0].1, cx).await?;
        let asked: Vec<Move> = files.iter().map(|(ix, _)| moves[*ix].clone()).collect();
        Self::add_will_rename(this, ServerKind::Php, &connection, &asked, edit, cx).await
    }

    /// `asked` を移す前に行う編集を 1 度に尋ね、`edit` に足す。
    async fn add_will_rename(
        this: &WeakEntity<Self>,
        kind: ServerKind,
        connection: &Connection,
        asked: &[Move],
        edit: &mut ProjectEdit,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let versions = this.update(cx, |this, _| this.versions(kind))?;
        let params = rename_files(asked)?;
        let answer = ask::<WillRenameFiles>(&connection.server, &params, cx).await?;
        let mut found = ProjectEdit::new(this.update(cx, |this, _| this.root.clone())?, Vec::new());
        if let Some(answer) = answer {
            found.add(answer, connection.encoding)?;
        }
        this.update(cx, |this, _| this.check_unedited(kind, &versions, &found))??;
        edit.absorb(found);
        Ok(())
    }

    /// `kind` のサーバーを使えるようになるまで待つ。起動していなければ、`file` を見せるときと
    /// 同じように起動する。
    pub(super) async fn connect(
        this: &WeakEntity<Self>,
        kind: ServerKind,
        file: &Path,
        cx: &mut AsyncApp,
    ) -> Result<Connection> {
        Self::connect_when(this, kind, file, Running::is_ready, cx).await
    }

    /// [`Self::connect`] と同じ。ただし、起動したサーバーを、`is_ready` になれば使う。
    pub(super) async fn connect_when(
        this: &WeakEntity<Self>,
        kind: ServerKind,
        file: &Path,
        is_ready: fn(&Running) -> bool,
        cx: &mut AsyncApp,
    ) -> Result<Connection> {
        let mut timeout = cx.background_executor().timer(TIMEOUT).fuse();
        let name = kind.name();
        loop {
            match this.update(cx, |this, cx| this.readiness(kind, file, is_ready, cx))? {
                Readiness::Ready(connection) => {
                    // 知らせている途中の変更を、尋ねるより先に届ける。
                    if let Some(told) = this.update(cx, |this, _| this.changes_told(kind))? {
                        told.await.ok();
                    }
                    return Ok(connection);
                }
                Readiness::Unavailable => bail!(tr_format!(
                    "{name} を使えません",
                    "{name} is unavailable",
                    "{name}을(를) 사용할 수 없습니다"
                )),
                // 知らせる側は、送らずに捨てる。
                Readiness::Wait(changed) => {
                    if let Either::Right(_) = select(changed, &mut timeout).await {
                        bail!(tr_format!(
                            "{name} の準備が終わりません",
                            "{name} is taking too long to get ready",
                            "{name}의 준비가 끝나지 않습니다"
                        ));
                    }
                }
            }
        }
    }

    fn readiness(
        &mut self,
        kind: ServerKind,
        file: &Path,
        is_ready: fn(&Running) -> bool,
        cx: &mut Context<Self>,
    ) -> Readiness {
        match self.servers.get(&kind) {
            None => {
                let mut kinds = self.kinds_for(file, cx);
                kinds.retain(|kind| !self.servers.contains_key(kind));
                if !kinds.contains(&kind) {
                    return Readiness::Unavailable;
                }
                self.start(kinds, file.to_path_buf(), cx);
            }
            Some(Server::Running(running)) if is_ready(running) => {
                return Readiness::Ready(Connection {
                    server: running.server.clone(),
                    encoding: running.encoding,
                    will_rename: running.will_rename,
                    finds_references: running.finds_references,
                    file_features: running.file_features.clone(),
                });
            }
            Some(Server::Running(_) | Server::Starting | Server::Downloading) => {}
            Some(Server::Offered(_) | Server::Unavailable) => return Readiness::Unavailable,
        }
        Readiness::Wait(self.wait_for_readiness())
    }

    /// `kind` のサーバーに見せているファイルの、送った内容の版。
    pub(super) fn versions(&self, kind: ServerKind) -> HashMap<PathBuf, i32> {
        self.documents
            .iter()
            .filter_map(|document| {
                let view = document.views.iter().find(|view| view.kind == kind)?;
                Some((document.path.clone(), view.version))
            })
            .collect()
    }

    /// 尋ねたとき（`before`）から、`edit` の変えるファイルが編集されていないことを確かめる。
    pub(super) fn check_unedited(
        &self,
        kind: ServerKind,
        before: &HashMap<PathBuf, i32>,
        edit: &ProjectEdit,
    ) -> Result<()> {
        let now = self.versions(kind);
        for path in edit.paths() {
            if let (Some(before), Some(now)) = (before.get(path), now.get(path))
                && before != now
            {
                let name = display_name(path);
                bail!(tr_format!(
                    "調べている間に {name} が編集されました。もう一度行ってください",
                    "{name} was edited in the meantime. Try again",
                    "확인하는 동안 {name}이(가) 편집되었습니다. 다시 시도하세요"
                ));
            }
        }
        Ok(())
    }
}

/// 名前を変える Rust のモジュールのファイル（`foo.rs`）に、子のモジュールのディレクトリ（`foo/`）の
/// 名前の変更を足す。残すと、子のモジュールが見つからなくなる。
fn with_module_dirs(moves: Vec<Move>) -> Vec<Move> {
    let dirs: Vec<Option<Move>> = moves
        .iter()
        .map(|step| {
            let is_module = |path: &Path| path.extension().is_some_and(|ext| ext == "rs");
            let dir = Move {
                from: step.from.with_extension(""),
                to: step.to.with_extension(""),
            };
            let wanted = is_module(&step.from)
                && is_module(&step.to)
                && step.from.parent() == step.to.parent()
                && step.from.is_file()
                && dir.from.is_dir()
                && !dir.to.exists()
                && !moves.iter().any(|other| other.from == dir.from);
            wanted.then_some(dir)
        })
        .collect();
    dirs.into_iter()
        .zip(moves)
        .flat_map(|(dir, step)| dir.into_iter().chain([step]))
        .collect()
}

fn renames_symbols(kind: ServerKind) -> bool {
    match kind {
        ServerKind::RustAnalyzer
        | ServerKind::Clangd
        | ServerKind::TypeScript
        | ServerKind::Vue
        | ServerKind::VueTypeScript
        | ServerKind::Html
        | ServerKind::Css
        | ServerKind::Php
        | ServerKind::Bash
        | ServerKind::Ty
        | ServerKind::GraphQl
        | ServerKind::Gopls
        | ServerKind::SourceKit
        | ServerKind::Dart
        | ServerKind::Ruby
        | ServerKind::EmmyLua
        | ServerKind::Protols => true,
        ServerKind::Json
        | ServerKind::Laravel
        | ServerKind::HtmlClass
        | ServerKind::Yaml
        | ServerKind::Dockerfile
        | ServerKind::Tombi
        | ServerKind::Terraform => false,
    }
}

/// `offset` を含むか、`offset` で終わる名前の範囲（バイト）。
fn name_range(text: &Rope, offset: usize, kind: ServerKind) -> Option<std::ops::Range<usize>> {
    let hyphen = matches!(kind, ServerKind::Css | ServerKind::Html | ServerKind::Vue);
    // PHP の `$` は、サーバーの置き換える範囲に入らない。
    let dollar = matches!(kind, ServerKind::TypeScript | ServerKind::VueTypeScript);
    let is_part = |ch: char| {
        ch.is_alphanumeric() || ch == '_' || (hyphen && ch == '-') || (dollar && ch == '$')
    };
    let row = text.offset_to_point(offset);
    let line_start = offset - row.column;
    let line = text.slice_line(row.row).to_string();
    let (before, after) = line.split_at_checked(row.column)?;
    let mut start = before.rfind(|ch| !is_part(ch)).map_or(0, |ix| {
        ix + before[ix..].chars().next().map_or(0, char::len_utf8)
    });
    let end = row.column + after.find(|ch| !is_part(ch)).unwrap_or(after.len());
    if start == end {
        return None;
    }
    // CSS のサーバーは、クラスや ID の印も名前の一部として置き換える。
    if matches!(kind, ServerKind::Css | ServerKind::Vue) && line[..start].ends_with(['.', '#']) {
        start -= 1;
    }
    Some(line_start + start..line_start + end)
}

/// 利用者の入れた新しい名前を、サーバーの求める形にする。
fn complete_name(kind: ServerKind, old: &str, new: &str) -> String {
    match kind {
        // 変数の `$` は、置き換える範囲に入らない。
        ServerKind::Php => new.trim_start_matches('$').to_owned(),
        // 印は、置き換える範囲に入る。
        ServerKind::Css | ServerKind::Vue => {
            let mark = [".", "#", "--"]
                .into_iter()
                .find(|mark| old.starts_with(mark) && !new.starts_with(mark));
            format!("{}{new}", mark.unwrap_or_default())
        }
        _ => new.to_owned(),
    }
}

/// 要求を送る。内容が変わったと断られたら、尋ね直す。
pub(super) async fn ask<R: Request>(
    server: &LanguageServer,
    params: &R::Params,
    cx: &AsyncApp,
) -> Result<R::Result> {
    let mut timeout = cx.background_executor().timer(TIMEOUT).fuse();
    let mut retries = RETRIES;
    loop {
        let request = Box::pin(server.request::<R>(params));
        match select(request, &mut timeout).await {
            Either::Left((Err(error), _)) if error.is::<ContentModified>() && retries > 0 => {
                retries -= 1;
            }
            Either::Left((answer, _)) => return answer,
            Either::Right(_) => bail!(tr!(
                "言語サーバーが時間内に答えませんでした",
                "The language server didn't respond in time",
                "언어 서버가 제시간에 응답하지 않았습니다"
            )),
        }
    }
}

fn rename_files(moves: &[Move]) -> Result<RenameFilesParams> {
    let uri = |path: &Path| {
        uri::from_path(path)
            .map(|uri| uri.as_str().to_owned())
            .ok_or_else(|| {
                let path = path.display();
                anyhow!(tr_format!(
                    "{path} を URI にできません",
                    "Couldn't convert {path} to a URI",
                    "{path}을(를) URI로 변환할 수 없습니다"
                ))
            })
    };
    let files = moves
        .iter()
        .map(|step| {
            Ok(FileRename {
                old_uri: uri(&step.from)?,
                new_uri: uri(&step.to)?,
            })
        })
        .collect::<Result<_>>()?;
    Ok(RenameFilesParams { files })
}

/// vtsls の中の tsserver の答え。行も列も 1 から数える（列は UTF-16）。
#[derive(Deserialize)]
struct TsAnswer {
    #[serde(default)]
    body: Vec<TsFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TsFile {
    file_name: PathBuf,
    text_changes: Vec<TsChange>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TsChange {
    start: TsPosition,
    end: TsPosition,
    new_text: String,
}

#[derive(Deserialize)]
struct TsPosition {
    line: u32,
    offset: u32,
}

impl TsPosition {
    fn to_lsp(&self) -> Position {
        Position::new(self.line.saturating_sub(1), self.offset.saturating_sub(1))
    }
}

async fn ask_tsserver(server: &LanguageServer, step: &Move, cx: &AsyncApp) -> Result<FileEdits> {
    let params = ExecuteCommandParams {
        command: "typescript.tsserverRequest".to_owned(),
        arguments: vec![
            json!("getEditsForFileRename"),
            json!({"oldFilePath": step.from, "newFilePath": step.to}),
        ],
        work_done_progress_params: WorkDoneProgressParams::default(),
    };
    let answer = ask::<ExecuteCommand>(server, &params, cx).await?;
    let answer: TsAnswer =
        serde_json::from_value(answer.unwrap_or_else(|| json!({}))).context(tr!(
            "TypeScript のサーバーの答えを読めません",
            "Couldn't read the TypeScript server's response",
            "TypeScript 서버의 응답을 읽을 수 없습니다"
        ))?;
    Ok(answer
        .body
        .into_iter()
        .map(|file| {
            let edits = file
                .text_changes
                .into_iter()
                .map(|change| {
                    TextEdit::new(
                        Range::new(change.start.to_lsp(), change.end.to_lsp()),
                        change.new_text,
                    )
                })
                .collect();
            (file.file_name, edits)
        })
        .collect())
}

/// `moves` の中のファイルを、言語ごとに分ける。ディスクを読むので、バックグラウンドで呼ぶ。
fn survey(moves: &[Move], root: &Path) -> Survey {
    let mut survey = Survey::default();
    let mut left = SURVEY_LIMIT;
    for (ix, step) in moves.iter().enumerate() {
        let mut pending = vec![step.from.clone()];
        while let Some(path) = pending.pop() {
            if left == 0 {
                return survey;
            }
            left -= 1;
            let Ok(metadata) = path.symlink_metadata() else {
                continue;
            };
            if metadata.is_dir() {
                let entries = std::fs::read_dir(&path).into_iter().flatten().flatten();
                pending.extend(
                    entries
                        .filter(|entry| {
                            !SKIPPED.iter().any(|skipped| entry.file_name() == *skipped)
                        })
                        .map(|entry| entry.path()),
                );
                continue;
            }
            if !metadata.is_file() {
                continue;
            }
            let has =
                |files: &[(usize, PathBuf)]| files.last().is_some_and(|(last, _)| *last == ix);
            match servers::language_server(languages::language_for(&path), &path, root) {
                Some(ServerKind::Vue) if !has(&survey.vue) => survey.vue.push((ix, path)),
                Some(ServerKind::TypeScript) if !has(&survey.typescript) => {
                    survey.typescript.push((ix, path));
                }
                Some(ServerKind::RustAnalyzer) if !has(&survey.rust) => {
                    survey.rust.push((ix, path));
                }
                // Blade にはクラスがないので、移しても参照は変わらない。
                Some(ServerKind::Php) if !has(&survey.php) && !laravel::is_blade(&path) => {
                    survey.php.push((ix, path));
                }
                _ => {}
            }
        }
    }
    survey
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::Rope;

    use super::{Move, ServerKind, complete_name, name_range, with_module_dirs};

    /// `line` の `|` の位置にカーソルを置いたときの名前。
    fn name(line: &str, kind: ServerKind) -> Option<String> {
        let offset = line.find('|').unwrap();
        let text = format!("first\n{}\nlast\n", line.replace('|', ""));
        let range = name_range(&Rope::from(text.as_str()), "first\n".len() + offset, kind)?;
        Some(text[range].to_owned())
    }

    #[test]
    fn the_name_under_or_just_before_the_cursor_is_taken() {
        for line in ["|count = 1", "co|unt = 1", "count| = 1", "x(count|)"] {
            assert_eq!(
                name(line, ServerKind::TypeScript).as_deref(),
                Some("count"),
                "{line}"
            );
        }
        assert_eq!(
            name("「日本|語_2」", ServerKind::TypeScript).as_deref(),
            Some("日本語_2")
        );
        for line in ["a = | 1", "|", "a; |", "(|)"] {
            assert_eq!(name(line, ServerKind::TypeScript), None, "{line}");
        }
    }

    #[test]
    fn hyphens_and_marks_belong_to_names_only_in_css_and_html() {
        assert_eq!(name("a-b|c", ServerKind::TypeScript).as_deref(), Some("bc"));
        assert_eq!(name("a-b|c", ServerKind::Html).as_deref(), Some("a-bc"));
        assert_eq!(
            name(".btn-pri|mary {", ServerKind::Css).as_deref(),
            Some(".btn-primary")
        );
        assert_eq!(name("#ma|in {", ServerKind::Css).as_deref(), Some("#main"));
        assert_eq!(
            name("var(--main-col|or)", ServerKind::Css).as_deref(),
            Some("--main-color")
        );
        // 印はほかの言語では含めない。
        assert_eq!(
            name("a.le|ngth", ServerKind::TypeScript).as_deref(),
            Some("length")
        );
        assert_eq!(name("$co|unt", ServerKind::Php).as_deref(), Some("count"));
    }

    #[test]
    fn new_names_are_completed_as_each_server_expects() {
        for (kind, old, new, expected) in [
            (ServerKind::Php, "count", "$total", "total"),
            (ServerKind::Php, "count", "total", "total"),
            (ServerKind::TypeScript, "count", "$total", "$total"),
            (ServerKind::Css, ".btn", "card", ".card"),
            (ServerKind::Css, ".btn", ".card", ".card"),
            (ServerKind::Css, "#main", "body", "#body"),
            (ServerKind::Css, "#main", "#body", "#body"),
            (ServerKind::Css, "--color", "accent", "--accent"),
            (ServerKind::Css, "--color", "--accent", "--accent"),
            (ServerKind::Css, "color", "accent", "accent"),
            (ServerKind::Html, "div", "span", "span"),
        ] {
            assert_eq!(
                complete_name(kind, old, new),
                expected,
                "{kind:?} {old} {new}"
            );
        }
    }

    #[test]
    fn a_dollar_belongs_to_names_only_in_typescript() {
        assert_eq!(
            name("$fo|o = 1", ServerKind::TypeScript).as_deref(),
            Some("$foo")
        );
        assert_eq!(name("$fo|o = 1", ServerKind::Php).as_deref(), Some("foo"));
        assert_eq!(name("x.$|$", ServerKind::TypeScript).as_deref(), Some("$$"));
    }

    /// `dirs` と `files` を置いて、`from` を `to` に（順に）移すときの移すもの。パスはルートから。
    fn planned(files: &[&str], dirs: &[&str], moves: &[(&str, &str)]) -> Vec<(String, String)> {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for name in dirs {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        for name in files {
            std::fs::write(root.join(name), "").unwrap();
        }
        let moves = moves
            .iter()
            .map(|(from, to)| Move {
                from: root.join(from),
                to: root.join(to),
            })
            .collect();
        let shown = |path: &std::path::Path| path.strip_prefix(root).unwrap().display().to_string();
        with_module_dirs(moves)
            .iter()
            .map(|step| (shown(&step.from), shown(&step.to)))
            .collect()
    }

    fn pairs(moves: &[(&str, &str)]) -> Vec<(String, String)> {
        moves
            .iter()
            .map(|(from, to)| ((*from).to_owned(), (*to).to_owned()))
            .collect()
    }

    #[test]
    fn renaming_a_module_file_also_renames_the_directory_of_its_children() {
        assert_eq!(
            planned(&["foo.rs"], &["foo"], &[("foo.rs", "bar.rs")]),
            pairs(&[("foo", "bar"), ("foo.rs", "bar.rs")])
        );
    }

    #[test]
    fn the_module_directory_is_left_alone_when_it_should_not_move() {
        type Case<'a> = (&'a [&'a str], &'a [&'a str], &'a [(&'a str, &'a str)]);
        let cases: [Case; 6] = [
            // 子のディレクトリがない。
            (&["foo.rs"], &[], &[("foo.rs", "bar.rs")]),
            // 移す先のディレクトリがある。
            (&["foo.rs"], &["foo", "bar"], &[("foo.rs", "bar.rs")]),
            // 別のディレクトリへの移動。
            (&["foo.rs"], &["foo", "sub"], &[("foo.rs", "sub/foo.rs")]),
            // Rust のファイルでない。
            (&["foo.txt"], &["foo"], &[("foo.txt", "bar.txt")]),
            // 拡張子が `.rs` でなくなる。
            (&["foo.rs"], &["foo"], &[("foo.rs", "bar.txt")]),
            // ディレクトリも移すものに入っている。
            (
                &["foo.rs"],
                &["foo"],
                &[("foo", "baz"), ("foo.rs", "bar.rs")],
            ),
        ];
        for (files, dirs, moves) in cases {
            assert_eq!(
                planned(files, dirs, moves),
                pairs(moves),
                "{moves:?} {dirs:?}"
            );
        }
    }
}
