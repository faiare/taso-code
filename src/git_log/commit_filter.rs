//! 読み込んだコミットを、語・作者・期間で絞り込む条件。

use std::cmp::Reverse;
use std::collections::HashMap;

use crate::git::Commit;
use crate::localization::tr;

const DAY: i64 = 24 * 60 * 60;

/// 今からさかのぼる期間。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    Day,
    Week,
    Month,
    Year,
}

impl Period {
    pub const ALL: [Self; 4] = [Self::Day, Self::Week, Self::Month, Self::Year];

    pub fn label(self) -> &'static str {
        match self {
            Self::Day => tr!("過去 24 時間", "Past 24 hours", "지난 24시간"),
            Self::Week => tr!("過去 7 日", "Past 7 days", "지난 7일"),
            Self::Month => tr!("過去 30 日", "Past 30 days", "지난 30일"),
            Self::Year => tr!("過去 1 年", "Past year", "지난 1년"),
        }
    }

    fn seconds(self) -> i64 {
        match self {
            Self::Day => DAY,
            Self::Week => 7 * DAY,
            Self::Month => 30 * DAY,
            Self::Year => 365 * DAY,
        }
    }
}

/// すべての条件に合うコミットだけを残す。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitFilter {
    /// 小文字にした語。
    terms: Vec<String>,
    author: Option<String>,
    period: Option<Period>,
}

impl CommitFilter {
    /// `text` を空白で区切った語のすべてを、件名・作者・ハッシュの先頭のどれかに含むものに絞る。
    pub fn set_text(&mut self, text: &str) {
        self.terms = text.split_whitespace().map(str::to_lowercase).collect();
    }

    pub fn author(&self) -> Option<&str> {
        self.author.as_deref()
    }

    pub fn set_author(&mut self, author: Option<String>) {
        self.author = author;
    }

    pub fn period(&self) -> Option<Period> {
        self.period
    }

    pub fn set_period(&mut self, period: Option<Period>) {
        self.period = period;
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty() && self.author.is_none() && self.period.is_none()
    }

    /// `now` は今の UNIX 時刻（秒）。
    pub fn matches(&self, commit: &Commit, now: i64) -> bool {
        if self
            .author
            .as_ref()
            .is_some_and(|author| author != commit.author())
        {
            return false;
        }
        if self
            .period
            .is_some_and(|period| commit.timestamp() < now - period.seconds())
        {
            return false;
        }
        if self.terms.is_empty() {
            return true;
        }
        let subject = commit.subject().to_lowercase();
        let author = commit.author().to_lowercase();
        self.terms.iter().all(|term| {
            subject.contains(term) || author.contains(term) || commit.oid().starts_with(term)
        })
    }
}

/// `commits` の作者を、コミットの多い順に `limit` 人まで。
pub fn top_authors(commits: &[Commit], limit: usize) -> Vec<String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for commit in commits {
        *counts.entry(commit.author()).or_default() += 1;
    }
    let mut authors: Vec<(&str, usize)> = counts.into_iter().collect();
    authors.sort_by_key(|(author, count)| (Reverse(*count), *author));
    authors
        .into_iter()
        .take(limit)
        .map(|(author, _)| author.to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use super::{CommitFilter, DAY, Period, top_authors};
    use crate::git::test_repo::git;
    use crate::git::{Commit, Repository};

    /// 作者と日時を指定して、空のコミットを作る。
    fn commit_at(dir: &Path, author: &str, timestamp: i64, message: &str) {
        let date = format!("{timestamp} +0000");
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["commit", "-q", "--allow-empty", "-m", message])
            .env("GIT_AUTHOR_NAME", author)
            .env("GIT_AUTHOR_EMAIL", "tester@example.com")
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.com")
            .env("GIT_COMMITTER_DATE", &date)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .expect("run git");
        assert!(status.success());
    }

    const THEN: i64 = 1_700_000_000;

    /// `(作者, 件名)` を順にコミットした、新しい順のコミット。
    fn commits(entries: &[(&str, &str)]) -> Vec<Commit> {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(dir.path(), &["config", "commit.gpgsign", "false"]);
        for (author, subject) in entries {
            commit_at(dir.path(), author, THEN, subject);
        }
        let repository = Repository::discover(dir.path()).unwrap();
        repository.snapshot(100).unwrap().commits().to_vec()
    }

    fn one() -> Commit {
        commits(&[("Alice Smith", "Fix the Login page")]).remove(0)
    }

    fn text(text: &str) -> CommitFilter {
        let mut filter = CommitFilter::default();
        filter.set_text(text);
        filter
    }

    #[test]
    fn every_word_must_be_in_the_subject_the_author_or_the_start_of_the_hash() {
        let commit = one();
        let prefix = commit.oid()[..8].to_uppercase();

        for words in [
            "login",
            "FIX page",
            "alice",
            "smith login",
            prefix.as_str(),
            &format!("{prefix} alice fix"),
        ] {
            assert!(text(words).matches(&commit, THEN), "{words}");
        }
        for words in ["logout", "login bob", &commit.oid()[8..24]] {
            assert!(!text(words).matches(&commit, THEN), "{words}");
        }
    }

    #[test]
    fn the_author_must_match_exactly() {
        let commit = one();
        let by = |author: &str| {
            let mut filter = CommitFilter::default();
            filter.set_author(Some(author.to_owned()));
            filter
        };

        assert!(by("Alice Smith").matches(&commit, THEN));
        for author in ["Alice", "alice smith", "Bob"] {
            assert!(!by(author).matches(&commit, THEN), "{author}");
        }
    }

    #[test]
    fn a_period_reaches_back_from_now_including_its_edge() {
        let commit = one();

        for (period, days) in [
            (Period::Day, 1),
            (Period::Week, 7),
            (Period::Month, 30),
            (Period::Year, 365),
        ] {
            let mut filter = CommitFilter::default();
            filter.set_period(Some(period));

            assert!(filter.matches(&commit, THEN + days * DAY), "{period:?}");
            assert!(
                !filter.matches(&commit, THEN + days * DAY + 1),
                "{period:?}"
            );
        }
    }

    #[test]
    fn combined_conditions_must_all_hold() {
        let commit = one();
        let mut filter = text("login");
        filter.set_author(Some("Alice Smith".into()));
        filter.set_period(Some(Period::Day));
        assert!(filter.matches(&commit, THEN));
        assert!(!filter.matches(&commit, THEN + 2 * DAY));

        filter.set_author(Some("Bob".into()));
        assert!(!filter.matches(&commit, THEN));

        filter.set_author(Some("Alice Smith".into()));
        filter.set_text("logout");
        assert!(!filter.matches(&commit, THEN));
    }

    #[test]
    fn is_empty_only_without_any_condition() {
        let mut filter = CommitFilter::default();
        assert!(filter.is_empty());
        filter.set_text("  ");
        assert!(filter.is_empty());

        filter.set_text("a");
        assert!(!filter.is_empty());
        filter.set_text("");

        filter.set_author(Some("Alice".into()));
        assert!(!filter.is_empty());
        assert_eq!(filter.author(), Some("Alice"));
        filter.set_author(None);

        filter.set_period(Some(Period::Week));
        assert!(!filter.is_empty());
        assert_eq!(filter.period(), Some(Period::Week));
        filter.set_period(None);
        assert!(filter.is_empty());
    }

    #[test]
    fn top_authors_are_ordered_by_commit_count_then_name_up_to_the_limit() {
        let commits = commits(&[
            ("Carol", "1"),
            ("Bob", "2"),
            ("Dave", "3"),
            ("Alice", "4"),
            ("Dave", "5"),
        ]);

        assert_eq!(top_authors(&commits, 10), ["Dave", "Alice", "Bob", "Carol"]);
        assert_eq!(top_authors(&commits, 2), ["Dave", "Alice"]);
        assert_eq!(top_authors(&commits, 0), [] as [String; 0]);
        assert_eq!(top_authors(&[], 5), [] as [String; 0]);
    }
}
