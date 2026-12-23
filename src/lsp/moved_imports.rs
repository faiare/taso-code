//! 一緒に移したファイルどうしの import。
//!
//! TypeScript のサーバーは、移すものごとに「それだけを移したとき」の編集を答える。互いを import
//! するファイルを一緒に移すと、同じ import に、移す前の相手を指す編集と、移す前の自分から見た
//! 編集の 2 つが付く。両方が移った後の場所から見た import に直して、1 つにする。

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use lsp_types::{Position, Range, TextEdit};

use super::workspace_edit::{Move, destination};

/// ファイルごとの編集。
pub type FileEdits = Vec<(PathBuf, Vec<TextEdit>)>;

/// `answers[i]` は、`moves[i]` だけを移したときの編集。
pub fn merge(moves: &[Move], answers: Vec<FileEdits>) -> FileEdits {
    type Place = (PathBuf, (Position, Position));
    let mut places: BTreeMap<Place, Vec<(usize, String)>> = BTreeMap::new();
    for (ix, answer) in answers.into_iter().enumerate() {
        for (path, edits) in answer {
            for TextEdit { range, new_text } in edits {
                places
                    .entry((path.clone(), (range.start, range.end)))
                    .or_default()
                    .push((ix, new_text));
            }
        }
    }
    let mut files: BTreeMap<PathBuf, Vec<TextEdit>> = BTreeMap::new();
    for ((path, (start, end)), texts) in places {
        let text = resolve(moves, &path, texts);
        files
            .entry(path)
            .or_default()
            .push(TextEdit::new(Range::new(start, end), text));
    }
    files.into_iter().collect()
}

/// `importer` の 1 つの import への編集（移すものの番号と、import の文字列）を 1 つにする。
fn resolve(moves: &[Move], importer: &Path, texts: Vec<(usize, String)>) -> String {
    let single = texts.len() == 1;
    // 自分が移ることによる編集は、相手の移る前の場所を指している。相手が移ることによる編集を使う。
    let target = texts
        .iter()
        .position(|(ix, _)| !importer.starts_with(&moves[*ix].from))
        .unwrap_or(0);
    let text = texts
        .into_iter()
        .nth(target)
        .map_or_default(|(_, text)| text);
    // 相対パスでなければ（パスの別名など）、自分の場所によらない。
    if single || !text.starts_with('.') {
        return text;
    }
    let (Some(old_dir), new_path) = (importer.parent(), destination(moves, importer)) else {
        return text;
    };
    let Some(new_dir) = new_path.parent() else {
        return text;
    };
    relative(new_dir, &normalize(&old_dir.join(&text)))
}

/// `.` と `..` を除いたパス。
fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            part => result.push(part),
        }
    }
    result
}

/// `dir` のファイルから `target` を import する相対パス。
fn relative(dir: &Path, target: &Path) -> String {
    let common = dir
        .components()
        .zip(target.components())
        .take_while(|(a, b)| a == b)
        .count();
    let up = dir.components().count() - common;
    let mut parts: Vec<String> = vec!["..".to_owned(); up];
    if up == 0 {
        parts.push(".".to_owned());
    }
    parts.extend(
        target
            .components()
            .skip(common)
            .map(|part| part.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}
