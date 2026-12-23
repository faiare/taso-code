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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use lsp_types::{Position, Range, TextEdit};

    use super::{FileEdits, merge};
    use crate::lsp::workspace_edit::Move;

    fn step(from: &str, to: &str) -> Move {
        Move {
            from: from.into(),
            to: to.into(),
        }
    }

    fn edit(line: u32, text: &str) -> TextEdit {
        let range = Range::new(Position::new(line, 8), Position::new(line, 12));
        TextEdit::new(range, text.to_owned())
    }

    fn answer(files: &[(&str, &str)]) -> FileEdits {
        files
            .iter()
            .map(|(path, text)| (PathBuf::from(path), vec![edit(0, text)]))
            .collect()
    }

    #[test]
    fn files_importing_each_other_moved_together_keep_their_relative_imports() {
        let moves = [
            step("/p/a.ts", "/p/lib/a.ts"),
            step("/p/b.ts", "/p/lib/b.ts"),
        ];
        let answers = vec![
            answer(&[("/p/a.ts", "../b"), ("/p/b.ts", "./lib/a")]),
            answer(&[("/p/b.ts", "../a"), ("/p/a.ts", "./lib/b")]),
        ];

        assert_eq!(
            merge(&moves, answers),
            answer(&[("/p/a.ts", "./b"), ("/p/b.ts", "./a")])
        );
    }

    #[test]
    fn files_from_different_directories_import_each_other_from_their_new_places() {
        let moves = [
            step("/p/x/deep/a.ts", "/p/lib/a.ts"),
            step("/p/y/b.ts", "/p/lib/b.ts"),
        ];
        let answers = vec![
            answer(&[("/p/x/deep/a.ts", "../y/b"), ("/p/y/b.ts", "../lib/a")]),
            answer(&[
                ("/p/y/b.ts", "../x/deep/a"),
                ("/p/x/deep/a.ts", "../../lib/b"),
            ]),
        ];

        assert_eq!(
            merge(&moves, answers),
            answer(&[("/p/x/deep/a.ts", "./b"), ("/p/y/b.ts", "./a")])
        );
    }

    #[test]
    fn imports_between_different_destinations_go_up_and_down() {
        let moves = [
            step("/p/a.ts", "/p/q/r/a.ts"),
            step("/p/s/b.ts", "/p/t/b.ts"),
        ];
        let answers = vec![
            answer(&[("/p/a.ts", "../../s/b")]),
            answer(&[("/p/a.ts", "./t/b")]),
        ];

        assert_eq!(merge(&moves, answers), answer(&[("/p/a.ts", "../../t/b")]));
    }

    #[test]
    fn an_importer_inside_a_moved_directory_is_placed_by_the_directory() {
        let moves = [step("/p/a", "/p/lib/a"), step("/p/b.ts", "/p/lib/b.ts")];
        let answers = vec![
            answer(&[("/p/a/x.ts", "../../b")]),
            answer(&[("/p/a/x.ts", "../lib/b")]),
        ];

        assert_eq!(merge(&moves, answers), answer(&[("/p/a/x.ts", "../b")]));
    }

    #[test]
    fn specifiers_that_are_not_relative_are_kept() {
        let moves = [
            step("/p/a.ts", "/p/lib/a.ts"),
            step("/p/b.ts", "/p/lib/b.ts"),
        ];
        let answers = vec![
            answer(&[("/p/a.ts", "@/b")]),
            answer(&[("/p/a.ts", "@/lib/b")]),
        ];

        assert_eq!(merge(&moves, answers), answer(&[("/p/a.ts", "@/lib/b")]));
    }

    #[test]
    fn edits_made_by_only_one_move_are_kept() {
        let moves = [
            step("/p/a.ts", "/p/lib/a.ts"),
            step("/p/b.ts", "/p/lib/b.ts"),
        ];
        let answers = vec![
            vec![
                // 移すもの自身の import（移らない相手）と、移らないファイルの import。
                ("/p/a.ts".into(), vec![edit(1, "../c")]),
                ("/p/main.ts".into(), vec![edit(0, "./lib/a")]),
            ],
            vec![("/p/main.ts".into(), vec![edit(1, "./lib/b")])],
        ];

        assert_eq!(
            merge(&moves, answers),
            [
                (PathBuf::from("/p/a.ts"), vec![edit(1, "../c")]),
                (
                    PathBuf::from("/p/main.ts"),
                    vec![edit(0, "./lib/a"), edit(1, "./lib/b")]
                ),
            ]
        );
    }
}
