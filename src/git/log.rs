//! コミットのログと、1 つのコミットの詳細。

use super::compose;
use crate::localization::{tr, tr_format};

/// `log -z` の書式。コミットを NUL で、項目を US（0x1f）で区切る。
pub(super) const FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%at%x1f%ad%x1f%s";

/// パスを絞った `log -z --name-status` の書式。コミットを RS（0x1e）で、項目を US で区切り、
/// 最後の US の後に、変わったファイルが続く。
pub(super) const HISTORY_FORMAT: &str = "--format=%x1e%H%x1f%P%x1f%an%x1f%at%x1f%ad%x1f%s%x1f";

/// 本文も含む `log -z` の書式。
pub(super) const MESSAGE_FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%at%x1f%ad%x1f%s%x1f%B";

/// `show -s -z` の書式。項目を NUL で区切り、最後に本文を置く。
pub(super) const DETAILS_FORMAT: &str =
    "--format=%H%x00%P%x00%an <%ae>%x00%ad%x00%cn <%ce>%x00%cd%x00%B";

/// ログの 1 行に出すコミット。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    oid: String,
    parents: Vec<String>,
    author: String,
    /// 作成日時の UNIX 時刻（秒）。
    timestamp: i64,
    /// 作成日時を利用者の地域の時刻で書いたもの。
    date: String,
    subject: String,
}

impl Commit {
    pub fn oid(&self) -> &str {
        &self.oid
    }

    pub fn parents(&self) -> &[String] {
        &self.parents
    }

    pub fn author(&self) -> &str {
        &self.author
    }

    pub fn timestamp(&self) -> i64 {
        self.timestamp
    }

    pub fn date(&self) -> &str {
        &self.date
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn is_merge(&self) -> bool {
        self.parents.len() > 1
    }
}

pub(super) fn parse_log(output: &str) -> Vec<Commit> {
    output
        .split('\0')
        .filter_map(|record| {
            // 2 件目からは、前のコミットとの間に改行が入る。
            parse_commit(&mut record.trim_start_matches('\n').split('\x1f'))
        })
        .collect()
}

/// [`MESSAGE_FORMAT`] の出力を、コミットとメッセージの組として読む。
pub(super) fn parse_messages(output: &str) -> Vec<(Commit, String)> {
    output
        .split('\0')
        .filter_map(|record| {
            let mut fields = record.trim_start_matches('\n').splitn(7, '\x1f');
            let commit = parse_commit(&mut fields)?;
            // 入力欄は改行を `\n` に揃えるので、開いただけで変えたことにならないよう、先に揃える。
            Some((commit, fields.next()?.replace("\r\n", "\n")))
        })
        .collect()
}

fn parse_commit<'a>(fields: &mut impl Iterator<Item = &'a str>) -> Option<Commit> {
    let oid = fields.next()?.to_owned();
    if oid.is_empty() {
        return None;
    }
    Some(Commit {
        oid,
        parents: fields
            .next()?
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
        author: fields.next()?.to_owned(),
        timestamp: fields.next()?.parse().ok()?,
        date: fields.next()?.to_owned(),
        subject: fields.next()?.to_owned(),
    })
}

/// 履歴を調べる、ファイルかディレクトリ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryTarget {
    /// リポジトリの最上位からのパス。
    path: String,
    is_dir: bool,
}

impl HistoryTarget {
    pub fn new(path: impl Into<String>, is_dir: bool) -> Self {
        Self {
            path: path.into(),
            is_dir,
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn is_dir(&self) -> bool {
        self.is_dir
    }
}

/// ファイルかディレクトリを変えたコミット。新しい順。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathHistory {
    commits: Vec<Commit>,
    /// `commits` のそれぞれで変わった、対象のファイル。
    files: Vec<Vec<ChangedFile>>,
    /// 読む上限に達して、まだ古いコミットがありうるか。
    truncated: bool,
}

impl PathHistory {
    pub(super) fn parse(output: &str, limit: usize) -> Self {
        let (mut commits, mut files): (Vec<_>, Vec<_>) = output
            .split('\x1e')
            .filter_map(|record| {
                let mut fields = record.splitn(7, '\x1f');
                let commit = parse_commit(&mut fields)?;
                // 書式と一覧の間には、NUL と改行が入る。
                let files = fields.next()?.trim_start_matches(['\0', '\n']);
                Some((commit, parse_name_status(files)))
            })
            .unzip();
        let truncated = commits.len() > limit;
        commits.truncate(limit);
        files.truncate(limit);
        Self {
            commits,
            files,
            truncated,
        }
    }

    pub fn commits(&self) -> &[Commit] {
        &self.commits
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// コミット `oid` で変わった、対象のファイル。名前を変える前のコミットなら、当時のパス。
    pub fn files(&self, oid: &str) -> &[ChangedFile] {
        self.commits
            .iter()
            .position(|commit| commit.oid == oid)
            .map_or(&[], |ix| &self.files[ix])
    }
}

/// コミットの詳細。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitDetails {
    oid: String,
    parents: Vec<String>,
    author: String,
    author_date: String,
    committer: String,
    commit_date: String,
    message: String,
    changes: Vec<ChangedFile>,
}

impl CommitDetails {
    pub fn oid(&self) -> &str {
        &self.oid
    }

    pub fn parents(&self) -> &[String] {
        &self.parents
    }

    pub fn author(&self) -> &str {
        &self.author
    }

    pub fn author_date(&self) -> &str {
        &self.author_date
    }

    pub fn committer(&self) -> &str {
        &self.committer
    }

    pub fn commit_date(&self) -> &str {
        &self.commit_date
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn changes(&self) -> &[ChangedFile] {
        &self.changes
    }

    pub(super) fn set_changes(&mut self, changes: Vec<ChangedFile>) {
        self.changes = changes;
    }
}

pub(super) fn parse_details(output: &str) -> Option<CommitDetails> {
    let mut fields = output.splitn(7, '\0');
    let oid = fields.next()?.trim().to_owned();
    let parents = fields
        .next()?
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let author = fields.next()?.to_owned();
    let author_date = fields.next()?.to_owned();
    let committer = fields.next()?.to_owned();
    let commit_date = fields.next()?.to_owned();
    let message = fields.next()?.trim_end_matches(['\0', '\n']).to_owned();
    Some(CommitDetails {
        oid,
        parents,
        author,
        author_date,
        committer,
        commit_date,
        message,
        changes: Vec::new(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    /// 追跡していない。
    Untracked,
    /// 競合している。
    Unmerged,
    /// ファイルの種類（通常のファイル・シンボリックリンクなど）が変わった、ほか。
    Other,
}

impl ChangeKind {
    /// `git` の出す 1 文字の状態から決める。
    pub(super) fn from_code(code: u8) -> Self {
        match code {
            b'A' => Self::Added,
            b'M' => Self::Modified,
            b'D' => Self::Deleted,
            b'R' => Self::Renamed,
            b'C' => Self::Copied,
            _ => Self::Other,
        }
    }

    /// 元のパスを持つ変更か。
    pub(super) fn has_old_path(self) -> bool {
        matches!(self, Self::Renamed | Self::Copied)
    }

    /// 一覧に添える 1 文字。
    pub fn letter(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Modified => "M",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Copied => "C",
            Self::Untracked => "?",
            Self::Unmerged => "U",
            Self::Other => "T",
        }
    }
}

/// 変わったファイル。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    kind: ChangeKind,
    /// リポジトリの最上位からのパス。
    path: String,
    /// 名前の変更・コピーの元のパス。
    old_path: Option<String>,
}

impl ChangedFile {
    pub(super) fn new(kind: ChangeKind, path: impl Into<String>, old_path: Option<String>) -> Self {
        Self {
            kind,
            path: path.into(),
            old_path,
        }
    }

    pub fn kind(&self) -> ChangeKind {
        self.kind
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn old_path(&self) -> Option<&str> {
        self.old_path.as_deref()
    }

    /// `targets`（リポジトリの最上位からの、ファイルかディレクトリのパス）のどれかか、その中にあるか。
    pub fn is_in(&self, targets: &[String]) -> bool {
        let path = compose(&self.path);
        targets.iter().any(|target| {
            path.strip_prefix(&*compose(target))
                .is_some_and(|rest| target.is_empty() || rest.is_empty() || rest.starts_with('/'))
        })
    }

    /// パスを、親のディレクトリと名前に分けたもの。入れ子のリポジトリは `/` で終わるパスで
    /// 出てくるので、その `/` は名前に含める。
    pub fn dir_and_name(&self) -> (&str, &str) {
        let end = self.path.trim_end_matches('/').len();
        self.path[..end]
            .rfind('/')
            .map_or(("", self.path.as_str()), |ix| {
                (&self.path[..ix], &self.path[ix + 1..])
            })
    }
}

/// `diff-tree -z --name-status` の出力を読む。
pub(super) fn parse_name_status(output: &str) -> Vec<ChangedFile> {
    let mut fields = output.split('\0').filter(|field| !field.is_empty());
    let mut changes = Vec::new();
    while let Some(status) = fields.next() {
        let kind = status
            .as_bytes()
            .first()
            .map_or(ChangeKind::Other, |code| ChangeKind::from_code(*code));
        let (old_path, path) = if kind.has_old_path() {
            let Some(old) = fields.next() else { break };
            let Some(new) = fields.next() else { break };
            (Some(old.to_owned()), new.to_owned())
        } else {
            let Some(path) = fields.next() else { break };
            (None, path.to_owned())
        };
        changes.push(ChangedFile::new(kind, path, old_path));
    }
    changes
}

/// コミットハッシュの先頭 8 文字。
pub fn short(oid: &str) -> &str {
    oid.get(..8).unwrap_or(oid)
}

/// 日時を「3 分前」のように今からの隔たりで書く。1 週間より前なら `date` の日付の部分を返す。
pub fn relative_time(now: i64, timestamp: i64, date: &str) -> String {
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    let elapsed = now - timestamp;
    if elapsed < MINUTE {
        // 時計のずれで未来の日時になっていても「たった今」とする。
        tr!("たった今", "Just now", "방금 전").to_owned()
    } else if elapsed < HOUR {
        // 列の幅が決まっているので、英語は短い単位で書く。
        let minutes = elapsed / MINUTE;
        tr_format!("{minutes} 分前", "{minutes} min ago", "{minutes}분 전")
    } else if elapsed < DAY {
        let hours = elapsed / HOUR;
        tr_format!("{hours} 時間前", "{hours} hr ago", "{hours}시간 전")
    } else if elapsed < 7 * DAY {
        let days = elapsed / DAY;
        let unit = if days == 1 { "day" } else { "days" };
        tr_format!("{days} 日前", "{days} {unit} ago", "{days}일 전")
    } else {
        date.split(' ').next().unwrap_or(date).to_owned()
    }
}

/// 幅の狭い一覧に出す、`timestamp` から今までの隔たり。
pub fn compact_age(now: i64, timestamp: i64) -> String {
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    let elapsed = now - timestamp;
    let days = elapsed / DAY;
    if elapsed < MINUTE {
        // 時計のずれで未来の日時になっていても「今」とする。
        tr!("今", "now", "지금").to_owned()
    } else if elapsed < HOUR {
        let minutes = elapsed / MINUTE;
        tr_format!("{minutes}分", "{minutes}m", "{minutes}분")
    } else if elapsed < DAY {
        let hours = elapsed / HOUR;
        tr_format!("{hours}時間", "{hours}h", "{hours}시간")
    } else if days < 30 {
        tr_format!("{days}日", "{days}d", "{days}일")
    } else if days < 365 {
        let months = days / 30;
        tr_format!("{months}か月", "{months}mo", "{months}개월")
    } else {
        let years = days / 365;
        tr_format!("{years}年", "{years}y", "{years}년")
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ChangeKind, ChangedFile, compact_age, parse_details, parse_log, parse_name_status,
        relative_time,
    };

    #[test]
    fn a_file_is_in_itself_and_its_directories_in_either_unicode_form() {
        let is_in = |path: &str, target: &str| {
            ChangedFile::new(ChangeKind::Modified, path, None).is_in(&[target.to_owned()])
        };
        assert!(is_in("src/a.txt", "src/a.txt"));
        assert!(is_in("src/a.txt", "src"));
        assert!(is_in("src/a.txt", ""));
        assert!(!is_in("src2/a.txt", "src"));
        assert!(is_in("\u{304c}/a.txt", "\u{304b}\u{3099}"));
        assert!(!ChangedFile::new(ChangeKind::Modified, "a.txt", None).is_in(&[]));
    }

    #[test]
    fn parses_log_records() {
        let output = "aaa\x1fbbb ccc\x1fAlice\x1f100\x1f2026/01/02 03:04\x1fMerge it\0\
                      \nbbb\x1f\x1fBob\x1f50\x1f2026/01/01 00:00\x1fFirst\0";
        let commits = parse_log(output);
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].parents(), ["bbb", "ccc"]);
        assert!(commits[0].is_merge());
        assert_eq!(commits[0].subject(), "Merge it");
        assert_eq!(commits[1].oid(), "bbb");
        assert_eq!(commits[1].parents(), [] as [String; 0]);
        assert_eq!(commits[1].author(), "Bob");
        assert_eq!(commits[1].timestamp(), 50);
    }

    #[test]
    fn parses_details_with_a_multiline_message() {
        let output = "aaa\0bbb\0A <a@x>\0d1\0C <c@x>\0d2\0Subject\n\nBody line\n\0";
        let details = parse_details(output).unwrap();
        assert_eq!(details.oid(), "aaa");
        assert_eq!(details.parents(), ["bbb"]);
        assert_eq!(details.author(), "A <a@x>");
        assert_eq!(details.committer(), "C <c@x>");
        assert_eq!(details.commit_date(), "d2");
        assert_eq!(details.message(), "Subject\n\nBody line");
    }

    #[test]
    fn parses_name_status_with_renames() {
        let output = "M\0src/a.rs\0R087\0old.rs\0new.rs\0A\0b c.txt\0D\0gone\0";
        let changes = parse_name_status(output);
        assert_eq!(changes.len(), 4);
        assert_eq!(changes[0].kind(), ChangeKind::Modified);
        assert_eq!(changes[1].kind(), ChangeKind::Renamed);
        assert_eq!(changes[1].old_path(), Some("old.rs"));
        assert_eq!(changes[1].path(), "new.rs");
        assert_eq!(changes[2].path(), "b c.txt");
        assert_eq!(changes[3].kind(), ChangeKind::Deleted);
    }

    #[test]
    fn relative_time_steps_up_by_unit() {
        let date = "2026/01/02 03:04";
        assert_eq!(relative_time(1_000, 1_000, date), "たった今");
        assert_eq!(relative_time(1_000, 2_000, date), "たった今");
        assert_eq!(relative_time(1_000 + 125, 1_000, date), "2 分前");
        assert_eq!(relative_time(1_000 + 3 * 3_600, 1_000, date), "3 時間前");
        assert_eq!(relative_time(1_000 + 2 * 86_400, 1_000, date), "2 日前");
        assert_eq!(relative_time(1_000 + 8 * 86_400, 1_000, date), "2026/01/02");
    }

    #[test]
    fn splits_a_path_into_its_directory_and_name() {
        for (path, expected) in [
            ("a.txt", ("", "a.txt")),
            ("src/a.txt", ("src", "a.txt")),
            // 入れ子のリポジトリは `/` で終わる。
            ("nested/", ("", "nested/")),
            ("a/nested/", ("a", "nested/")),
        ] {
            let file = ChangedFile::new(ChangeKind::Untracked, path, None);

            assert_eq!(file.dir_and_name(), expected, "{path}");
        }
    }

    #[test]
    fn compact_age_steps_up_at_each_boundary() {
        const MINUTE: i64 = 60;
        const HOUR: i64 = 60 * MINUTE;
        const DAY: i64 = 24 * HOUR;
        let then = 1_000_000;
        for (elapsed, expected) in [
            (0, "今"),
            (MINUTE - 1, "今"),
            (MINUTE, "1分"),
            (HOUR - 1, "59分"),
            (HOUR, "1時間"),
            (DAY - 1, "23時間"),
            (DAY, "1日"),
            (30 * DAY - 1, "29日"),
            (30 * DAY, "1か月"),
            (365 * DAY - 1, "12か月"),
            (365 * DAY, "1年"),
            (2 * 365 * DAY, "2年"),
        ] {
            assert_eq!(compact_age(then + elapsed, then), expected, "{elapsed}");
        }
    }

    #[test]
    fn compact_age_of_a_future_time_is_now() {
        assert_eq!(compact_age(1_000, 1_001), "今");
        assert_eq!(compact_age(1_000, 1_000_000_000), "今");
    }
}
