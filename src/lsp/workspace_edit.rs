//! サーバーが答えた編集（`WorkspaceEdit`）を、ディスクへの操作にする。

use std::collections::BTreeMap;
use std::ops::Range as ByteRange;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use gpui_kit::component::input::Rope;
use lsp_types::{
    AnnotatedTextEdit, DocumentChangeOperation, DocumentChanges, OneOf, Range, ResourceOp,
    TextDocumentEdit, TextEdit, Uri, WorkspaceEdit,
};

use super::position::{self, Encoding};
use super::uri;
use crate::document;
use crate::file_ops::{FileOperation, display_name, rebase};
use crate::rewrite::Rewrite;

/// ファイルかディレクトリの、名前の変更か移動。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// `moves` を順に行った後の、`path` の場所。
pub fn destination(moves: &[Move], path: &Path) -> PathBuf {
    moves.iter().fold(path.to_path_buf(), |path, step| {
        rebase(&path, &step.from, &step.to).unwrap_or(path)
    })
}

/// プロジェクトのファイルへの、ひとまとまりの編集。
pub struct ProjectEdit {
    root: PathBuf,
    /// 編集するファイル。`renames` の前のパスで持つ。
    files: BTreeMap<PathBuf, Vec<Edit>>,
    renames: Vec<Move>,
}

#[derive(PartialEq, Eq)]
struct Edit {
    range: Range,
    text: String,
    encoding: Encoding,
}

impl ProjectEdit {
    /// `renames` だけを行う編集。
    pub fn new(root: PathBuf, renames: Vec<Move>) -> Self {
        Self {
            root,
            files: BTreeMap::new(),
            renames,
        }
    }

    pub fn renames(&self) -> &[Move] {
        &self.renames
    }

    /// 中身を編集するファイルの、いまのパス。
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files.keys().map(PathBuf::as_path)
    }

    /// サーバーの答えを足す。位置は `encoding` で数えている。すでにある編集と同じものは
    /// 重ねない（複数の問い合わせの答えに、同じ編集が入ることがある）。
    pub fn add(&mut self, edit: WorkspaceEdit, encoding: Encoding) -> Result<()> {
        // 答えの途中の名前の変更。その後の編集は、新しいパスで書いてある。
        let mut renamed: Vec<Move> = Vec::new();
        let mut files: Vec<(PathBuf, Vec<TextEdit>)> = Vec::new();
        for operation in operations(edit) {
            match operation {
                DocumentChangeOperation::Edit(edit) => {
                    let path = renamed
                        .iter()
                        .rev()
                        .fold(to_path(&edit.text_document.uri)?, |path, step| {
                            rebase(&path, &step.to, &step.from).unwrap_or(path)
                        });
                    files.push((path, plain(edit.edits)));
                }
                DocumentChangeOperation::Op(ResourceOp::Rename(rename)) => {
                    let step = Move {
                        from: to_path(&rename.old_uri)?,
                        to: to_path(&rename.new_uri)?,
                    };
                    self.check(&step.from)?;
                    self.check(&step.to)?;
                    renamed.push(step);
                }
                // 引き受けると宣言していない。
                DocumentChangeOperation::Op(ResourceOp::Create(_) | ResourceOp::Delete(_)) => {
                    bail!("言語サーバーが、対応していない操作（ファイルの作成か削除）を求めました")
                }
            }
        }
        self.renames.append(&mut renamed);
        for (path, edits) in files {
            self.add_file(path, edits, encoding)?;
        }
        Ok(())
    }

    /// `path` への編集を足す。
    pub fn add_file(
        &mut self,
        path: PathBuf,
        edits: Vec<TextEdit>,
        encoding: Encoding,
    ) -> Result<()> {
        self.check(&path)?;
        let file = self.files.entry(path).or_default();
        // 1 つの答えの中で同じ挿入が 2 つあれば、どちらも行う。
        let known = file.len();
        for TextEdit { range, new_text } in edits {
            let edit = Edit {
                range,
                text: new_text,
                encoding,
            };
            if !file[..known].contains(&edit) {
                file.push(edit);
            }
        }
        Ok(())
    }

    /// `other` の中身の編集を取り込む。
    pub fn absorb(&mut self, other: Self) {
        for (path, edits) in other.files {
            self.files.entry(path).or_default().extend(edits);
        }
    }

    /// プロジェクトの外のファイル（依存ライブラリなど）は書き換えない。
    fn check(&self, path: &Path) -> Result<()> {
        let inside = path.starts_with(&self.root)
            && !path
                .components()
                .any(|part| matches!(part, Component::ParentDir));
        if !inside {
            bail!(
                "プロジェクトの外の {} も変えることになるため、行いませんでした",
                path.display()
            );
        }
        Ok(())
    }

    /// いまのディスクの中身に対する操作にする。ディスクを読むので、バックグラウンドで呼ぶ。
    pub fn into_operations(self) -> Result<Vec<FileOperation>> {
        let mut rewrites = Vec::new();
        for (path, edits) in self.files {
            let name = display_name(&path);
            let text = document::load(&path)
                .map_err(|error| anyhow::anyhow!("{error}"))
                .with_context(|| format!("{name} を読めません"))?;
            let rope = Rope::from(text.as_str());
            let replacements = edits
                .into_iter()
                .map(|edit| (byte_range(&rope, edit.range, edit.encoding), edit.text))
                .collect();
            let target = destination(&self.renames, &path);
            let rewrite =
                Rewrite::new(target, &text, replacements).with_context(|| name.clone())?;
            rewrites.extend(rewrite.map(FileOperation::Rewrite));
        }
        Ok(self
            .renames
            .into_iter()
            .map(|Move { from, to }| FileOperation::Rename { from, to })
            .chain(rewrites)
            .collect())
    }
}

/// 中身の編集だけの答えを、ファイルごとの編集にする。
pub fn text_edits(edit: WorkspaceEdit) -> Result<Vec<(PathBuf, Vec<TextEdit>)>> {
    operations(edit)
        .into_iter()
        .map(|operation| match operation {
            DocumentChangeOperation::Edit(edit) => {
                Ok((to_path(&edit.text_document.uri)?, plain(edit.edits)))
            }
            DocumentChangeOperation::Op(_) => {
                bail!("言語サーバーが、対応していない操作を求めました")
            }
        })
        .collect()
}

fn plain(edits: Vec<OneOf<TextEdit, AnnotatedTextEdit>>) -> Vec<TextEdit> {
    edits
        .into_iter()
        .map(|edit| match edit {
            OneOf::Left(edit) => edit,
            OneOf::Right(edit) => edit.text_edit,
        })
        .collect()
}

fn operations(edit: WorkspaceEdit) -> Vec<DocumentChangeOperation> {
    match edit.document_changes {
        Some(DocumentChanges::Operations(operations)) => operations,
        Some(DocumentChanges::Edits(edits)) => edits
            .into_iter()
            .map(DocumentChangeOperation::Edit)
            .collect(),
        None => edit
            .changes
            .unwrap_or_default()
            .into_iter()
            .map(|(uri, edits)| {
                DocumentChangeOperation::Edit(TextDocumentEdit {
                    text_document: lsp_types::OptionalVersionedTextDocumentIdentifier {
                        uri,
                        version: None,
                    },
                    edits: edits.into_iter().map(OneOf::Left).collect(),
                })
            })
            .collect(),
    }
}

fn to_path(uri: &Uri) -> Result<PathBuf> {
    uri::to_path(uri).with_context(|| format!("ファイルではない場所です: {}", uri.as_str()))
}

fn byte_range(text: &Rope, range: Range, encoding: Encoding) -> ByteRange<usize> {
    position::from_lsp(text, range.start, encoding)..position::from_lsp(text, range.end, encoding)
}
