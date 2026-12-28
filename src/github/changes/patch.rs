//! GitHub が返す、見出しのない hunk を、差分の部品が読めるパッチにする。

use std::fmt::Write as _;
use std::ops::Range;
use std::path::Path;

use gpui_kit::component::diff::{DiffFile, DiffLineRange, DiffParseOptions, DiffSide};

use super::api::ChangedFile;
use crate::git::ChangeKind;
use crate::github::visible::has_hidden;
use crate::languages;
use crate::localization::{tr, tr_format};

/// `file` を読む。hunk がなければ、行のないファイルになる。時間がかかりうるので、バックグラウンドで呼ぶ。
pub fn parse(file: &ChangedFile) -> Result<DiffFile, String> {
    let options = DiffParseOptions::new().truncated_hunks(true);
    let parsed = DiffFile::parse_with(&with_header(file), options).map_err(|error| {
        tr_format!(
            "比較を読み取れません: {error}",
            "Couldn't read the diff: {error}",
            "차이를 읽을 수 없습니다: {error}"
        )
    })?;
    let language = languages::language_for(Path::new(file.path.as_ref()));
    parsed
        .into_iter()
        .next()
        .map(|file| file.with_language(language))
        .ok_or_else(|| {
            tr!(
                "比べられる変更はありません",
                "There are no changes to compare",
                "비교할 변경 사항이 없습니다"
            )
            .to_owned()
        })
}

/// `diff --git` からの見出しを付けたパッチ。
fn with_header(file: &ChangedFile) -> String {
    let old_path = file.old_path.as_ref().unwrap_or(&file.path);
    let old = quoted(&format!("a/{old_path}"));
    let new = quoted(&format!("b/{}", file.path));
    let hunks = file.patch.as_deref().unwrap_or_default();
    let mut patch = String::with_capacity(hunks.len() + 4 * (old.len() + new.len()));
    let _ = writeln!(patch, "diff --git {old} {new}");
    let (mut left, mut right) = (old.as_str(), new.as_str());
    match file.kind {
        Some(ChangeKind::Added) => {
            patch.push_str("new file mode 100644\n");
            left = "/dev/null";
        }
        Some(ChangeKind::Deleted) => {
            patch.push_str("deleted file mode 100644\n");
            right = "/dev/null";
        }
        Some(kind @ (ChangeKind::Renamed | ChangeKind::Copied)) => {
            let verb = if kind == ChangeKind::Copied {
                "copy"
            } else {
                "rename"
            };
            let (from, to) = (quoted(old_path), quoted(&file.path));
            let _ = writeln!(patch, "{verb} from {from}\n{verb} to {to}");
        }
        _ => {}
    }
    let _ = writeln!(patch, "--- {left}\n+++ {right}");
    patch.push_str(hunks);
    patch
}

/// `git` の書き方で引用したパス。空白・引用符・改行を含む名前も、取り違えずに読める。
fn quoted(path: &str) -> String {
    let mut text = String::with_capacity(path.len() + 2);
    text.push('"');
    for character in path.chars() {
        match character {
            '"' | '\\' => {
                text.push('\\');
                text.push(character);
            }
            character if character.is_ascii_control() => {
                let _ = write!(text, "\\{:03o}", u32::from(character));
            }
            character => text.push(character),
        }
    }
    text.push('"');
    text
}

/// `range` の始まりと終わりが、`patch` の 1 つの hunk に入っているか。GitHub は、またがる範囲への
/// コメントを断る。
pub fn is_in_one_hunk(patch: &str, range: &DiffLineRange) -> bool {
    patch.lines().filter_map(hunk_lines).any(|(old, new)| {
        let contains = |side: DiffSide, line: usize| match side {
            DiffSide::Original => old.contains(&line),
            DiffSide::Modified => new.contains(&line),
        };
        contains(range.side(), range.start()) && contains(range.end_side(), range.end())
    })
}

/// 並びを変える文字か、見えない文字のある行。変えていない行は、変更の後の行で表す。
pub fn hidden_lines(file: &ChangedFile) -> Vec<(DiffSide, usize)> {
    let mut found = Vec::new();
    let (mut old, mut new) = (0, 0);
    for line in file.patch.as_deref().unwrap_or_default().lines() {
        if let Some((old_lines, new_lines)) = hunk_lines(line) {
            (old, new) = (old_lines.start, new_lines.start);
            // 見出しに続く、関数の名前など。
            if has_hidden(line) {
                found.push((DiffSide::Modified, new));
            }
            continue;
        }
        let mut characters = line.chars();
        let position = match characters.next() {
            Some('-') => (DiffSide::Original, old),
            Some('\\') => continue,
            _ => (DiffSide::Modified, new),
        };
        if position.0 == DiffSide::Original {
            old += 1;
        } else {
            new += 1;
            if !line.starts_with('+') {
                old += 1;
            }
        }
        // ファイルの先頭に付く BOM はよくあるので、数えない。
        let text = characters.as_str();
        if has_hidden(text.strip_prefix('\u{feff}').unwrap_or(text)) {
            found.push(position);
        }
    }
    found
}

/// hunk の見出しなら、変更の前と後の行の範囲。hunk の中の行は、必ず空白・`+`・`-` で始まる。
fn hunk_lines(line: &str) -> Option<(Range<usize>, Range<usize>)> {
    let (range_text, _) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = range_text.split_once(" +")?;
    let range = |text: &str| {
        let (first, count) = text.split_once(',').unwrap_or((text, "1"));
        let first: usize = first.parse().ok()?;
        Some(first..first.checked_add(count.parse().ok()?)?)
    };
    Some((range(old)?, range(new)?))
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::diff::{DiffFileStatus, DiffLineRange, DiffSide};

    use super::{is_in_one_hunk, parse};
    use crate::git::ChangeKind;
    use crate::github::changes::api::ChangedFile;

    const PATCH: &str = "@@ -1,2 +1,3 @@ fn main() {\n one\n-two\n+2\n+@@ -9 +9 @@\n@@ -10 +11 @@\n-ten\n+10\n\\ No newline at end of file";

    fn file(kind: ChangeKind, name: &str, patch: Option<&'static str>) -> ChangedFile {
        ChangedFile {
            path: name.to_owned().into(),
            old_path: None,
            kind: Some(kind),
            additions: 0,
            deletions: 0,
            patch: patch.map(Into::into),
        }
    }

    #[test]
    fn hunks_without_a_header_are_read_whatever_the_name_is() {
        for path in [
            "src/main.rs",
            "日本語 の.txt",
            "a b/b/c.txt",
            "quote\"\\d\n.txt",
        ] {
            let parsed = parse(&file(ChangeKind::Modified, path, Some(PATCH))).unwrap();
            assert_eq!(parsed.path().as_ref(), path);
            assert_eq!(parsed.status(), DiffFileStatus::Modified);
            assert_eq!((parsed.additions(), parsed.deletions()), (3, 2));
        }
    }

    #[test]
    fn added_deleted_and_renamed_files_keep_their_status() {
        let added = file(ChangeKind::Added, "a.txt", Some("@@ -0,0 +1 @@\n+one"));
        let deleted = file(ChangeKind::Deleted, "a.txt", Some("@@ -1 +0,0 @@\n-one"));
        let mut renamed = file(ChangeKind::Renamed, "new name.txt", Some(PATCH));
        renamed.old_path = Some("old name.txt".into());
        assert_eq!(parse(&added).unwrap().status(), DiffFileStatus::Added);
        assert_eq!(parse(&deleted).unwrap().status(), DiffFileStatus::Deleted);
        let renamed = parse(&renamed).unwrap();
        assert_eq!(renamed.status(), DiffFileStatus::Renamed);
        assert_eq!(renamed.original_path().unwrap().as_ref(), "old name.txt");
        assert_eq!(renamed.path().as_ref(), "new name.txt");
    }

    #[test]
    fn a_file_without_a_patch_has_no_lines() {
        for kind in [
            ChangeKind::Added,
            ChangeKind::Deleted,
            ChangeKind::Modified,
            ChangeKind::Renamed,
        ] {
            let parsed = parse(&file(kind, "logo.png", None)).unwrap();
            assert_eq!(parsed.path().as_ref(), "logo.png");
            assert_eq!(parsed.source_lines().count(), 0);
        }
    }

    #[test]
    fn a_range_must_stay_in_one_hunk() {
        let range = |side, start, end_side, end| {
            DiffLineRange::new("a", side, start, end).with_end_side(end_side)
        };
        assert!(is_in_one_hunk(
            PATCH,
            &range(DiffSide::Modified, 1, DiffSide::Modified, 3)
        ));
        assert!(is_in_one_hunk(
            PATCH,
            &range(DiffSide::Original, 2, DiffSide::Modified, 3)
        ));
        assert!(is_in_one_hunk(
            PATCH,
            &range(DiffSide::Original, 10, DiffSide::Original, 10)
        ));
        assert!(!is_in_one_hunk(
            PATCH,
            &range(DiffSide::Modified, 1, DiffSide::Modified, 11)
        ));
        // 本文にある `@@` は見出しではない。
        assert!(!is_in_one_hunk(
            PATCH,
            &range(DiffSide::Modified, 9, DiffSide::Modified, 9)
        ));
    }
}
