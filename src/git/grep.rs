//! ディレクトリの中のファイルの中身を、`git grep` で探す。
//!
//! 索引（`.git/index`）を使わない `--no-index` で、`.gitignore` も見ずに探すので、リポジトリでない
//! ディレクトリでも、無視しているファイル（`.env` など）でも見つかる。`.git` の中は `git` が除く。

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read as _};
use std::ops::Range;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{GitError, PathFilter, git_command};
use crate::child_process::ProcessGroup;
use crate::exclusions::ExcludedDirs;
use crate::localization::tr;

/// 除外するディレクトリを `git` の引数で渡す、合計の長さの上限（バイト）。OS の上限（macOS は環境変数
/// と合わせて 1 MB）より十分に小さくする。入らない分は、`git` には探させて、結果から除く。
const MAX_EXCLUDE_ARGS: usize = 256 * 1024;

/// 1 行のうち、覚えておく長さ（バイト）。
const MAX_LINE: usize = 500;

/// 行の先頭からこれより後ろで一致したら、途中から見せる（バイト）。
const FAR: usize = 120;

/// 途中から見せるときの、一致した所より前の長さ（バイト）。
const BEFORE: usize = 40;

/// 置き換えに使う元の行（[`GrepSource`]）を残す、見せる所より前の長さの上限（バイト）。
const MAX_BEFORE: usize = 4 * 1024;

/// 標準エラーのうち、覚えておく長さ。
const MAX_STDERR: u64 = 16 * 1024;

/// 一致した所の色。ファイルの中身にはまず出てこない組み合わせにして、出力から範囲を読み取る。
const MATCH_COLOR: &str = "magenta ul reverse";
const MATCH_START: &[u8] = b"\x1b[4;7;35m";
const MATCH_END: &[u8] = b"\x1b[m";

/// 一致した所のほかには色を付けさせない。
const PLAIN_COLORS: [&str; 7] = [
    "color.grep.filename=",
    "color.grep.lineNumber=",
    "color.grep.column=",
    "color.grep.separator=",
    "color.grep.selected=",
    "color.grep.context=",
    "color.grep.function=",
];

/// 日本語などを文字として扱わせる。Finder から起動したアプリには言語の設定がなく、そのままだと
/// `git` は文字をバイトの並びとして比べる。
const LOCALE: &str = if cfg!(target_os = "macos") {
    "en_US.UTF-8"
} else {
    "C.UTF-8"
};

/// 探すもの。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GrepQuery {
    pub text: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    /// `text` を正規表現（Perl と互換の方言）として読む。
    pub regex: bool,
    /// 対象にするファイル。
    pub paths: PathFilter,
}

/// 見つかった 1 行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrepLine {
    /// 0 から数えた行。
    pub line: u32,
    /// 最初に一致した所の、行の先頭からのバイト数。
    pub column: u32,
    /// 見せる文。字下げを除き、長い行は一致した所の近くだけにする。
    pub text: String,
    /// `text` の中の、一致した所。
    pub matches: Vec<Range<usize>>,
    /// 元の行。長すぎて切ったか、UTF-8 でなければ `None`。
    pub source: Option<GrepSource>,
}

/// ファイルにあるとおりの 1 行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrepSource {
    /// 改行（`\n`）を除いた行。改行が `\r\n` なら、`\r` を含む。
    pub text: String,
    /// `text` の中の、一致した所。`GrepLine::matches` と同じ順に並ぶ。
    pub matches: Vec<Range<usize>>,
}

/// 1 つのファイルで見つかった行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrepFile {
    pub path: PathBuf,
    pub lines: Vec<GrepLine>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GrepResult {
    pub files: Vec<GrepFile>,
    /// 上限に達して、途中でやめたか。
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GrepError {
    /// 正規表現が正しくない。理由は `git` の（正規表現のライブラリの）文。
    InvalidPattern(String),
    Cancelled,
    Failed(GitError),
}

impl From<io::Error> for GrepError {
    fn from(error: io::Error) -> Self {
        Self::Failed(super::cannot_run(&error))
    }
}

/// 検索を途中で止めるためのもの。複製は同じ検索を指す。
#[derive(Clone, Default)]
pub struct GrepCancel(Arc<Mutex<CancelState>>);

#[derive(Default)]
struct CancelState {
    cancelled: bool,
    running: Option<ProcessGroup>,
}

impl GrepCancel {
    /// `git` を止める。後始末は、出力を読んでいるスレッドが行う。まだ始めていなければ、始めさせない。
    pub fn cancel(&self) {
        let mut state = self.lock();
        state.cancelled = true;
        if let Some(running) = &state.running {
            running.kill();
        }
    }

    fn lock(&self) -> MutexGuard<'_, CancelState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `root` の中から `query` を探す。`excluded` の中には降りない。`limit` 行を超えたら途中で止める。
///
/// 終わるまで待つので、バックグラウンドで呼ぶ。`cancel` で途中で止められる。
pub fn grep(
    root: &Path,
    query: &GrepQuery,
    excluded: &ExcludedDirs,
    limit: usize,
    cancel: &GrepCancel,
) -> Result<GrepResult, GrepError> {
    let mut command = git_command(root);
    command
        .env("LC_ALL", LOCALE)
        .args(arguments(root, query, excluded));
    let result = run(command, root, excluded, limit, cancel);
    match result {
        Err(GrepError::Failed(error)) if query.regex => Err(pattern_error(&error, &query.text)
            .map_or(GrepError::Failed(error), GrepError::InvalidPattern)),
        result => result,
    }
}

/// `git` の引数。
fn arguments(root: &Path, query: &GrepQuery, excluded: &ExcludedDirs) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    let mut config = |setting: &str| args.extend(["-c".into(), setting.into()]);
    // パスをディスクにあるとおりに、`root` からの形で出させる。
    config("core.precomposeUnicode=false");
    config("grep.fullName=false");
    config(&format!("color.grep.match={MATCH_COLOR}"));
    PLAIN_COLORS.into_iter().for_each(config);
    args.extend(
        [
            "grep",
            "--no-index",
            "--no-exclude-standard",
            // バイナリは飛ばす。
            "-I",
            "-z",
            "--line-number",
            "--column",
            "--color=always",
            // `-E` の方言は OS によって違い、macOS では `\b` や `\d` を使えない。
            if query.regex {
                "--perl-regexp"
            } else {
                "--fixed-strings"
            },
        ]
        .map(OsString::from),
    );
    if !query.case_sensitive {
        args.push("--ignore-case".into());
    }
    if query.whole_word {
        args.push("--word-regexp".into());
    }
    args.extend(["-e".into(), query.text.as_str().into(), "--".into()]);
    args.extend(query.paths.pathspecs().into_iter().map(OsString::from));
    args.extend(exclude_pathspecs(root, excluded, MAX_EXCLUDE_ARGS));
    args
}

/// `excluded` に降りさせない引数。長さの合計が `budget` を超えたら、浅いもの（中が大きいことが
/// 多い）から入る分だけにする。
fn exclude_pathspecs(root: &Path, excluded: &ExcludedDirs, budget: usize) -> Vec<OsString> {
    let by_depth: BTreeSet<(usize, &Path)> = excluded
        .dirs()
        .filter_map(|dir| dir.strip_prefix(root).ok())
        .map(|dir| (dir.components().count(), dir))
        .collect();
    let mut used = 0;
    by_depth
        .into_iter()
        .map(|(_, dir)| {
            let mut pathspec = OsString::from(":(exclude,literal)");
            pathspec.push(dir);
            pathspec
        })
        .take_while(|pathspec| {
            // 引数 1 つごとに、終わりの印とポインタの分も要る。
            used += pathspec.len() + 1 + size_of::<usize>();
            used <= budget
        })
        .collect()
}

fn run(
    mut command: Command,
    root: &Path,
    excluded: &ExcludedDirs,
    limit: usize,
    cancel: &GrepCancel,
) -> Result<GrepResult, GrepError> {
    let failed = |error: anyhow::Error| GrepError::Failed(super::cannot_run(&error));
    let (stdout, stderr) = {
        // 起動している間に止められても、取りこぼさない。
        let mut state = cancel.lock();
        if state.cancelled {
            return Err(GrepError::Cancelled);
        }
        let mut group = ProcessGroup::new().map_err(failed)?;
        let child = group
            .spawn(command.stdout(Stdio::piped()).stderr(Stdio::piped()))
            .map_err(failed)?;
        let pipes = (child.stdout.take(), child.stderr.take());
        state.running = Some(group);
        pipes
    };
    let (found, error_text) = std::thread::scope(|scope| {
        // 読めないファイルが多いと標準エラーがいっぱいになるので、並べて読む。
        let errors = scope.spawn(move || {
            let mut text = Vec::new();
            if let Some(mut stderr) = stderr {
                stderr.by_ref().take(MAX_STDERR).read_to_end(&mut text).ok();
                io::copy(&mut stderr, &mut io::sink()).ok();
            }
            text
        });
        let found = stdout.map_or_else(
            || Ok(GrepResult::default()),
            |stdout| read_result(&mut BufReader::new(stdout), root, excluded, limit),
        );
        // 上限に達したか読めなければ、残りは要らない。
        if !matches!(&found, Ok(found) if !found.truncated)
            && let Some(running) = &cancel.lock().running
        {
            running.kill();
        }
        (found, errors.join().unwrap_or_default())
    });
    let (cancelled, group) = {
        let mut state = cancel.lock();
        (state.cancelled, state.running.take())
    };
    let status = group
        .map(|mut group| group.wait())
        .transpose()
        .map_err(failed)?;
    if cancelled {
        return Err(GrepError::Cancelled);
    }
    let found = found?;
    // 見つからなければ 1 で終わる。読めないファイルがあっても、ほかの結果は出す。
    match status.and_then(|status| status.code()) {
        Some(0 | 1) => Ok(found),
        _ if found.truncated => Ok(found),
        _ => {
            let text = String::from_utf8_lossy(&error_text);
            let text = text.trim();
            Err(GrepError::Failed(GitError::new(if text.is_empty() {
                tr!(
                    "git grep が失敗しました",
                    "git grep failed",
                    "git grep이 실패했습니다"
                )
            } else {
                text
            })))
        }
    }
}

/// `fatal: -e option, '正規表現': 理由` から、理由を取り出す。
fn pattern_error(error: &GitError, pattern: &str) -> Option<String> {
    let (_, reason) = error.0.split_once(&format!("'{pattern}': "))?;
    Some(reason.trim().to_owned())
}

/// `git` の出力（`パス\0行\0列\0文\n` の並び）を、`limit` 行まで読む。
fn read_result(
    output: &mut impl BufRead,
    root: &Path,
    excluded: &ExcludedDirs,
    limit: usize,
) -> io::Result<GrepResult> {
    let mut result = GrepResult::default();
    let mut count = 0;
    while let Some(path) = read_field(output)? {
        let (Some(line), Some(column)) = (read_number(output)?, read_number(output)?) else {
            break;
        };
        let line = read_line(output, line, column)?;
        let path = root.join(OsString::from_vec(path));
        let same_file = result.files.last().is_some_and(|file| file.path == path);
        // 引数に入りきらなかったものを除く。
        if !same_file && excluded.contains(&path) {
            continue;
        }
        if count == limit {
            result.truncated = true;
            break;
        }
        count += 1;
        match result.files.last_mut().filter(|_| same_file) {
            Some(file) => file.lines.push(line),
            None => result.files.push(GrepFile {
                path,
                lines: vec![line],
            }),
        }
    }
    Ok(result)
}

/// `\0` までの欄。終わりまで読んでいたら `None`。
fn read_field(output: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut field = Vec::new();
    output.read_until(0, &mut field)?;
    Ok((field.pop() == Some(0)).then_some(field))
}

/// 1 から数えた番号の欄を、0 から数えたものにする。
fn read_number(output: &mut impl BufRead) -> io::Result<Option<u32>> {
    let field = read_field(output)?;
    Ok(field
        .and_then(|field| str::from_utf8(&field).ok()?.parse::<u32>().ok())
        .map(|number| number.saturating_sub(1)))
}

/// 改行までを読み、見せる分だけを取り出す。
fn read_line(output: &mut impl BufRead, line: u32, column: u32) -> io::Result<GrepLine> {
    let start = match column as usize {
        near if near <= FAR => 0,
        far => far - BEFORE,
    };
    let Window {
        before,
        kept: bytes,
        cut,
    } = read_window(output, start, MAX_LINE)?;
    let source = before.filter(|_| !cut).and_then(|mut whole| {
        whole.extend_from_slice(&bytes);
        source(&whole)
    });
    let mut shown: &[u8] = if start == 0 {
        let indent = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        indent.trim_ascii_start()
    } else {
        // 文字の途中から始めない。
        let skipped = bytes
            .iter()
            .take_while(|byte| is_continuation(**byte))
            .count();
        &bytes[skipped.min(3)..]
    };
    if cut {
        shown = without_partial_end(shown);
    }
    let mut text = String::new();
    if start > 0 {
        text.push('…');
    }
    let matches = push_marked(&mut text, shown);
    if cut {
        text.push('…');
    } else {
        // 改行が `\r\n` のファイルの `\r`（空白にしてある）と、行末の空白。
        let end = matches.last().map_or(0, |last| last.end);
        text.truncate(text.trim_end().len().max(end));
    }
    Ok(GrepLine {
        line,
        column,
        text,
        matches,
        source,
    })
}

/// 1 行のうち、読んで残した部分。
struct Window {
    /// 飛ばした先頭。`MAX_BEFORE` を超えたら `None`。
    before: Option<Vec<u8>>,
    kept: Vec<u8>,
    /// `kept` の後に続きがあったか。
    cut: bool,
}

/// 改行までを読み、`skip` バイト目から `max` バイトまでを残す。
/// 巨大な 1 行も、丸ごとはメモリに載せない。
fn read_window(output: &mut impl BufRead, mut skip: usize, max: usize) -> io::Result<Window> {
    let mut before = (skip <= MAX_BEFORE).then(Vec::new);
    let mut kept = Vec::new();
    let mut cut = false;
    loop {
        let buffer = output.fill_buf()?;
        if buffer.is_empty() {
            break;
        }
        let end = buffer.iter().position(|byte| *byte == b'\n');
        let chunk = &buffer[..end.unwrap_or(buffer.len())];
        let (skipped, rest) = chunk.split_at(skip.min(chunk.len()));
        if let Some(before) = &mut before {
            before.extend_from_slice(skipped);
        }
        skip -= chunk.len() - rest.len();
        let taken = rest.len().min(max - kept.len());
        kept.extend_from_slice(&rest[..taken]);
        cut |= taken < rest.len();
        let consumed = chunk.len() + usize::from(end.is_some());
        output.consume(consumed);
        if end.is_some() {
            break;
        }
    }
    Ok(Window { before, kept, cut })
}

/// 印の付いた 1 行を、元の行と一致した所に戻す。
fn source(mut marked: &[u8]) -> Option<GrepSource> {
    let mut text = Vec::with_capacity(marked.len());
    let mut matches = Vec::new();
    while let Some(start) = find(marked, MATCH_START) {
        text.extend_from_slice(&marked[..start]);
        marked = &marked[start + MATCH_START.len()..];
        let end = find(marked, MATCH_END)?;
        let from = text.len();
        text.extend_from_slice(&marked[..end]);
        if text.len() > from {
            matches.push(from..text.len());
        }
        marked = &marked[end + MATCH_END.len()..];
    }
    text.extend_from_slice(marked);
    let text = String::from_utf8(text).ok()?;
    matches
        .iter()
        .all(|range| text.get(range.clone()).is_some())
        .then_some(GrepSource { text, matches })
}

fn is_continuation(byte: u8) -> bool {
    byte & 0b1100_0000 == 0b1000_0000
}

/// 途中で切った `bytes` の末尾から、切れた色の印と文字を除く。
fn without_partial_end(bytes: &[u8]) -> &[u8] {
    let near_end = bytes.len().saturating_sub(MATCH_START.len() - 1);
    let bytes = match bytes[near_end..].iter().rposition(|byte| *byte == 0x1b) {
        Some(escape) => {
            let tail = &bytes[near_end + escape..];
            let partial = |mark: &[u8]| tail.len() < mark.len() && mark.starts_with(tail);
            if partial(MATCH_START) || partial(MATCH_END) {
                &bytes[..near_end + escape]
            } else {
                bytes
            }
        }
        None => bytes,
    };
    match str::from_utf8(bytes) {
        // 長さが足りないだけのもの。
        Err(error) if error.error_len().is_none() => &bytes[..error.valid_up_to()],
        _ => bytes,
    }
}

/// `bytes` を、一致した所の印を除いて `text` に足し、一致した所の範囲を返す。
fn push_marked(text: &mut String, mut bytes: &[u8]) -> Vec<Range<usize>> {
    let mut matches = Vec::new();
    while let Some(start) = find(bytes, MATCH_START) {
        push_text(text, &bytes[..start]);
        bytes = &bytes[start + MATCH_START.len()..];
        let end = find(bytes, MATCH_END);
        let from = text.len();
        push_text(text, &bytes[..end.unwrap_or(bytes.len())]);
        if text.len() > from {
            matches.push(from..text.len());
        }
        bytes = end.map_or(&[], |end| &bytes[end + MATCH_END.len()..]);
    }
    push_text(text, bytes);
    matches
}

/// UTF-8 でないところは置き換え、タブなどは空白にして足す。
fn push_text(text: &mut String, bytes: &[u8]) {
    text.extend(
        String::from_utf8_lossy(bytes)
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch }),
    );
}

fn find(bytes: &[u8], mark: &[u8]) -> Option<usize> {
    bytes.windows(mark.len()).position(|window| window == mark)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use super::{
        BEFORE, ExcludedDirs, GrepCancel, GrepError, GrepLine, GrepQuery, GrepResult, MAX_BEFORE,
        MAX_LINE, PathFilter, exclude_pathspecs, grep, read_result, run,
    };
    use crate::child_process::tests::{wait_for_pids, wait_until_gone};
    use crate::git::test_repo::git;

    fn project(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, contents) in files {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        dir
    }

    fn query(text: &str) -> GrepQuery {
        GrepQuery {
            text: text.to_owned(),
            ..GrepQuery::default()
        }
    }

    fn regex(text: &str) -> GrepQuery {
        GrepQuery {
            regex: true,
            ..query(text)
        }
    }

    fn search(root: &Path, query: &GrepQuery) -> Result<GrepResult, GrepError> {
        grep(
            root,
            query,
            &ExcludedDirs::default(),
            1000,
            &GrepCancel::default(),
        )
    }

    /// 見つかったファイルの、`root` からのパス。
    fn files(root: &Path, result: &GrepResult) -> Vec<String> {
        result
            .files
            .iter()
            .map(|file| file.path.strip_prefix(root).unwrap().display().to_string())
            .collect()
    }

    /// 1 つだけ見つかった行。
    fn only(result: &GrepResult) -> &GrepLine {
        assert_eq!(result.files.len(), 1, "{result:?}");
        assert_eq!(result.files[0].lines.len(), 1, "{result:?}");
        &result.files[0].lines[0]
    }

    /// 一致した所の文字列。
    fn marked(line: &GrepLine) -> Vec<&str> {
        line.matches
            .iter()
            .map(|range| &line.text[range.clone()])
            .collect()
    }

    #[test]
    fn ignored_files_are_searched_but_git_and_binary_files_are_not() {
        let dir = project(&[
            (".gitignore", b".env\n"),
            (".env", b"KEY=needle\n"),
            ("src/a.rs", b"one\n\tlet needle = needle;\nneedle"),
            ("we:ird (x)*[1]/line\nbreak.txt", b"needle\n"),
            ("binary", b"\0needle"),
        ]);
        git(dir.path(), &["init", "-q"]);
        fs::write(dir.path().join(".git/note"), "needle").unwrap();

        let result = search(dir.path(), &query("needle")).unwrap();

        assert_eq!(
            files(dir.path(), &result),
            [".env", "src/a.rs", "we:ird (x)*[1]/line\nbreak.txt"]
        );
        let lines = &result.files[1].lines;
        assert_eq!((lines[0].line, lines[0].column), (1, 5));
        assert_eq!(lines[0].text, "let needle = needle;");
        assert_eq!(lines[0].matches, [4..10, 13..19]);
        assert_eq!((lines[1].line, lines[1].column), (2, 0));
        assert!(!result.truncated);
    }

    #[test]
    fn git_does_not_go_into_excluded_directories() {
        let dir = project(&[
            ("a.txt", b"needle"),
            ("we:ird (x)*[1]/a.txt", b"needle"),
            ("deep/target/a.txt", b"needle"),
            ("target.txt", b"needle"),
        ]);
        let root = dir.path();
        let excluded = ExcludedDirs::of([root.join("we:ird (x)*[1]"), root.join("deep/target")]);
        let result = grep(
            root,
            &query("needle"),
            &excluded,
            10,
            &GrepCancel::default(),
        )
        .unwrap();
        assert_eq!(files(root, &result), ["a.txt", "target.txt"]);

        // 降りていれば、開けないディレクトリを標準エラーで知らせてくる。
        let warnings = |excluded: &ExcludedDirs| {
            use std::os::unix::fs::PermissionsExt as _;
            let target = root.join("deep/target");
            fs::set_permissions(&target, fs::Permissions::from_mode(0o000)).unwrap();
            let output = super::git_command(root)
                .args(super::arguments(root, &query("none"), excluded))
                .output()
                .unwrap();
            fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
            String::from_utf8_lossy(&output.stderr).into_owned()
        };
        assert_eq!(warnings(&excluded), "");
        // root で動かすと何でも開けるので、そのときは確かめられない。
        if !rustix::process::geteuid().is_root() {
            assert!(warnings(&ExcludedDirs::default()).contains("deep/target"));
        }
    }

    /// `needle` を、`filter` に合うファイルから探す。
    fn filtered(filter: &str) -> GrepQuery {
        GrepQuery {
            paths: PathFilter::parse(filter).unwrap(),
            ..query("needle")
        }
    }

    #[test]
    fn only_files_that_match_the_filter_are_searched() {
        let odd = " a*b, !c?{d [x]";
        let odd_file = format!("{odd}/a.rs");
        let names = [
            "a.rs",
            "a.test.ts",
            "other/src/b.ts",
            "src/B.RS",
            "src/deep/c.ts",
            "src/deep/c.test.ts",
            "src2/a.txt",
            "target/a.rs",
            " aXb, !c?{d [x]/a.rs",
            // 分けた形の「ガ」。
            "\u{30ab}\u{3099}/a.txt",
            &odd_file,
        ];
        let dir = project(&names.map(|name| (name, &b"needle"[..])));
        let root = dir.path();
        let excluded = ExcludedDirs::of([root.join("target")]);
        let found = |filter: &str| {
            let query = filtered(filter);
            let cancel = GrepCancel::default();
            files(root, &grep(root, &query, &excluded, 100, &cancel).unwrap())
        };
        assert_eq!(found("").len(), names.len() - 1);
        assert_eq!(found("b.*"), ["other/src/b.ts", "src/B.RS"]);
        assert_eq!(
            found("*.ts, !*.test.ts"),
            ["other/src/b.ts", "src/deep/c.ts"]
        );
        assert_eq!(
            found("SRC/"),
            ["src/B.RS", "src/deep/c.test.ts", "src/deep/c.ts"]
        );
        assert_eq!(found("src/deep"), ["src/deep/c.test.ts", "src/deep/c.ts"]);
        assert_eq!(found("src/*"), ["src/B.RS"]);
        assert_eq!(found("src/**/*.ts, !src/**/*.test.ts"), ["src/deep/c.ts"]);
        assert_eq!(found("\u{30ac}/"), ["\u{30ab}\u{3099}/a.txt"]);
        // 除外したディレクトリは、名指ししても探さない。
        assert_eq!(found("target/, src2/"), ["src2/a.txt"]);
        assert_eq!(found("target/**/*.rs"), [""; 0]);
        // 特別な記法は効かない。
        assert_eq!(found(":(top)a.rs, :!src/, :/"), [""; 0]);
        // ツリーで選んだディレクトリは、名前に記号があってもそこだけを探す。
        assert_eq!(found(&PathFilter::text_for_dir(Path::new(odd))), [odd_file]);
    }

    #[test]
    fn git_does_not_go_into_directories_outside_the_filter() {
        use std::os::unix::fs::PermissionsExt as _;
        // root で動かすと何でも開けるので、確かめられない。
        if rustix::process::geteuid().is_root() {
            return;
        }
        let dir = project(&[
            ("src/a.rs", b"needle"),
            ("*[x]/a.rs", b"needle"),
            ("closed/a.rs", b"needle"),
        ]);
        let closed = dir.path().join("closed");
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
        // 降りていれば、開けないディレクトリを標準エラーで知らせてくる。
        let warned = ["*.rs", "src/", "SRC/**/*.rs", r"\*[x]/", "!closed/"].map(|filter| {
            let output = super::git_command(dir.path())
                .args(super::arguments(
                    dir.path(),
                    &filtered(filter),
                    &ExcludedDirs::default(),
                ))
                .output()
                .unwrap();
            String::from_utf8_lossy(&output.stderr).contains("closed")
        });
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(warned, [true, false, false, false, false]);
    }

    #[test]
    fn exclusions_that_do_not_fit_in_the_arguments_are_dropped_from_the_result() {
        let root = Path::new("/project");
        let dirs = ["a/b/long", "z", "a/c"].map(|dir| root.join(dir));
        let excluded = ExcludedDirs::of(dirs);
        let all = exclude_pathspecs(root, &excluded, usize::MAX);
        assert_eq!(
            all,
            [
                ":(exclude,literal)z",
                ":(exclude,literal)a/c",
                ":(exclude,literal)a/b/long"
            ]
        );
        assert_eq!(exclude_pathspecs(root, &excluded, 60), all[..2]);

        let output = b"a/b/long/x\x001\x001\x00n\nkept\x001\x001\x00n\n";
        let result = read_result(&mut &output[..], root, &excluded, 1).unwrap();
        assert_eq!(files(root, &result), ["kept"]);
        assert!(!result.truncated);
    }

    #[test]
    fn case_words_and_leading_hyphens() {
        let dir = project(&[("a.txt", "Needle\nneedles\n--flag\nÉcole\n".as_bytes())]);
        let lines = |query: &GrepQuery| -> Vec<u32> {
            let result = search(dir.path(), query).unwrap();
            let lines = result.files.iter().flat_map(|file| &file.lines);
            lines.map(|line| line.line).collect()
        };
        assert_eq!(lines(&query("needle")), [0, 1]);
        assert_eq!(lines(&query("éCOLE")), [3]);
        let mut sensitive = query("needle");
        sensitive.case_sensitive = true;
        assert_eq!(lines(&sensitive), [1]);
        let mut word = query("needle");
        word.whole_word = true;
        assert_eq!(lines(&word), [0]);
        assert_eq!(lines(&query("--flag")), [2]);
        // 正規表現でなければ、記号はそのまま探す。
        assert_eq!(lines(&query("n.*")), [] as [u32; 0]);
    }

    #[test]
    fn regular_expressions_match_characters_and_explain_mistakes() {
        let dir = project(&[("a.txt", "id 42 日本語\n".as_bytes())]);
        let result = search(dir.path(), &regex(r"\b\d+\b|本.")).unwrap();
        assert_eq!(marked(only(&result)), ["42", "本語"]);

        assert_eq!(
            search(dir.path(), &regex("a(")),
            Err(GrepError::InvalidPattern(
                "missing closing parenthesis".to_owned()
            ))
        );
        assert_eq!(search(dir.path(), &query("a(")), Ok(GrepResult::default()));
    }

    #[test]
    fn lines_that_are_long_or_not_utf8_are_still_shown() {
        let mut long = "あ".repeat(100_000).into_bytes();
        long.extend_from_slice(b"needle");
        long.extend_from_slice("い".repeat(100_000).as_bytes());
        let dir = project(&[
            ("latin.txt", b"caf\xe9 needle\r\n"),
            ("long.txt", &long),
            ("many.txt", "needle ".repeat(1000).as_bytes()),
        ]);
        let result = search(dir.path(), &query("needle")).unwrap();

        let latin = &result.files[0].lines[0];
        assert_eq!(latin.text, "caf\u{fffd} needle");
        assert_eq!(marked(latin), ["needle"]);
        let long = &result.files[1].lines[0];
        assert_eq!(long.column, 300_000);
        assert!(long.text.len() < MAX_LINE + 10, "{}", long.text.len());
        assert!(
            long.text.starts_with("…あ") && long.text.ends_with("い…"),
            "{}",
            long.text
        );
        assert!(!long.text.contains('\u{fffd}'), "{}", long.text);
        assert_eq!(marked(long), ["needle"]);
        // どこで切れても、色の印が文に残らない。
        let many = &result.files[2].lines[0];
        assert!(!many.text.contains('['), "{}", many.text);
        assert!(marked(many).iter().all(|text| "needle".starts_with(text)));
    }

    #[test]
    fn the_line_is_kept_as_it_is_in_the_file_unless_it_is_cut() {
        let far = format!("\t{}needle\tあ needle", "x".repeat(200));
        let too_far = format!("{}needle", "x".repeat(MAX_BEFORE + BEFORE + 1));
        let dir = project(&[
            ("a.txt", "\u{feff}\tneedle  \r\n".as_bytes()),
            ("b.txt", far.as_bytes()),
            ("c.txt", too_far.as_bytes()),
            (
                "d.txt",
                format!("needle{}", "x".repeat(MAX_LINE)).as_bytes(),
            ),
            ("e.txt", b"caf\xe9 needle"),
        ]);
        let result = search(dir.path(), &query("needle")).unwrap();
        let sources: Vec<_> = result
            .files
            .iter()
            .map(|file| file.lines[0].source.as_ref())
            .collect();

        let first = sources[0].unwrap();
        assert_eq!(first.text, "\u{feff}\tneedle  \r");
        assert_eq!(first.matches, vec![4..10; 1]);
        let second = sources[1].unwrap();
        assert_eq!(second.text, far);
        assert_eq!(second.matches, [201..207, 212..218]);
        assert_eq!(sources[2..], [None, None, None]);
    }

    #[test]
    fn the_search_stops_at_the_limit() {
        let dir = project(&[("a.txt", b"n\nn\nn\n"), ("b.txt", b"n\n")]);
        let search = |limit| {
            let excluded = ExcludedDirs::default();
            grep(
                dir.path(),
                &query("n"),
                &excluded,
                limit,
                &GrepCancel::default(),
            )
            .unwrap()
        };
        let cut = search(2);
        assert!(cut.truncated);
        assert_eq!(cut.files[0].lines.len(), 2);
        // ちょうど上限なら、続きはない。
        assert!(!search(4).truncated);
    }

    #[test]
    fn cancelling_stops_the_process() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = GrepCancel::default();
        let worker = std::thread::spawn({
            let (cancel, root) = (cancel.clone(), dir.path().to_path_buf());
            move || {
                let mut command = Command::new("/bin/sh");
                command
                    .args(["-c", "sleep 60 & echo $$ $! > tmp; mv tmp pids; wait"])
                    .current_dir(&root);
                run(command, &root, &ExcludedDirs::default(), 10, &cancel)
            }
        });
        let pids = wait_for_pids(&dir.path().join("pids"));

        cancel.cancel();

        assert_eq!(worker.join().unwrap(), Err(GrepError::Cancelled));
        wait_until_gone(&pids);
        // 止めた後には始めない。
        assert_eq!(
            grep(
                dir.path(),
                &query("a"),
                &ExcludedDirs::default(),
                10,
                &cancel
            ),
            Err(GrepError::Cancelled)
        );
    }
}
