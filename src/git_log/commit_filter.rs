//! 読み込んだコミットを、語・作者・期間で絞り込む条件。

use std::cmp::Reverse;
use std::collections::HashMap;

use crate::git::Commit;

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
            Self::Day => "過去 24 時間",
            Self::Week => "過去 7 日",
            Self::Month => "過去 30 日",
            Self::Year => "過去 1 年",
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
