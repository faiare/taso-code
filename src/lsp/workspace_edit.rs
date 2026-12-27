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
use crate::localization::{tr, tr_format};
use crate::rewrite::Rewrite;

fn unsupported() -> &'static str {
    tr!(
        "言語サーバーが、対応していない操作（ファイルの作成か削除）を求めました",
        "The language server requested an unsupported operation (creating or deleting a file)",
        "언어 서버가 지원하지 않는 작업(파일 생성 또는 삭제)을 요청했습니다"
    )
}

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
    /// すでにあるはずのファイル。
    existing: Vec<PathBuf>,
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
            existing: Vec::new(),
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
                // vtsls は、すでにあるファイルを編集するときにも付けてくる。あれば何もしなくてよい。
                DocumentChangeOperation::Op(ResourceOp::Create(create))
                    if create.options.as_ref().is_some_and(|options| {
                        options.ignore_if_exists == Some(true) && options.overwrite != Some(true)
                    }) =>
                {
                    let path = to_path(&create.uri)?;
                    self.check(&path)?;
                    self.existing.push(path);
                }
                // 引き受けると宣言していない。
                DocumentChangeOperation::Op(ResourceOp::Create(_) | ResourceOp::Delete(_)) => {
                    bail!(unsupported())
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
        self.existing.extend(other.existing);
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
            let path = path.display();
            bail!(tr_format!(
                "プロジェクトの外の {path} も変えることになるため、行いませんでした",
                "Nothing was changed, because {path}, which is outside the project, would also be modified",
                "프로젝트 외부의 {path}도 변경해야 하므로 실행하지 않았습니다"
            ));
        }
        Ok(())
    }

    /// いまのディスクの中身に対する操作にする。ディスクを読むので、バックグラウンドで呼ぶ。
    pub fn into_operations(self) -> Result<Vec<FileOperation>> {
        if !self.existing.iter().all(|path| path.is_file()) {
            bail!(unsupported());
        }
        let mut rewrites = Vec::new();
        for (path, edits) in self.files {
            let name = display_name(&path);
            let text = document::load(&path)
                .map_err(|error| anyhow::anyhow!("{error}"))
                .with_context(|| {
                    tr_format!(
                        "{name} を読めません",
                        "Couldn't read {name}",
                        "{name}을(를) 읽을 수 없습니다"
                    )
                })?;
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
                bail!(tr!(
                    "言語サーバーが、対応していない操作を求めました",
                    "The language server requested an unsupported operation",
                    "언어 서버가 지원하지 않는 작업을 요청했습니다"
                ))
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

/// `edit` が `path` の本文だけを変えるなら、その編集。
pub fn edits_of(edit: WorkspaceEdit, path: &Path) -> Option<Vec<TextEdit>> {
    let mut edits = Vec::new();
    for operation in operations(edit) {
        match operation {
            DocumentChangeOperation::Edit(edit)
                if to_path(&edit.text_document.uri).is_ok_and(|it| it == path) =>
            {
                edits.extend(plain(edit.edits));
            }
            _ => return None,
        }
    }
    Some(edits)
}

/// `text` に、1 つのファイルの `edits` を行ったもの。
pub fn apply_edits(text: &Rope, edits: Vec<TextEdit>, encoding: Encoding) -> Result<String> {
    let replacements = edits
        .into_iter()
        .map(|edit| (byte_range(text, edit.range, encoding), edit.new_text))
        .collect();
    let text = text.to_string();
    Ok(Rewrite::new(PathBuf::new(), &text, replacements)?
        .and_then(|rewrite| rewrite.apply(&text))
        .unwrap_or(text))
}

fn to_path(uri: &Uri) -> Result<PathBuf> {
    uri::to_path(uri).with_context(|| {
        let uri = uri.as_str();
        tr_format!(
            "ファイルではない場所です: {uri}",
            "Not a file location: {uri}",
            "파일 위치가 아닙니다: {uri}"
        )
    })
}

fn byte_range(text: &Rope, range: Range, encoding: Encoding) -> ByteRange<usize> {
    position::from_lsp(text, range.start, encoding)..position::from_lsp(text, range.end, encoding)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use lsp_types::WorkspaceEdit;
    use serde_json::{Value, json};

    use super::{Move, ProjectEdit, destination, text_edits};
    use crate::file_ops::{FileOperation, run_all};
    use crate::lsp::position::Encoding;
    use crate::lsp::uri;

    struct Project {
        _dir: tempfile::TempDir,
        root: PathBuf,
    }

    impl Project {
        fn new(files: &[(&str, &str)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap().join("project");
            fs::create_dir(&root).unwrap();
            for (name, text) in files {
                let path = root.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            }
            Self { _dir: dir, root }
        }

        fn uri(&self, name: &str) -> String {
            let path = self.root.join(name);
            uri::from_path(&path).unwrap().as_str().to_owned()
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.root.join(name)).unwrap()
        }

        fn edit(&self) -> ProjectEdit {
            ProjectEdit::new(self.root.clone(), Vec::new())
        }

        /// `changes` の形の答え。
        fn changes(&self, name: &str, edits: &[Value]) -> WorkspaceEdit {
            let mut changes = serde_json::Map::new();
            changes.insert(self.uri(name), json!(edits));
            answer(json!({ "changes": changes }))
        }

        /// `documentChanges` の 1 件。
        fn document(&self, name: &str, edits: &[Value]) -> Value {
            json!({"textDocument": {"uri": self.uri(name), "version": null}, "edits": edits})
        }

        fn rename(&self, from: &str, to: &str) -> Value {
            json!({"kind": "rename", "oldUri": self.uri(from), "newUri": self.uri(to)})
        }
    }

    fn answer(value: Value) -> WorkspaceEdit {
        serde_json::from_value(value).unwrap()
    }

    /// `line` 行目の `start` から `end` までを `text` にする編集。
    fn replace(line: u32, start: u32, end: u32, text: &str) -> Value {
        json!({
            "range": {
                "start": {"line": line, "character": start},
                "end": {"line": line, "character": end}
            },
            "newText": text
        })
    }

    fn apply(edit: ProjectEdit) -> Vec<FileOperation> {
        let operations = edit.into_operations().unwrap();
        let (_, failed) = run_all(operations.clone());
        assert!(failed.is_empty(), "{failed:?}");
        operations
    }

    #[test]
    fn both_changes_and_document_changes_are_read() {
        let project = Project::new(&[("a.ts", "old\n"), ("b.ts", "old\n"), ("c.ts", "old\n")]);
        let mut edit = project.edit();

        edit.add(
            project.changes("a.ts", &[replace(0, 0, 3, "a")]),
            Encoding::Utf16,
        )
        .unwrap();
        edit.add(
            answer(json!({"documentChanges": [
                project.document("b.ts", &[replace(0, 0, 3, "b")])
            ]})),
            Encoding::Utf16,
        )
        .unwrap();
        // 注釈の付いた編集。
        let mut annotated = replace(0, 0, 3, "c");
        annotated["annotationId"] = "id".into();
        edit.add(
            answer(json!({"documentChanges": [project.document("c.ts", &[annotated])]})),
            Encoding::Utf16,
        )
        .unwrap();
        apply(edit);

        assert_eq!(project.read("a.ts"), "a\n");
        assert_eq!(project.read("b.ts"), "b\n");
        assert_eq!(project.read("c.ts"), "c\n");
    }

    #[test]
    fn columns_are_converted_from_the_encoding_of_the_server() {
        // 「😀」は UTF-16 で 2、UTF-32 で 1。
        for (encoding, start) in [(Encoding::Utf16, 5), (Encoding::Utf32, 4)] {
            let project = Project::new(&[("a.ts", "x\n😀日 = old;\n")]);
            let mut edit = project.edit();

            edit.add(
                project.changes("a.ts", &[replace(1, start + 1, start + 4, "new")]),
                encoding,
            )
            .unwrap();
            apply(edit);

            assert_eq!(project.read("a.ts"), "x\n😀日 = new;\n", "{encoding:?}");
        }
    }

    #[test]
    fn edits_after_a_rename_in_the_answer_are_applied_before_moving_to_the_new_path() {
        let project = Project::new(&[("src/a.rs", "old\n"), ("src/lib.rs", "mod a;\n")]);
        let mut edit = project.edit();

        edit.add(
            answer(json!({"documentChanges": [
                project.rename("src/a.rs", "src/b.rs"),
                project.document("src/b.rs", &[replace(0, 0, 3, "new")]),
                project.document("src/lib.rs", &[replace(0, 4, 5, "b")]),
            ]})),
            Encoding::Utf16,
        )
        .unwrap();

        let mut paths: Vec<&Path> = edit.paths().collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                project.root.join("src/a.rs"),
                project.root.join("src/lib.rs")
            ]
        );
        assert_eq!(
            edit.renames(),
            [Move {
                from: project.root.join("src/a.rs"),
                to: project.root.join("src/b.rs"),
            }]
        );

        let operations = apply(edit);

        // 名前の変更が先で、書き換えは移した後のパス。
        assert!(matches!(operations[0], FileOperation::Rename { .. }));
        let rewritten: Vec<_> = operations[1..]
            .iter()
            .map(|operation| match operation {
                FileOperation::Rewrite(rewrite) => rewrite.path().to_path_buf(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert!(rewritten.contains(&project.root.join("src/b.rs")));
        assert_eq!(project.read("src/b.rs"), "new\n");
        assert_eq!(project.read("src/lib.rs"), "mod b;\n");
        assert!(!project.root.join("src/a.rs").exists());
    }

    #[test]
    fn edits_under_a_renamed_directory_are_mapped_back() {
        let project = Project::new(&[("foo/x.rs", "old\n")]);
        let mut edit = project.edit();

        edit.add(
            answer(json!({"documentChanges": [
                project.rename("foo", "bar"),
                project.document("bar/x.rs", &[replace(0, 0, 3, "new")]),
            ]})),
            Encoding::Utf16,
        )
        .unwrap();
        apply(edit);

        assert_eq!(project.read("bar/x.rs"), "new\n");
        assert!(!project.root.join("foo").exists());
    }

    #[test]
    fn destination_follows_the_moves_in_order() {
        let step = |from: &str, to: &str| Move {
            from: from.into(),
            to: to.into(),
        };
        let moves = [step("/p/a", "/p/b"), step("/p/b/x", "/p/c/x")];

        assert_eq!(
            destination(&moves, Path::new("/p/a/x")),
            Path::new("/p/c/x")
        );
        assert_eq!(
            destination(&moves, Path::new("/p/a/y")),
            Path::new("/p/b/y")
        );
        assert_eq!(destination(&moves, Path::new("/p/z")), Path::new("/p/z"));
    }

    #[test]
    fn files_outside_the_project_are_refused() {
        let project = Project::new(&[("a.ts", "old\n")]);
        for name in ["../outside.ts", "sub/../../outside.ts"] {
            let mut edit = project.edit();
            let error = edit
                .add(
                    project.changes(name, &[replace(0, 0, 3, "new")]),
                    Encoding::Utf16,
                )
                .unwrap_err();
            assert!(error.to_string().contains("プロジェクトの外"), "{error}");
        }
        let sibling = project.root.with_file_name("project-2").join("a.ts");
        let mut edit = project.edit();
        assert!(edit.add_file(sibling, Vec::new(), Encoding::Utf16).is_err());
        // 移す先が外のときも断る。
        for (from, to) in [("a.ts", "../a.ts"), ("../a.ts", "a.ts")] {
            let mut edit = project.edit();
            let renaming = answer(json!({"documentChanges": [project.rename(from, to)]}));
            assert!(edit.add(renaming, Encoding::Utf16).is_err(), "{from} {to}");
        }
    }

    #[test]
    fn creating_or_deleting_files_is_refused() {
        let project = Project::new(&[]);
        for kind in ["create", "delete"] {
            let mut edit = project.edit();
            let operation = answer(json!({"documentChanges": [
                {"kind": kind, "uri": project.uri("a.ts")}
            ]}));

            assert!(edit.add(operation, Encoding::Utf16).is_err(), "{kind}");
        }
    }

    #[test]
    fn creating_a_file_that_exists_is_ignored_only_when_the_server_allows_it() {
        let project = Project::new(&[("a.ts", "old\n")]);
        let create = |name: &str, options: Value| {
            answer(json!({"documentChanges": [
                {"kind": "create", "uri": project.uri(name), "options": options},
                project.document("a.ts", &[replace(0, 0, 3, "new")]),
            ]}))
        };
        let allowed = json!({"ignoreIfExists": true});

        // 実際に作ることになるもの。
        let mut edit = project.edit();
        edit.add(create("b.ts", allowed.clone()), Encoding::Utf16)
            .unwrap();
        assert!(edit.into_operations().is_err());
        let overwrite = json!({"ignoreIfExists": true, "overwrite": true});
        for options in [json!({}), overwrite] {
            assert!(
                project
                    .edit()
                    .add(create("a.ts", options), Encoding::Utf16)
                    .is_err()
            );
        }

        let mut edit = project.edit();
        edit.add(create("a.ts", allowed), Encoding::Utf16).unwrap();
        apply(edit);
        assert_eq!(project.read("a.ts"), "new\n");
    }

    #[test]
    fn the_same_edit_from_two_answers_is_applied_once() {
        let project = Project::new(&[("a.ts", "old\n")]);
        let mut edit = project.edit();
        let edits = [replace(0, 0, 3, "new"), replace(0, 0, 0, "// ")];

        for _ in 0..2 {
            edit.add(project.changes("a.ts", &edits), Encoding::Utf16)
                .unwrap();
        }
        apply(edit);

        assert_eq!(project.read("a.ts"), "// new\n");
    }

    #[test]
    fn the_same_insertion_twice_in_one_answer_is_made_twice() {
        let project = Project::new(&[("a.ts", "a\n")]);
        let mut edit = project.edit();

        edit.add(
            project.changes("a.ts", &[replace(0, 0, 0, "x"), replace(0, 0, 0, "x")]),
            Encoding::Utf16,
        )
        .unwrap();
        apply(edit);

        assert_eq!(project.read("a.ts"), "xxa\n");
    }

    #[test]
    fn a_file_that_cannot_be_read_fails_without_operations() {
        let project = Project::new(&[]);
        let mut edit = project.edit();
        edit.add(
            project.changes("missing.ts", &[replace(0, 0, 0, "x")]),
            Encoding::Utf16,
        )
        .unwrap();

        let error = edit.into_operations().unwrap_err();

        assert!(format!("{error:#}").contains("missing.ts"), "{error:#}");
    }

    #[test]
    fn answers_of_text_only_reject_file_operations() {
        let project = Project::new(&[]);

        let files = text_edits(project.changes("a.ts", &[replace(0, 0, 0, "x")])).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, project.root.join("a.ts"));
        let renaming = answer(json!({"documentChanges": [project.rename("a.ts", "b.ts")]}));
        assert!(text_edits(renaming).is_err());
    }
}
