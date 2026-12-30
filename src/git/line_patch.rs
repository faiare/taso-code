//! ファイル全体の入ったパッチから、選んだ行だけをインデックスに入れる（取り除く）パッチを作る。
//!
//! 中身は UTF-8 とは限らないので、バイト列のまま扱う。

use std::ops::Range;

/// 選んだ行。元の版と新しい版の、1 から数えた行番号の範囲。
///
/// 左右に並べた比較の 1 行を単位に選ぶ。書き換えた行は、どちらの版の行を選んでも、削除と追加の両方を
/// 選んだことになる。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PickedLines {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// パッチをインデックスに当てる向き。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// 元の版がインデックス。選んだ変更を加える。
    Stage,
    /// 新しい版がインデックス。選んだ変更を取り除く。
    Unstage,
}

/// 改行まで含む 1 行。改行のない最後の行なら、改行を含まない。
type Line<'a> = &'a [u8];

/// 左右に並べた 1 行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row<'a> {
    Same(Line<'a>),
    Changed {
        old: Option<Line<'a>>,
        new: Option<Line<'a>>,
    },
}

/// ファイルが、片方の版にしかないか。`mode` はそのファイルのモード。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Presence<'a> {
    Both,
    OnlyNew { mode: &'a [u8] },
    OnlyOld { mode: &'a [u8] },
}

struct FilePatch<'a> {
    presence: Presence<'a>,
    rows: Vec<Row<'a>>,
}

/// 続いて変わった行のまとまりを、前から順に並べる。行を選んで当てられないパッチなら `None`。
pub fn blocks(patch: &[u8]) -> Option<Vec<PickedLines>> {
    let patch = parse(patch)?;
    let mut blocks: Vec<PickedLines> = Vec::new();
    let (mut old_line, mut new_line) = (1, 1);
    let mut in_block = false;
    for row in &patch.rows {
        let (old, new) = match row {
            Row::Same(_) => (1, 1),
            Row::Changed { old, new } => (usize::from(old.is_some()), usize::from(new.is_some())),
        };
        let changed = matches!(row, Row::Changed { .. });
        if changed && !in_block {
            blocks.push(PickedLines {
                old: old_line..old_line,
                new: new_line..new_line,
            });
        }
        old_line += old;
        new_line += new;
        if changed && let Some(block) = blocks.last_mut() {
            block.old.end = old_line;
            block.new.end = new_line;
        }
        in_block = changed;
    }
    Some(blocks)
}

/// ファイル全体の入った `patch` のうち、`picked` の変更だけを、ファイル `name` のインデックスの中身に当てる
/// パッチ。[`Direction::Unstage`] のものは `--reverse` で当てる。選んだ変更がないか、行を選んで
/// 当てられないパッチなら `None`。
///
/// 選ばなかった変更は、インデックスの側の行をそのまま残す。モードの変更は入れない。
pub fn picked_patch(
    patch: &[u8],
    name: &str,
    picked: &PickedLines,
    direction: Direction,
) -> Option<Vec<u8>> {
    let patch = parse(patch)?;
    let edits = edits(&patch.rows, picked, direction)?;
    Some(write(&edits, patch.presence, name, direction))
}

/// 当てる前と後の 1 行。同じ行を残すなら、両方に同じものが入る。
struct Edit<'a> {
    before: Option<Line<'a>>,
    after: Option<Line<'a>>,
    /// 後の行に、前にはない改行を足すか。
    terminator: &'static [u8],
}

fn edits<'a>(
    rows: &[Row<'a>],
    picked: &PickedLines,
    direction: Direction,
) -> Option<Vec<Edit<'a>>> {
    let edit = |before, after| Edit {
        before,
        after,
        terminator: b"",
    };
    let mut edits = Vec::new();
    let mut any = false;
    let (mut old_line, mut new_line) = (0, 0);
    for row in rows {
        match *row {
            Row::Same(line) => {
                old_line += 1;
                new_line += 1;
                edits.push(edit(Some(line), Some(line)));
            }
            Row::Changed { old, new } => {
                old_line += usize::from(old.is_some());
                new_line += usize::from(new.is_some());
                let is_picked = old.is_some() && picked.old.contains(&old_line)
                    || new.is_some() && picked.new.contains(&new_line);
                any |= is_picked;
                let (before, after) = match direction {
                    Direction::Stage => (old, new),
                    Direction::Unstage => (new, old),
                };
                if is_picked {
                    // 左右の組の順に並べる。残した行と入れた行が、比較で見えるとおりの順になる。
                    edits.extend(before.map(|line| edit(Some(line), None)));
                    edits.extend(after.map(|line| edit(None, Some(line))));
                } else if before.is_some() {
                    edits.push(edit(before, before));
                }
            }
        }
    }
    if !any {
        return None;
    }
    // 改行のない行は、ファイルの最後にしか置けない。後ろに行が続くようになったら、改行を足す。
    let terminator: &[u8] = if edits
        .iter()
        .filter_map(|edit| edit.after)
        .find(|line| line.ends_with(b"\n"))
        .is_some_and(|line| line.ends_with(b"\r\n"))
    {
        b"\r\n"
    } else {
        b"\n"
    };
    let last = edits.iter().rposition(|edit| edit.after.is_some());
    for edit in &mut edits[..last.unwrap_or(0)] {
        if edit.after.is_some_and(|line| !line.ends_with(b"\n")) {
            edit.terminator = terminator;
        }
    }
    Some(edits)
}

fn write(edits: &[Edit], presence: Presence, name: &str, direction: Direction) -> Vec<u8> {
    // `--reverse` で当てるものは、新旧を逆に書く。
    let (before, after) = match direction {
        Direction::Stage => (b'-', b'+'),
        Direction::Unstage => (b'+', b'-'),
    };
    let mut body = Vec::new();
    let mut counts = [0_usize; 2];
    let mut push = |sign: u8, line: Line, terminator: &[u8]| {
        counts[0] += usize::from(sign != b'+');
        counts[1] += usize::from(sign != b'-');
        body.push(sign);
        body.extend_from_slice(line);
        body.extend_from_slice(terminator);
        if !body.ends_with(b"\n") {
            body.extend_from_slice(b"\n\\ No newline at end of file\n");
        }
    };
    for edit in edits {
        if edit.before == edit.after && edit.terminator.is_empty() {
            if let Some(line) = edit.before {
                push(b' ', line, b"");
            }
            continue;
        }
        if let Some(line) = edit.before {
            push(before, line, b"");
        }
        if let Some(line) = edit.after {
            push(after, line, edit.terminator);
        }
    }
    let [old_count, new_count] = counts;
    let (old_name, new_name) = (quoted("a/", name), quoted("b/", name));
    let mut patch = format!("diff --git {old_name} {new_name}\n").into_bytes();
    let (mut old_name, mut new_name) = (old_name.as_str(), new_name.as_str());
    // 一部だけを当てるなら、残した行のあるファイルの変更になる。
    let mode_line = match presence {
        Presence::OnlyNew { mode } if old_count == 0 => {
            old_name = "/dev/null";
            Some(("new", mode))
        }
        Presence::OnlyOld { mode } if new_count == 0 => {
            new_name = "/dev/null";
            Some(("deleted", mode))
        }
        _ => None,
    };
    if let Some((what, mode)) = mode_line {
        patch.extend_from_slice(format!("{what} file mode ").as_bytes());
        patch.extend_from_slice(mode);
        patch.push(b'\n');
    }
    let start = |count: usize| usize::from(count > 0);
    patch.extend_from_slice(
        format!(
            "--- {old_name}\n+++ {new_name}\n@@ -{},{old_count} +{},{new_count} @@\n",
            start(old_count),
            start(new_count),
        )
        .as_bytes(),
    );
    patch.extend_from_slice(&body);
    patch
}

/// パッチの見出しに書く名前。空白や記号を取り違えないよう、いつも引用符で囲む。
fn quoted(prefix: &str, path: &str) -> String {
    use std::fmt::Write as _;

    let mut quoted = format!("\"{prefix}");
    for byte in path.bytes() {
        match byte {
            b'"' | b'\\' => {
                quoted.push('\\');
                quoted.push(char::from(byte));
            }
            b' '..=b'~' => quoted.push(char::from(byte)),
            _ => {
                let _ = write!(quoted, "\\{byte:03o}");
            }
        }
    }
    quoted.push('"');
    quoted
}

/// ファイル 1 つ分の、全体の入ったパッチを読む。行を選んで当てられないもの（バイナリ・リンク・
/// サブモジュール・種類の変更・中身の変わらないもの）なら `None`。
fn parse(patch: &[u8]) -> Option<FilePatch<'_>> {
    let mut lines = patch.split_inclusive(|&byte| byte == b'\n');
    // 前に、`git` の知らせが出ることがある。
    lines.find(|line| line.starts_with(b"diff --git "))?;
    let mut presence = Presence::Both;
    let (mut old_left, mut new_left) = loop {
        let line = lines.next()?.trim_ascii_end();
        if let Some(ranges) = line.strip_prefix(b"@@ ") {
            break hunk_counts(ranges)?;
        }
        let field = |name: &str| line.strip_prefix(name.as_bytes());
        let mode = if let Some(mode) = field("new file mode ") {
            presence = Presence::OnlyNew { mode };
            mode
        } else if let Some(mode) = field("deleted file mode ") {
            presence = Presence::OnlyOld { mode };
            mode
        } else if let Some(mode) = field("old mode ").or_else(|| field("new mode ")) {
            mode
        } else if let Some(index) = field("index ") {
            // モードが変わっていれば、ここには出ない。
            match index.iter().position(|&byte| byte == b' ') {
                Some(at) => &index[at + 1..],
                None => continue,
            }
        } else {
            continue;
        };
        if !matches!(mode, b"100644" | b"100755") {
            return None;
        }
    };

    let mut rows = Vec::new();
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    let mut lines = lines.peekable();
    while old_left > 0 || new_left > 0 {
        let line = lines.next()?;
        // `diff.suppressBlankEmpty` を有効にすると、空の行の前の空白がなくなる。
        let (tag, mut text) = match line {
            b"\n" => (b' ', line),
            _ => (*line.first()?, &line[1..]),
        };
        if lines.next_if(|next| next.starts_with(b"\\")).is_some() {
            text = text.strip_suffix(b"\n")?;
        }
        if tag != b'+' {
            old_left = old_left.checked_sub(1)?;
        }
        if tag != b'-' {
            new_left = new_left.checked_sub(1)?;
        }
        match tag {
            b' ' => {
                pair(&mut rows, &mut removed, &mut added);
                rows.push(Row::Same(text));
            }
            b'-' => removed.push(text),
            b'+' => added.push(text),
            _ => return None,
        }
    }
    pair(&mut rows, &mut removed, &mut added);
    // 塊が分かれているなら、ファイル全体が入っていない。種類の変更は、2 つのファイルの変更になる。
    lines
        .next()
        .is_none()
        .then_some(FilePatch { presence, rows })
}

/// 続いて変わった行を、比較の画面と同じく、前から順に左右に組む。
fn pair<'a>(rows: &mut Vec<Row<'a>>, removed: &mut Vec<Line<'a>>, added: &mut Vec<Line<'a>>) {
    for ix in 0..removed.len().max(added.len()) {
        rows.push(Row::Changed {
            old: removed.get(ix).copied(),
            new: added.get(ix).copied(),
        });
    }
    removed.clear();
    added.clear();
}

/// `-1,3 +1,4 @@ …` の、新旧の行数。
fn hunk_counts(ranges: &[u8]) -> Option<(usize, usize)> {
    let mut fields = std::str::from_utf8(ranges.split(|&byte| byte == b'@').next()?)
        .ok()?
        .split_ascii_whitespace();
    let mut count = |sign| {
        let range = fields.next()?.strip_prefix(sign)?;
        range
            .split_once(',')
            .map_or(Some(1), |(_, count)| count.parse().ok())
    };
    Some((count('-')?, count('+')?))
}

#[cfg(test)]
mod tests {
    use super::{Direction, PickedLines, blocks, picked_patch, quoted};

    const HEADER: &str =
        "diff --git a/a.txt b/a.txt\nindex 1..2 100644\n--- a/a.txt\n+++ b/a.txt\n";

    fn old(lines: std::ops::Range<usize>) -> PickedLines {
        PickedLines {
            old: lines,
            new: 0..0,
        }
    }

    fn new(lines: std::ops::Range<usize>) -> PickedLines {
        PickedLines {
            old: 0..0,
            new: lines,
        }
    }

    /// 作ったパッチの `@@` からの部分。
    fn body(patch: &str, picked: &PickedLines, direction: Direction) -> String {
        let patch = picked_patch(patch.as_bytes(), "a.txt", picked, direction).expect("a patch");
        let patch = String::from_utf8(patch).unwrap();
        patch[patch.find("@@").unwrap()..].to_owned()
    }

    #[test]
    fn blocks_are_runs_of_changed_lines() {
        let patch = format!("{HEADER}@@ -1,5 +1,5 @@\n-a\n+A\n+B\n c\n d\n-e\n-f\n+F\n");

        assert_eq!(
            blocks(patch.as_bytes()).unwrap(),
            [
                PickedLines {
                    old: 1..2,
                    new: 1..3
                },
                PickedLines {
                    old: 4..6,
                    new: 5..6
                },
            ]
        );
    }

    #[test]
    fn a_picked_line_takes_its_pair_and_keeps_the_order_shown() {
        let patch = format!("{HEADER}@@ -1,3 +1,3 @@\n-a\n-b\n+A\n+B\n c\n");

        for picked in [old(1..2), new(1..2)] {
            assert_eq!(
                body(&patch, &picked, Direction::Stage),
                "@@ -1,3 +1,3 @@\n-a\n+A\n b\n c\n"
            );
            assert_eq!(
                body(&patch, &picked, Direction::Unstage),
                "@@ -1,3 +1,3 @@\n+A\n-a\n B\n c\n"
            );
        }
    }

    #[test]
    fn unpicked_additions_are_dropped_and_unpicked_removals_are_kept() {
        let patch = format!("{HEADER}@@ -1,3 +1,3 @@\n-a\n b\n c\n+d\n");

        assert_eq!(
            body(&patch, &new(3..4), Direction::Stage),
            "@@ -1,3 +1,4 @@\n a\n b\n c\n+d\n"
        );
        assert_eq!(
            body(&patch, &old(1..2), Direction::Stage),
            "@@ -1,3 +1,2 @@\n-a\n b\n c\n"
        );
        assert_eq!(
            body(&patch, &new(3..4), Direction::Unstage),
            "@@ -1,2 +1,3 @@\n b\n c\n+d\n"
        );
    }

    #[test]
    fn a_line_without_a_line_break_gets_one_when_lines_follow_it() {
        let end = "\\ No newline at end of file";
        let patch = format!("{HEADER}@@ -1,2 +1,3 @@\n a\r\n-b\n{end}\n+b\r\n+c\r\n");

        assert_eq!(
            body(&patch, &new(3..4), Direction::Stage),
            format!("@@ -1,2 +1,3 @@\n a\r\n-b\n{end}\n+b\r\n+c\r\n")
        );

        let patch = format!("{HEADER}@@ -1,2 +1 @@\n-a\n-b\n+A\n{end}\n");
        assert_eq!(
            body(&patch, &new(1..2), Direction::Stage),
            "@@ -1,2 +1,2 @@\n-a\n+A\n b\n"
        );
    }

    #[test]
    fn part_of_a_deleted_file_is_a_change_and_all_of_it_a_deletion() {
        let patch = "diff --git a/a.txt b/a.txt\ndeleted file mode 100755\nindex 1..0\n\
                     --- a/a.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n";
        let make = |picked| {
            let patch = picked_patch(patch.as_bytes(), "a.txt", &picked, Direction::Stage);
            String::from_utf8(patch.unwrap()).unwrap()
        };

        assert_eq!(
            make(old(1..2)),
            "diff --git \"a/a.txt\" \"b/a.txt\"\n--- \"a/a.txt\"\n+++ \"b/a.txt\"\n\
             @@ -1,2 +1,1 @@\n-a\n b\n"
        );
        assert_eq!(
            make(old(1..3)),
            "diff --git \"a/a.txt\" \"b/a.txt\"\ndeleted file mode 100755\n--- \"a/a.txt\"\n\
             +++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n"
        );
    }

    #[test]
    fn nothing_is_made_without_a_picked_change() {
        let patch = format!("{HEADER}@@ -1,2 +1,2 @@\n a\n-b\n+B\n");

        for picked in [old(1..2), PickedLines::default()] {
            let made = picked_patch(patch.as_bytes(), "a.txt", &picked, Direction::Stage);
            assert_eq!(made, None);
        }
    }

    #[test]
    fn patches_that_are_not_lines_of_one_plain_file_are_refused() {
        let one = "@@ -1 +1 @@\n-a\n+b\n";
        for patch in [
            String::new(),
            "diff --git a/a b/a\nold mode 100644\nnew mode 100755\n".into(),
            "diff --git a/a b/a\nindex 1..2 100644\nBinary files a/a and b/a differ\n".into(),
            format!("diff --git a/a b/a\nindex 1..2 160000\n--- a/a\n+++ b/a\n{one}"),
            format!("diff --git a/a b/a\nindex 1..2 120000\n--- a/a\n+++ b/a\n{one}"),
            format!("{HEADER}{one}{HEADER}{one}"),
            format!("{HEADER}{one}@@ -9 +9 @@\n-a\n+b\n"),
            format!("{HEADER}@@ -1,2 +1,2 @@\n-a\n"),
        ] {
            assert_eq!(blocks(patch.as_bytes()), None, "{patch}");
        }
    }

    #[test]
    fn names_are_quoted() {
        assert_eq!(quoted("a/", "b \"c\"\\d"), r#""a/b \"c\"\\d""#);
        assert_eq!(quoted("a/", "あ\n"), r#""a/\343\201\202\012""#);
    }
}
