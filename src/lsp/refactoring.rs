//! 名前の変更と、ファイルを移したときの参照の書き換えを、言語サーバーに尋ねる。
//!
//! ここでは編集を集めるだけで、ディスクには書かない。サーバーごとの違いは次のとおり。
//!
//! - TypeScript: 移す前に尋ねる。移すものごとに独立に答えるので、[`moved_imports`] でまとめる。
//!   開いているファイルのプロジェクトしか調べないので、移すファイルを一時的に見せる。vtsls は
//!   `willRenameFiles` に答えないので、中の tsserver に直接尋ねる。
//! - rust-analyzer: 移す前に尋ねる。モジュールのファイルの名前の変更だけに答え、別の
//!   ディレクトリへの移動には答えない。
//! - Phpactor: 移した後に尋ねる（移した先のファイルを読む）。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::{Either, select};
use gpui_kit::component::input::{EditorState, Rope, RopeExt as _};
use gpui_kit::{AppContext as _, AsyncApp, Context, Entity, Task, WeakEntity};
use lsp_types::notification::{DidCloseTextDocument, DidOpenTextDocument};
use lsp_types::request::{ExecuteCommand, Rename, Request, WillRenameFiles};
use lsp_types::{
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, ExecuteCommandParams, FileRename,
    Position, Range, RenameFilesParams, RenameParams, TextDocumentIdentifier, TextDocumentItem,
    TextDocumentPositionParams, TextEdit, Uri, WorkDoneProgressParams,
};
use serde::Deserialize;
use serde_json::json;

use super::client::{ContentModified, LanguageServer};
use super::moved_imports::{self, FileEdits};
use super::position::{self, Encoding};
use super::workspace_edit::{Move, ProjectEdit, destination, text_edits};
use super::{LanguageServers, Server, ServerKind, servers, uri};
use crate::document;
use crate::file_ops::display_name;
use crate::languages;

/// サーバーの準備や答えを待つ上限。
const TIMEOUT: Duration = Duration::from_mins(1);

/// 内容が変わったと断られたときに、尋ね直す回数。
const RETRIES: usize = 3;

/// 移すディレクトリの中を調べる、ファイルとディレクトリの数の上限。
const SURVEY_LIMIT: usize = 20_000;

/// 移すディレクトリの中で、調べないディレクトリ。
const SKIPPED: [&str; 4] = [".git", "node_modules", "target", "vendor"];

/// エディタで名前を変えるもの。
#[derive(Clone)]
pub struct Symbol {
    kind: ServerKind,
    editor: Entity<EditorState>,
    /// 名前の始まり（バイト）。
    start: usize,
    pub name: String,
}

/// ファイルを移すときに行うこと。
pub struct MovePlan {
    /// 移すのと一緒に行う編集。
    pub edit: ProjectEdit,
    /// 移した後に、[`LanguageServers::references_after_move`] に渡すもの。
    pub php: Vec<Move>,
    /// 参照を書き換えられない理由。
    pub warnings: Vec<String>,
}

/// 使える状態のサーバー。
struct Connection {
    server: Rc<LanguageServer>,
    encoding: Encoding,
    will_rename: bool,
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
    typescript: Vec<(usize, PathBuf)>,
    rust: Vec<(usize, PathBuf)>,
    /// 名前空間のある PHP のファイルすべて。
    php: Vec<PathBuf>,
}

impl LanguageServers {
    /// `editor` のカーソルの位置の名前。名前を変えられる言語でないか、名前がなければ `None`。
    pub fn symbol_at_cursor(
        &self,
        editor: &Entity<EditorState>,
        cx: &gpui_kit::App,
    ) -> Option<Symbol> {
        let document = self
            .documents
            .iter()
            .find(|document| document.editor == *editor)?;
        let kind = document
            .views
            .iter()
            .map(|view| view.kind)
            .find(|kind| renames_symbols(*kind))?;
        let state = editor.read(cx);
        let range = name_range(state.text(), state.cursor(), kind)?;
        Some(Symbol {
            kind,
            editor: editor.clone(),
            start: range.start,
            name: state.text().slice(range).to_string(),
        })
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
            let path = path.context("ファイルが閉じられました")?;
            let connection = Self::connect(&this, kind, &path, cx).await?;
            let (versions, position, root) = this
                .update(cx, |this, cx| {
                    let text = symbol.editor.read(cx).text();
                    let end = symbol.start + symbol.name.len();
                    let unchanged =
                        text.to_string().get(symbol.start..end) == Some(symbol.name.as_str());
                    unchanged.then(|| {
                        (
                            this.versions(kind),
                            position::to_lsp(text, symbol.start, connection.encoding),
                            this.root.clone(),
                        )
                    })
                })?
                .context("待っている間にファイルが編集されました。もう一度行ってください")?;
            let uri = uri::from_path(&path).context("パスを URI にできません")?;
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
            let survey = cx
                .background_spawn({
                    let moves = moves.clone();
                    async move { survey(&moves) }
                })
                .await;
            let mut plan = MovePlan {
                edit: ProjectEdit::new(root, moves.clone()),
                php: Vec::new(),
                warnings: Vec::new(),
            };
            if !survey.typescript.is_empty()
                && let Err(error) =
                    Self::add_typescript(&this, &moves, survey.typescript, &mut plan.edit, cx).await
            {
                plan.warnings.push(format!("TypeScript: {error:#}"));
            }
            if !survey.rust.is_empty()
                && let Err(error) =
                    Self::add_rust(&this, &moves, &survey.rust, &mut plan.edit, cx).await
            {
                plan.warnings.push(format!("Rust: {error:#}"));
            }
            if let Some(first) = survey.php.first() {
                // 移す前のクラスを索引に入れておく。
                match Self::connect(&this, ServerKind::Php, first, cx).await {
                    Ok(_) => {
                        plan.php = survey
                            .php
                            .into_iter()
                            .map(|from| Move {
                                to: destination(&moves, &from),
                                from,
                            })
                            .collect();
                    }
                    Err(error) => plan.warnings.push(format!("PHP: {error:#}")),
                }
            }
            plan
        })
    }

    /// 移し終えた PHP のファイル `moves` への参照の書き換えと、尋ねられなかった理由。
    pub fn references_after_move(
        &mut self,
        moves: Vec<Move>,
        cx: &mut Context<Self>,
    ) -> Task<(ProjectEdit, Vec<String>)> {
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let mut edit = ProjectEdit::new(root, Vec::new());
            let mut warnings = Vec::new();
            let kind = ServerKind::Php;
            for step in &moves {
                let result: Result<()> = async {
                    let connection = Self::connect(&this, kind, &step.to, cx).await?;
                    let versions = this.update(cx, |this, _| this.versions(kind))?;
                    let params = rename_files(std::slice::from_ref(step))?;
                    let answer = ask::<WillRenameFiles>(&connection.server, &params, cx).await?;
                    if let Some(answer) = answer {
                        edit.add(answer, connection.encoding)?;
                    }
                    this.update(cx, |this, _| this.check_unedited(kind, &versions, &edit))?
                }
                .await;
                if let Err(error) = result {
                    // エラーの文には、サーバーの内部のパスなどの長い詳細が続くことがある。
                    let error = format!("{error:#}");
                    let reason = error.lines().next().unwrap_or_default();
                    warnings.push(format!("{}: {reason}", display_name(&step.to)));
                }
            }
            (edit, warnings)
        })
    }

    async fn add_typescript(
        this: &WeakEntity<Self>,
        moves: &[Move],
        samples: Vec<(usize, PathBuf)>,
        edit: &mut ProjectEdit,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let kind = ServerKind::TypeScript;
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
                            language_id: servers::language_id(&path).to_owned(),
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
            let versions = this.update(cx, |this, _| this.versions(kind))?;
            let asked: Vec<Move> = in_place.iter().map(|(ix, _)| moves[*ix].clone()).collect();
            let params = rename_files(&asked)?;
            let answer = ask::<WillRenameFiles>(&connection.server, &params, cx).await?;
            let mut found =
                ProjectEdit::new(this.update(cx, |this, _| this.root.clone())?, Vec::new());
            if let Some(answer) = answer {
                found.add(answer, connection.encoding)?;
            }
            this.update(cx, |this, _| this.check_unedited(kind, &versions, &found))??;
            edit.absorb(found);
        }
        if !elsewhere.is_empty() {
            bail!(
                "rust-analyzer は、別のディレクトリへの移動では参照を書き換えません。mod の宣言などを直してください"
            );
        }
        Ok(())
    }

    /// `kind` のサーバーを使えるようになるまで待つ。起動していなければ、`file` を見せるときと
    /// 同じように起動する。
    async fn connect(
        this: &WeakEntity<Self>,
        kind: ServerKind,
        file: &Path,
        cx: &mut AsyncApp,
    ) -> Result<Connection> {
        let mut timeout = cx.background_executor().timer(TIMEOUT).fuse();
        loop {
            match this.update(cx, |this, cx| this.readiness(kind, file, cx))? {
                Readiness::Ready(connection) => return Ok(connection),
                Readiness::Unavailable => bail!("{} を使えません", kind.name()),
                // 知らせる側は、送らずに捨てる。
                Readiness::Wait(changed) => {
                    if let Either::Right(_) = select(changed, &mut timeout).await {
                        bail!("{} の準備が終わりません", kind.name());
                    }
                }
            }
        }
    }

    fn readiness(&mut self, kind: ServerKind, file: &Path, cx: &mut Context<Self>) -> Readiness {
        match self.servers.get(&kind) {
            None => {
                let mut kinds = self.kinds_for(file);
                kinds.retain(|kind| !self.servers.contains_key(kind));
                if !kinds.contains(&kind) {
                    return Readiness::Unavailable;
                }
                self.start(kinds, file.to_path_buf(), cx);
            }
            Some(Server::Standby) => {
                // Intelephense を使えないと分かると、主として起動し直す。決まるまで待つ。
                let undecided = matches!(
                    self.servers.get(&ServerKind::Intelephense),
                    Some(Server::Starting | Server::Downloading)
                );
                if !undecided {
                    self.run_phpactor(false, cx);
                }
            }
            Some(Server::Running(running))
                if !running.loading && !running.unreported && running.indexing.is_none() =>
            {
                return Readiness::Ready(Connection {
                    server: running.server.clone(),
                    encoding: running.encoding,
                    will_rename: running.will_rename,
                });
            }
            Some(Server::Running(_) | Server::Starting | Server::Downloading) => {}
            Some(Server::Offered(_) | Server::Unavailable) => return Readiness::Unavailable,
        }
        Readiness::Wait(self.wait_for_readiness())
    }

    /// `kind` のサーバーに見せているファイルの、送った内容の版。
    fn versions(&self, kind: ServerKind) -> HashMap<PathBuf, i32> {
        self.documents
            .iter()
            .filter_map(|document| {
                let view = document.views.iter().find(|view| view.kind == kind)?;
                Some((document.path.clone(), view.version))
            })
            .collect()
    }

    /// 尋ねたとき（`before`）から、`edit` の変えるファイルが編集されていないことを確かめる。
    fn check_unedited(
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
                bail!(
                    "調べている間に {} が編集されました。もう一度行ってください",
                    display_name(path)
                );
            }
        }
        Ok(())
    }
}

fn renames_symbols(kind: ServerKind) -> bool {
    match kind {
        ServerKind::RustAnalyzer
        | ServerKind::TypeScript
        | ServerKind::Html
        | ServerKind::Css
        | ServerKind::Php => true,
        // Intelephense の名前の変更は有料の機能。
        ServerKind::Json | ServerKind::Intelephense | ServerKind::Laravel => false,
    }
}

/// `offset` を含むか、`offset` で終わる名前の範囲（バイト）。
fn name_range(text: &Rope, offset: usize, kind: ServerKind) -> Option<std::ops::Range<usize>> {
    let hyphen = matches!(kind, ServerKind::Css | ServerKind::Html);
    let is_part = |ch: char| ch.is_alphanumeric() || ch == '_' || (hyphen && ch == '-');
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
    if kind == ServerKind::Css && line[..start].ends_with(['.', '#']) {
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
        ServerKind::Css => {
            let mark = [".", "#", "--"]
                .into_iter()
                .find(|mark| old.starts_with(mark) && !new.starts_with(mark));
            format!("{}{new}", mark.unwrap_or_default())
        }
        _ => new.to_owned(),
    }
}

/// 要求を送る。内容が変わったと断られたら、尋ね直す。
async fn ask<R: Request>(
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
            Either::Right(_) => bail!("言語サーバーが時間内に答えませんでした"),
        }
    }
}

fn rename_files(moves: &[Move]) -> Result<RenameFilesParams> {
    let uri = |path: &Path| {
        uri::from_path(path)
            .map(|uri| uri.as_str().to_owned())
            .ok_or_else(|| anyhow!("{} を URI にできません", path.display()))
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
    let answer: TsAnswer = serde_json::from_value(answer.unwrap_or_else(|| json!({})))
        .context("TypeScript のサーバーの答えを読めません")?;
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
fn survey(moves: &[Move]) -> Survey {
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
            match ServerKind::for_language(languages::language_for(&path)) {
                Some(ServerKind::TypeScript) if !has(&survey.typescript) => {
                    survey.typescript.push((ix, path));
                }
                Some(ServerKind::RustAnalyzer) if !has(&survey.rust) => {
                    survey.rust.push((ix, path));
                }
                Some(ServerKind::Php) if has_namespace(&path) => survey.php.push(path),
                _ => {}
            }
        }
    }
    survey.php.sort();
    survey
}

/// 名前空間のある PHP のファイルか。なければ、Phpactor はパスからクラスを決められない。
fn has_namespace(path: &Path) -> bool {
    document::load(path).is_ok_and(|text| {
        text.lines()
            .any(|line| line.trim_start().starts_with("namespace "))
    })
}
