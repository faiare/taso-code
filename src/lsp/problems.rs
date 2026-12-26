//! 問題のツールウィンドウに出す、サーバーが知らせた診断。
//!
//! 開いているファイルの診断は [`super::ServerView`] が、開いていないファイルのものは
//! [`Unopened`] が持ち、ここではまとめて読むだけにする。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::{Context, EventEmitter};
use lsp_types::Diagnostic;

use super::{Document, Encoding, LanguageServers, ServerKind};
use crate::file_watcher::FileChanges;

/// エディタの列の数え方（文字）。開いているファイルの診断は、これに直して持つ。
pub(super) const EDITOR_ENCODING: Encoding = Encoding::Utf32;

/// このファイルの診断が変わった。
///
/// `notify` で知らせると、診断を出さないもの（ステータスバー）まで描き直すので、分ける。
pub struct DiagnosticsChanged(pub PathBuf);

impl EventEmitter<DiagnosticsChanged> for LanguageServers {}

/// 1 件の診断。中身は [`LanguageServers`] と分け合う。
#[derive(Clone, Debug)]
pub struct Problem {
    pub diagnostic: Rc<Diagnostic>,
    /// `diagnostic` の位置の列の数え方。
    pub encoding: Encoding,
}

/// 診断の一覧（サーバーごと）を位置の順に並べる。前のサーバーと同じ範囲を指すものは、後のものを
/// 除く（ビューがないことは、php-taso-lsp と Laravel LSP の両方が知らせる）。
pub(super) fn merged<'a>(
    lists: impl Iterator<Item = (Encoding, &'a [Rc<Diagnostic>])>,
) -> Vec<Problem> {
    let mut problems: Vec<Problem> = Vec::new();
    for (encoding, diagnostics) in lists {
        let told: Vec<_> = problems.iter().map(|told| told.diagnostic.range).collect();
        problems.extend(
            diagnostics
                .iter()
                .filter(|more| !told.contains(&more.range))
                .map(|diagnostic| Problem {
                    diagnostic: diagnostic.clone(),
                    encoding,
                }),
        );
    }
    problems.sort_by_key(|problem| problem.diagnostic.range.start);
    problems
}

/// サーバーの診断に、依存の脆弱性の警告を足す。同じ範囲を指していても、どちらも除かない。
pub(super) fn with_warnings(
    mut problems: Vec<Problem>,
    warnings: &[Rc<Diagnostic>],
) -> Vec<Problem> {
    problems.extend(warnings.iter().map(|diagnostic| Problem {
        diagnostic: diagnostic.clone(),
        encoding: EDITOR_ENCODING,
    }));
    problems.sort_by_key(|problem| problem.diagnostic.range.start);
    problems
}

/// 1 つのサーバーが知らせた、開いていないファイルの診断。本文がないので、位置はサーバーの
/// 単位のまま持つ。
struct Reported {
    kind: ServerKind,
    encoding: Encoding,
    diagnostics: Vec<Rc<Diagnostic>>,
}

/// 開いていない（そのサーバーには見せていない）ファイルの診断。
#[derive(Default)]
pub(super) struct Unopened {
    files: BTreeMap<PathBuf, Vec<Reported>>,
}

impl Unopened {
    /// `kind` のサーバーの `path` の診断を入れ替え、変わったかを返す。
    pub fn set(
        &mut self,
        path: &Path,
        kind: ServerKind,
        encoding: Encoding,
        diagnostics: Vec<Rc<Diagnostic>>,
    ) -> bool {
        let before = self.take(path, kind);
        if diagnostics.is_empty() {
            return before.is_some();
        }
        let changed = before.is_none_or(|(_, before)| before != diagnostics);
        self.files
            .entry(path.to_path_buf())
            .or_default()
            .push(Reported {
                kind,
                encoding,
                diagnostics,
            });
        changed
    }

    /// `kind` のサーバーの `path` の診断を取り出す。
    pub fn take(
        &mut self,
        path: &Path,
        kind: ServerKind,
    ) -> Option<(Encoding, Vec<Rc<Diagnostic>>)> {
        let reports = self.files.get_mut(path)?;
        let ix = reports.iter().position(|report| report.kind == kind)?;
        let report = reports.remove(ix);
        if reports.is_empty() {
            self.files.remove(path);
        }
        Some((report.encoding, report.diagnostics))
    }

    /// `kind` のサーバーの診断をすべて捨て、捨てたファイルを返す。
    pub fn forget_server(&mut self, kind: ServerKind) -> Vec<PathBuf> {
        let paths: Vec<_> = self.files.keys().cloned().collect();
        paths
            .into_iter()
            .filter(|path| self.take(path, kind).is_some())
            .collect()
    }

    /// `changes` でなくなったファイルの診断を捨て、捨てたファイルを返す。
    pub fn forget_missing(&mut self, changes: &FileChanges) -> Vec<PathBuf> {
        let missing: Vec<_> = self
            .files
            .keys()
            .filter(|path| {
                let touched = changes.needs_rescan()
                    || path
                        .ancestors()
                        .any(|ancestor| changes.paths().contains(ancestor));
                touched && !path.is_file()
            })
            .cloned()
            .collect();
        for path in &missing {
            self.files.remove(path);
        }
        missing
    }

    pub fn clear(&mut self) {
        self.files.clear();
    }

    fn lists(&self, path: &Path) -> impl Iterator<Item = (Encoding, &[Rc<Diagnostic>])> {
        self.files
            .get(path)
            .into_iter()
            .flatten()
            .map(|report| (report.encoding, report.diagnostics.as_slice()))
    }
}

impl LanguageServers {
    /// `path` の診断を、位置の順に返す。
    pub fn problems_in(&self, path: &Path) -> Vec<Problem> {
        let document = self.documents.iter().find(|document| document.path == path);
        let opened = document.into_iter().flat_map(Document::diagnostics);
        let warnings = document.map(|document| document.warnings.as_slice());
        with_warnings(
            merged(opened.chain(self.unopened.lists(path))),
            warnings.unwrap_or_default(),
        )
    }

    /// プロジェクトの中のファイルの診断を、パスの順に返す。診断のないファイルは含めない。
    /// サーバーが知らせてきたものだけで、こちらから尋ねて回ることはしない。
    pub fn problems(&self) -> Vec<(&Path, Vec<Problem>)> {
        let paths: BTreeSet<&Path> = self
            .documents
            .iter()
            .map(|document| document.path.as_path())
            .chain(self.unopened.files.keys().map(PathBuf::as_path))
            .filter(|path| path.starts_with(&self.root))
            .collect();
        paths
            .into_iter()
            .map(|path| (path, self.problems_in(path)))
            .filter(|(_, problems)| !problems.is_empty())
            .collect()
    }

    /// サーバーを動かさずに、`path` の診断が届いたことにする。
    #[cfg(test)]
    pub fn receive_for_test(
        &mut self,
        path: &Path,
        diagnostics: Vec<Diagnostic>,
        cx: &mut Context<Self>,
    ) {
        self.set_unopened(
            ServerKind::RustAnalyzer,
            path.to_path_buf(),
            Encoding::Utf16,
            diagnostics,
            cx,
        );
    }

    /// `kind` のサーバーが送ってきた、開いていないファイルの診断を覚える。
    pub(super) fn set_unopened(
        &mut self,
        kind: ServerKind,
        path: PathBuf,
        encoding: Encoding,
        diagnostics: Vec<Diagnostic>,
        cx: &mut Context<Self>,
    ) {
        // TypeScript 7 は、大文字と小文字を区別しないディスクでは、`tsconfig.json` のパスを
        // 小文字に直して送ってくる。
        let path = if path.starts_with(&self.root) {
            path
        } else {
            path.canonicalize().unwrap_or(path)
        };
        // rust-analyzer は、ファイルが消えた後にも `cargo check` の診断を送り直してくる。
        let diagnostics = if diagnostics.is_empty() || !path.is_file() {
            Vec::new()
        } else {
            diagnostics.into_iter().map(Rc::new).collect()
        };
        if self.unopened.set(&path, kind, encoding, diagnostics) {
            cx.emit(DiagnosticsChanged(path));
        }
    }
}
