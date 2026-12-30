//! 競合しているファイルの読み取りと、解決。
//!
//! 中身を選べるのは、`git` が印（`<<<<<<<` など）を付けたテキストだけ。ほかは、どちらかの側を丸ごと
//! 選ぶ。印の付いた中身を、解決したことにしてステージさせない。

use std::fs;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::{self, Read as _};
use std::ops::Range;
use std::path::Path;

use super::{GitError, Repository, Result, git_command, run_with_input};
use crate::document::{self, LoadError};
use crate::line_hunks::Lines;
use crate::localization::{tr, tr_format};

/// 印の文字の数の既定。`.gitattributes` の `conflict-marker-size` で変えられる。
const MARKER_SIZE: usize = 7;

/// 競合の 2 つの側。`git` の呼び方と同じで、リベースではリベース先が `Ours` になる。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Ours,
    Theirs,
}

impl Side {
    pub const ALL: [Self; 2] = [Self::Ours, Self::Theirs];

    fn option(self) -> &'static str {
        match self {
            Self::Ours => "--ours",
            Self::Theirs => "--theirs",
        }
    }
}

/// 1 つの競合で、残すもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Ours,
    Theirs,
    /// 自分の側に、相手の側を続ける。
    Both,
}

/// 印で囲まれた 1 つの競合。行は 0 から数える。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    /// 印も含む、すべての行。
    pub lines: Range<usize>,
    pub ours: Range<usize>,
    pub theirs: Range<usize>,
}

/// 印の並びが崩れていて、どこまでがどちらの側かを決められない。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unclear;

/// 競合しているファイル。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// 自分の側と相手の側に、ファイルがあるか（なければ、その側で削除された）。
    pub exists: [bool; 2],
    pub content: Content,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    /// 印の付いたテキスト。すべて手で直した後は、`regions` が空になる。
    Text {
        text: String,
        regions: std::result::Result<Vec<Region>, Unclear>,
    },
    /// 印がないので、どちらかの側を丸ごと選ぶ。
    Whole {
        reason: WholeReason,
        /// 読んだときの作業ツリーのファイル。選ぶときに、変わっていないことを確かめる。
        fingerprint: Option<u64>,
        /// どの版とも違う中身になっているか。選ぶと失われる。
        is_edited: bool,
    },
    /// サブモジュール。
    Submodule,
}

/// 競合を部分ごとに選べない理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WholeReason {
    /// 片方か両方の側で削除された。
    Deleted,
    /// UTF-8 のテキストではない。
    Binary,
    TooLarge,
    /// シンボリックリンクなど、ふつうのファイルではない。
    Special,
    /// `git` が印を付けなかった。
    Unmarked,
    /// 作業ツリーにファイルがない。
    Missing,
}

/// インデックスにある、競合の 1 つの版。
struct Version {
    mode: String,
    oid: String,
    /// 1 が分かれる前、2 が自分の側、3 が相手の側。
    stage: usize,
    path: String,
}

impl Version {
    fn is_regular(&self) -> bool {
        self.mode.starts_with("100")
    }
}

/// `ls-files --unmerged -z` の出力を読む。
fn parse_unmerged(output: &str) -> Vec<Version> {
    output
        .split_terminator('\0')
        .filter_map(|record| {
            let (info, path) = record.split_once('\t')?;
            let mut info = info.split(' ');
            Some(Version {
                mode: info.next()?.to_owned(),
                oid: info.next()?.to_owned(),
                stage: info.next()?.parse().ok()?,
                path: path.to_owned(),
            })
        })
        .collect()
}

/// `line` が `size` 個の `mark` で始まる印か。
fn is_marker(line: &str, mark: char, size: usize) -> bool {
    let rest = line.trim_start_matches(mark);
    line.len() - rest.len() == size && (rest.is_empty() || rest.starts_with([' ', '\r', '\n']))
}

/// `text` の中の競合。
pub fn regions(text: &str, size: usize) -> std::result::Result<Vec<Region>, Unclear> {
    /// 読んでいる所。
    enum Part {
        Outside,
        Ours {
            start: usize,
        },
        Base {
            start: usize,
            ours: Range<usize>,
        },
        Theirs {
            start: usize,
            ours: Range<usize>,
            from: usize,
        },
    }
    let mut regions = Vec::new();
    let mut part = Part::Outside;
    for (ix, line) in text.split_inclusive('\n').enumerate() {
        let is = |mark| is_marker(line, mark, size);
        part = match part {
            Part::Outside if is('<') => Part::Ours { start: ix },
            Part::Outside => Part::Outside,
            _ if is('<') => return Err(Unclear),
            Part::Ours { start } if is('|') => Part::Base {
                start,
                ours: start + 1..ix,
            },
            Part::Ours { start } if is('=') => Part::Theirs {
                start,
                ours: start + 1..ix,
                from: ix + 1,
            },
            Part::Base { start, ours } if is('=') => Part::Theirs {
                start,
                ours,
                from: ix + 1,
            },
            Part::Theirs { start, ours, from } if is('>') => {
                regions.push(Region {
                    lines: start..ix + 1,
                    ours,
                    theirs: from..ix,
                });
                Part::Outside
            }
            // 中身にも区切りと同じ行がある（マークダウンの見出しなど）。どれが区切りか分からない。
            Part::Theirs { .. } if is('=') => return Err(Unclear),
            Part::Ours { .. } | Part::Base { .. } if is('>') => return Err(Unclear),
            part => part,
        };
    }
    match part {
        Part::Outside => Ok(regions),
        _ => Err(Unclear),
    }
}

/// `text` の `regions` を、`choices` のとおりに置き換える。選んでいないものは、印ごと残す。
pub fn resolve(text: &str, regions: &[Region], choices: &[Option<Choice>]) -> String {
    let lines = Lines::of(text);
    let mut resolved = String::with_capacity(text.len());
    let mut end = 0;
    for (region, choice) in regions.iter().zip(choices) {
        resolved.push_str(lines.text(&(end..region.lines.start)));
        match choice {
            Some(Choice::Ours) => resolved.push_str(lines.text(&region.ours)),
            Some(Choice::Theirs) => resolved.push_str(lines.text(&region.theirs)),
            Some(Choice::Both) => {
                resolved.push_str(lines.text(&region.ours));
                resolved.push_str(lines.text(&region.theirs));
            }
            None => resolved.push_str(lines.text(&region.lines)),
        }
        end = region.lines.end;
    }
    resolved.push_str(&text[lines.bytes(&(end..end)).start..]);
    resolved
}

/// 競合の始まりと終わりの印の名前を `names`（自分の側・相手の側。`None` なら元のまま）に替え、印の
/// 大きさを既定に揃えたもの。行の数は変わらない。
pub fn relabel(text: &str, regions: &[Region], names: [Option<&str>; 2]) -> String {
    let mut relabeled = String::with_capacity(text.len());
    let mut regions = regions.iter().peekable();
    for (ix, line) in text.split_inclusive('\n').enumerate() {
        let label = |name: Option<&str>, mark| {
            let old = line.trim_start_matches(mark).trim();
            name.unwrap_or(old).to_owned()
        };
        while regions.next_if(|region| region.lines.end <= ix).is_some() {}
        let marker = regions
            .peek()
            .filter(|region| region.lines.contains(&ix))
            .and_then(|region| {
                if ix == region.lines.start {
                    Some(format!("<<<<<<< {}", label(names[0], '<')))
                } else if ix + 1 == region.lines.end {
                    Some(format!(">>>>>>> {}", label(names[1], '>')))
                } else if ix + 1 == region.theirs.start {
                    Some("=======".to_owned())
                } else if ix == region.ours.end {
                    Some("|||||||".to_owned())
                } else {
                    None
                }
            });
        match marker {
            Some(marker) => {
                let content = line.trim_end_matches(['\n', '\r']);
                relabeled.push_str(&marker);
                relabeled.push_str(&line[content.len()..]);
            }
            None => relabeled.push_str(line),
        }
    }
    relabeled
}

/// 読み直した競合 `new` に、前の選択を引き継ぐ。中身の変わらない競合だけが対象。
pub fn carry_choices(
    old: (&str, &[Region], &[Option<Choice>]),
    new: (&str, &[Region]),
) -> Vec<Option<Choice>> {
    let (old_text, old_regions, choices) = old;
    let (old_lines, new_lines) = (Lines::of(old_text), Lines::of(new.0));
    let mut rest: Vec<_> = old_regions
        .iter()
        .zip(choices)
        .map(|(region, choice)| (old_lines.text(&region.lines), *choice))
        .collect();
    new.1
        .iter()
        .map(|region| {
            let text = new_lines.text(&region.lines);
            let ix = rest.iter().position(|(old, _)| *old == text)?;
            // 同じ中身の競合が続いていても、順に対応させる。
            rest.drain(..=ix).next_back()?.1
        })
        .collect()
}

/// `path` のファイルの中身の指紋。なければ `None`。リンクなら、指す先の名前から作る。
fn file_fingerprint(path: &Path) -> io::Result<Option<u64>> {
    let mut hasher = DefaultHasher::new();
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if metadata.is_symlink() {
        fs::read_link(path)?.hash(&mut hasher);
    } else if metadata.is_file() {
        let mut file = fs::File::open(path)?;
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.write(&buffer[..read]);
        }
    }
    Ok(Some(hasher.finish()))
}

fn io_error(error: &io::Error) -> GitError {
    GitError::new(error.to_string())
}

impl Repository {
    /// `paths`（ファイルかディレクトリ）の中の、競合している版。
    fn unmerged_versions(&self, paths: &[String]) -> Result<Vec<Version>> {
        let mut args = vec!["--literal-pathspecs", "ls-files", "--unmerged", "-z", "--"];
        args.extend(paths.iter().map(String::as_str));
        Ok(parse_unmerged(&self.run(args)?))
    }

    fn marker_size(&self, path: &str) -> usize {
        self.run_allowing_failure(["check-attr", "-z", "conflict-marker-size", "--", path])
            .and_then(|output| output.split('\0').nth(2)?.parse().ok())
            .filter(|size| *size > 0)
            .unwrap_or(MARKER_SIZE)
    }

    /// 競合しているファイル `path` を読む。競合していなければ `None`。
    pub fn conflict(&self, path: &str) -> Result<Option<Conflict>> {
        let mut versions = self.unmerged_versions(&[path.to_owned()])?;
        versions.retain(|version| version.path == path);
        if versions.is_empty() {
            return Ok(None);
        }
        let side = |stage| versions.iter().find(|version| version.stage == stage);
        let sides = [side(2), side(3)];
        let exists = sides.map(|side| side.is_some());
        let conflict = |content| Ok(Some(Conflict { exists, content }));
        if versions.iter().any(|version| version.mode == "160000") {
            return conflict(Content::Submodule);
        }

        let full = self.workdir.join(path);
        let is_file = fs::symlink_metadata(&full).is_ok_and(|metadata| metadata.is_file());
        // 読む前に取る。読んだ後に変わっていれば、選ぶときに気づける。
        let fingerprint = file_fingerprint(&full).map_err(|error| io_error(&error))?;
        let on_disk = is_file
            .then(|| self.run_allowing_failure(["hash-object", "--path", path, "--", path]))
            .flatten();
        let is_side = |oid: &str| versions.iter().any(|version| version.oid == oid);
        let is_edited = match &on_disk {
            Some(oid) => !is_side(oid.trim()),
            None => fs::read_link(&full).is_ok_and(|target| {
                let mut command = git_command(&self.workdir);
                command.args(["hash-object", "--stdin"]);
                run_with_input(&mut command, &target.to_string_lossy())
                    .is_ok_and(|oid| !is_side(oid.trim()))
            }),
        };
        let whole = |reason| {
            conflict(Content::Whole {
                reason,
                fingerprint,
                is_edited,
            })
        };
        let [Some(ours), Some(theirs)] = sides else {
            return whole(WholeReason::Deleted);
        };
        if fingerprint.is_none() {
            return whole(WholeReason::Missing);
        }
        if !ours.is_regular() || !theirs.is_regular() || !is_file {
            return whole(WholeReason::Special);
        }
        let text = match document::load(&full) {
            Ok(text) => text,
            Err(LoadError::Binary | LoadError::NotUtf8) => return whole(WholeReason::Binary),
            Err(LoadError::TooLarge { .. }) => return whole(WholeReason::TooLarge),
            Err(LoadError::Io(error)) => return Err(io_error(&error)),
        };
        let regions = regions(&text, self.marker_size(path));
        // マージの設定（`-merge` など）によっては、印を付けずに自分の側を置く。
        if regions.as_ref().is_ok_and(Vec::is_empty)
            && on_disk.is_some_and(|oid| oid.trim() == ours.oid)
        {
            return whole(WholeReason::Unmarked);
        }
        conflict(Content::Text { text, regions })
    }

    /// `path` を、`side` の版で解決する手順を実行する。作業ツリーのファイルが `fingerprint` のときから
    /// 変わっていれば、触らない。
    pub(super) fn take_side(
        &self,
        path: &str,
        side: Side,
        fingerprint: Option<u64>,
        run: impl Fn(&[&str]) -> Result<String>,
    ) -> Result<String> {
        let versions = self.unmerged_versions(&[path.to_owned()])?;
        let current =
            file_fingerprint(&self.workdir.join(path)).map_err(|error| io_error(&error))?;
        if versions.is_empty() || current != fingerprint {
            return Err(GitError::new(changed_outside()));
        }
        let stage = match side {
            Side::Ours => 2,
            Side::Theirs => 3,
        };
        if versions.iter().any(|version| version.stage == stage) {
            run(&[
                "--literal-pathspecs",
                "checkout",
                "--quiet",
                side.option(),
                "--",
                path,
            ])?;
            run(&["--literal-pathspecs", "add", "--", path])
        } else {
            run(&["--literal-pathspecs", "rm", "--quiet", "--", path])
        }
    }

    /// `paths` の中の競合しているファイルに、印が残っていたら断る。
    pub(super) fn refuse_markers(&self, paths: &[String]) -> Result<()> {
        let versions = self.unmerged_versions(paths)?;
        let mut checked: Option<&str> = None;
        for version in &versions {
            // 同じファイルの版は続いて並ぶ。
            if checked.replace(&version.path) == Some(&version.path) {
                continue;
            }
            let path = &version.path;
            let full = self.workdir.join(path);
            if !fs::symlink_metadata(&full).is_ok_and(|metadata| metadata.is_file()) {
                continue;
            }
            let content = fs::read(&full).map_err(|error| io_error(&error))?;
            let content = String::from_utf8_lossy(&content);
            let size = self.marker_size(path);
            let marked = marker_lines(&content, size);
            if marked.is_empty() {
                continue;
            }
            // 印に似た行が、もともとどちらかの側の中身にあるなら、それは残っていてよい。
            let sides: Vec<String> = versions
                .iter()
                .filter(|of| of.path == *path && of.stage > 1 && of.is_regular())
                .filter_map(|of| self.run_allowing_failure(["cat-file", "blob", &of.oid]))
                .collect();
            let sides: Vec<_> = sides.iter().map(|text| marker_lines(text, size)).collect();
            let count = |lines: &[&str], line| lines.iter().filter(|of| **of == line).count();
            let is_left = marked.iter().any(|line| {
                let known = sides.iter().map(|lines| count(lines, *line)).max();
                count(&marked, *line) > known.unwrap_or(0)
            });
            if is_left {
                return Err(GitError::new(tr_format!(
                    "「{path}」に、競合の印（<<<<<<< など）が残っています。すべて解決してから、\
                     もう一度行ってください。",
                    "“{path}” still contains conflict markers (such as <<<<<<<). Resolve all of \
                     them and try again.",
                    "‘{path}’에 충돌 표시(<<<<<<< 등)가 남아 있습니다. 모두 해결한 뒤 다시 \
                     시도하세요."
                )));
            }
        }
        Ok(())
    }
}

/// 競合の始まり・終わり・分かれる前の印の行。`=======` は、見出しの下線にも使うので数えない。
fn marker_lines(text: &str, size: usize) -> Vec<&str> {
    text.lines()
        .filter(|line| {
            ['<', '|', '>']
                .into_iter()
                .any(|mark| is_marker(line, mark, size))
        })
        .collect()
}

/// 読んだ後にファイルが変わっていて、解決を書き込まなかった理由。
pub fn changed_outside() -> &'static str {
    tr!(
        "表示した後にファイルが変わったので、何も書き込まずに読み直しました。確かめてから、もう一度\
         行ってください。",
        "The file changed after it was shown, so nothing was written and it was read again. Check \
         it and try again.",
        "표시한 뒤에 파일이 변경되어 아무것도 쓰지 않고 다시 읽었습니다. 확인한 뒤 다시 시도하세요."
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{
        Choice, Content, Region, Side, Unclear, WholeReason, carry_choices, regions, relabel,
        resolve,
    };
    use crate::git::test_repo::{commit, git, init};
    use crate::git::{Operation, Repository};

    const TEXT: &str = "start\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> topic\nmiddle\n\
                        <<<<<<< HEAD\na\n||||||| base\nb\n=======\n>>>>>>> topic\nend";

    #[test]
    fn regions_are_split_into_their_sides() {
        let found = regions(TEXT, 7).unwrap();
        assert_eq!(
            found,
            [
                Region {
                    lines: 1..6,
                    ours: 2..3,
                    theirs: 4..5
                },
                Region {
                    lines: 7..13,
                    ours: 8..9,
                    theirs: 12..12
                },
            ]
        );
        assert_eq!(regions("title\n=======\n<<<<<<<< x\n", 7), Ok(vec![]));
    }

    #[test]
    fn broken_markers_are_not_guessed() {
        for text in [
            "<<<<<<< a\nx\n",
            "<<<<<<< a\n=======\nx\n",
            "<<<<<<< a\n>>>>>>> b\n",
            "<<<<<<< a\n<<<<<<< a\n=======\n>>>>>>> b\n",
            // 見出しの下線と、区切りを見分けられない。
            "<<<<<<< a\ntitle\n=======\n=======\n>>>>>>> b\n",
        ] {
            assert_eq!(regions(text, 7), Err(Unclear), "{text:?}");
        }
    }

    #[test]
    fn only_chosen_regions_are_replaced() {
        let found = regions(TEXT, 7).unwrap();
        assert_eq!(resolve(TEXT, &found, &[None, None]), TEXT);
        assert_eq!(
            resolve(TEXT, &found, &[Some(Choice::Both), Some(Choice::Theirs)]),
            "start\nours\ntheirs\nmiddle\nend"
        );
        let partly = resolve(TEXT, &found, &[Some(Choice::Ours), None]);
        assert!(partly.starts_with("start\nours\nmiddle\n<<<<<<< HEAD\na\n"));
        assert_eq!(regions(&partly, 7).unwrap().len(), 1);
    }

    #[test]
    fn crlf_and_a_missing_final_newline_are_kept() {
        let text = "a\r\n<<<<<<< x\r\no\r\n=======\r\nt\r\n>>>>>>> y";
        let found = regions(text, 7).unwrap();
        assert_eq!(resolve(text, &found, &[Some(Choice::Theirs)]), "a\r\nt\r\n");
        assert_eq!(
            relabel(text, &found, [Some("main"), None]),
            "a\r\n<<<<<<< main\r\no\r\n=======\r\nt\r\n>>>>>>> y"
        );
    }

    #[test]
    fn relabeling_normalizes_the_marker_size() {
        let text = "<<<<<<<<< x\no\n||||||||| z\nb\n=========\nt\n>>>>>>>>> y\n";
        let found = regions(text, 9).unwrap();
        assert_eq!(
            relabel(text, &found, [Some("main"), Some("topic")]),
            "<<<<<<< main\no\n|||||||\nb\n=======\nt\n>>>>>>> topic\n"
        );
    }

    #[test]
    fn choices_follow_unchanged_regions() {
        let old = regions(TEXT, 7).unwrap();
        let choices = [Some(Choice::Ours), Some(Choice::Theirs)];
        let edited = TEXT
            .replace("start\n", "start\nadded\n")
            .replace("ours", "o");
        let new = regions(&edited, 7).unwrap();
        assert_eq!(
            carry_choices((TEXT, &old, &choices), (&edited, &new)),
            [None, Some(Choice::Theirs)]
        );
    }

    /// `topic` をマージして競合したリポジトリ。`main` と `topic` は、それぞれの側で行う変更。
    fn merged(main: impl Fn(&Path), topic: impl Fn(&Path)) -> (tempfile::TempDir, Repository) {
        let dir = init();
        commit(dir.path(), "a.txt", "Base");
        let change = |f: &dyn Fn(&Path)| {
            f(dir.path());
            git(dir.path(), &["add", "-A"]);
            git(dir.path(), &["commit", "-q", "-m", "Change"]);
        };
        git(dir.path(), &["switch", "-q", "-c", "topic"]);
        change(&topic);
        git(dir.path(), &["switch", "-q", "main"]);
        change(&main);
        let repo = Repository::discover(dir.path()).unwrap();
        repo.run_operation(&Operation::Merge {
            rev: "topic".into(),
        })
        .unwrap_err();
        (dir, repo)
    }

    fn write(content: &'static [u8]) -> impl Fn(&Path) {
        move |dir| fs::write(dir.join("a.txt"), content).unwrap()
    }

    fn remove(dir: &Path) {
        fs::remove_file(dir.join("a.txt")).unwrap();
    }

    fn stage(repo: &Repository) -> crate::git::Result<String> {
        repo.run_operation(&Operation::Stage {
            paths: vec!["a.txt".into()],
        })
    }

    fn take(repo: &Repository, side: Side) -> crate::git::Result<String> {
        let conflict = repo.conflict("a.txt")?.expect("a conflict");
        let Content::Whole { fingerprint, .. } = conflict.content else {
            panic!("expected to choose a whole side: {conflict:?}");
        };
        repo.run_operation(&Operation::TakeSide {
            path: "a.txt".into(),
            side,
            fingerprint,
        })
    }

    #[test]
    fn a_file_with_markers_left_is_not_staged() {
        let (dir, repo) = merged(write(b"ours\n"), write(b"theirs\n"));
        let conflict = repo.conflict("a.txt").unwrap().unwrap();
        let Content::Text { regions, .. } = conflict.content else {
            panic!("expected text");
        };
        assert_eq!(regions.unwrap().len(), 1);

        stage(&repo).unwrap_err();
        // ディレクトリごとでも、止める。
        repo.run_operation(&Operation::Stage {
            paths: vec![".".into()],
        })
        .unwrap_err();
        assert!(repo.changes().unwrap().has_conflicts());

        write(b"resolved\n")(dir.path());
        stage(&repo).unwrap();
        assert!(!repo.changes().unwrap().has_conflicts());
        assert_eq!(repo.conflict("a.txt").unwrap(), None);
    }

    #[test]
    fn lines_like_markers_that_belong_to_the_content_do_not_block_staging() {
        let (dir, repo) = merged(
            write(b"ours\n>>>>>>> quoted\n"),
            write(b"theirs\n>>>>>>> quoted\n"),
        );
        write(b"resolved\n>>>>>>> quoted\n")(dir.path());
        stage(&repo).unwrap();
        assert!(!repo.changes().unwrap().has_conflicts());
    }

    #[test]
    fn a_file_deleted_on_one_side_takes_either_side() {
        for (side, expected) in [(Side::Ours, None), (Side::Theirs, Some("theirs\n"))] {
            let (dir, repo) = merged(remove, write(b"theirs\n"));
            let conflict = repo.conflict("a.txt").unwrap().unwrap();
            assert_eq!(conflict.exists, [false, true]);
            assert!(matches!(
                conflict.content,
                Content::Whole {
                    reason: WholeReason::Deleted,
                    is_edited: false,
                    ..
                }
            ));
            take(&repo, side).unwrap();
            let content = fs::read_to_string(dir.path().join("a.txt")).ok();
            assert_eq!(content.as_deref(), expected);
            assert!(!repo.changes().unwrap().has_conflicts());
        }
    }

    #[test]
    fn a_binary_file_takes_either_side() {
        for (side, expected) in [(Side::Ours, b"\0ours"), (Side::Theirs, b"\0thrs")] {
            let (dir, repo) = merged(write(b"\0ours"), write(b"\0thrs"));
            let conflict = repo.conflict("a.txt").unwrap().unwrap();
            assert!(matches!(
                conflict.content,
                Content::Whole {
                    reason: WholeReason::Binary,
                    is_edited: false,
                    ..
                }
            ));
            take(&repo, side).unwrap();
            assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), expected);
            assert!(!repo.changes().unwrap().has_conflicts());
        }
    }

    #[test]
    fn a_side_is_not_taken_over_a_file_that_changed_after_it_was_shown() {
        let (dir, repo) = merged(remove, write(b"theirs\n"));
        let Content::Whole { fingerprint, .. } = repo.conflict("a.txt").unwrap().unwrap().content
        else {
            panic!("expected to choose a whole side");
        };
        write(b"edited\n")(dir.path());
        repo.run_operation(&Operation::TakeSide {
            path: "a.txt".into(),
            side: Side::Ours,
            fingerprint,
        })
        .unwrap_err();
        assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), b"edited\n");
        assert!(matches!(
            repo.conflict("a.txt").unwrap().unwrap().content,
            Content::Whole {
                is_edited: true,
                ..
            }
        ));
    }

    #[test]
    fn a_file_merged_without_markers_takes_either_side() {
        let (dir, repo) = merged(write(b"ours\n"), write(b"theirs\n"));
        repo.run_operation(&Operation::Abort(crate::git::OngoingKind::Merge))
            .unwrap();
        fs::write(dir.path().join(".git/info/attributes"), "a.txt -merge\n").unwrap();
        repo.run_operation(&Operation::Merge {
            rev: "topic".into(),
        })
        .unwrap_err();
        assert!(matches!(
            repo.conflict("a.txt").unwrap().unwrap().content,
            Content::Whole {
                reason: WholeReason::Unmarked,
                ..
            }
        ));
        take(&repo, Side::Theirs).unwrap();
        assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), b"theirs\n");
    }

    #[test]
    fn a_submodule_is_told_apart() {
        let (dir, repo) = merged(write(b"ours\n"), write(b"theirs\n"));
        let head = git(dir.path(), &["rev-parse", "HEAD"]);
        let other = git(dir.path(), &["rev-parse", "HEAD~1"]);
        let (head, other) = (head.trim(), other.trim());
        repo.run_operation(&Operation::Abort(crate::git::OngoingKind::Merge))
            .unwrap();
        let info = format!("160000 {head} 2\tsub\n160000 {other} 3\tsub\n");
        super::run_with_input(
            super::git_command(dir.path()).args(["update-index", "--index-info"]),
            &info,
        )
        .unwrap();
        let conflict = repo.conflict("sub").unwrap().unwrap();
        assert_eq!(conflict.content, Content::Submodule);
    }
}
