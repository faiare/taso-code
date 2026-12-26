//! 1 つの依存について見せること（版の並びと、脆弱性の説明）。

use std::cmp::Ordering;

use crate::localization::{self, tr, tr_format};

use super::ecosystem::Ecosystem;
use super::registry::{Advisory, Versions};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// 入っている版。
    installed: Option<String>,
    /// レジストリに尋ねていないか、答えがなければ `None`。
    published: Option<Published>,
    vulnerabilities: Vec<Vulnerability>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Published {
    /// 書いてある範囲に入る、最も新しい版。
    in_range: Option<String>,
    latest: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Vulnerability {
    title: String,
    severity: Option<String>,
    fixed: Option<String>,
}

/// 版の目立たせ方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Muted,
    /// 入っている版より新しい。
    Newer,
    /// 脆弱性がある。
    Vulnerable,
}

impl Status {
    pub fn new(
        ecosystem: Ecosystem,
        constraint: &str,
        installed: Option<String>,
        versions: Option<&Versions>,
        advisories: &[Advisory],
    ) -> Self {
        let published = versions.map(|versions| Published {
            in_range: versions.newest_in(ecosystem, constraint).map(str::to_owned),
            latest: versions.latest.clone(),
        });
        let vulnerabilities = advisories
            .iter()
            .map(|advisory| Vulnerability {
                title: plain(&advisory.title),
                severity: advisory.severity.clone(),
                fixed: versions
                    .zip(installed.as_deref())
                    .and_then(|(versions, installed)| {
                        versions.fixed_after(ecosystem, installed, &advisory.affected)
                    })
                    .map(str::to_owned),
            })
            .collect();
        Self {
            installed,
            published,
            vulnerabilities,
        }
    }

    /// 行の右に出す「入っている版 / 範囲内の最新 / 最新」。最新なら 1 つにまとめ、何も分からなければ空。
    pub fn label(&self, ecosystem: Ecosystem) -> Vec<(String, Tone)> {
        let installed_tone = if self.vulnerabilities.is_empty() {
            Tone::Muted
        } else {
            Tone::Vulnerable
        };
        let installed = self.installed.as_deref();
        let Some(published) = &self.published else {
            return installed
                .map(|version| (version.to_owned(), installed_tone))
                .into_iter()
                .collect();
        };
        let order = |version: Option<&str>| ecosystem.compare(version?, installed?);
        let latest = published.latest.as_deref();
        if order(latest) == Some(Ordering::Equal) {
            return vec![(installed.unwrap_or_default().to_owned(), installed_tone)];
        }
        let shown = |version: Option<&str>| version.unwrap_or("–").to_owned();
        let newer = |version: Option<&str>| {
            let tone = match order(version) {
                Some(Ordering::Greater) => Tone::Newer,
                _ => Tone::Muted,
            };
            (shown(version), tone)
        };
        vec![
            (shown(installed), installed_tone),
            (" / ".into(), Tone::Muted),
            newer(published.in_range.as_deref()),
            (" / ".into(), Tone::Muted),
            newer(latest),
        ]
    }

    /// 脆弱性の説明（マークダウン）。なければ `None`。
    pub fn warning(&self, name: &str) -> Option<String> {
        let installed = self.installed.as_deref()?;
        if self.vulnerabilities.is_empty() {
            return None;
        }
        let count = self.vulnerabilities.len();
        let vulnerabilities = localization::plural(count, "vulnerability", "vulnerabilities");
        let mut text = tr_format!(
            "{name} {installed} には既知の脆弱性が {count} 件あります",
            "{name} {installed} has {count} known {vulnerabilities}",
            "{name} {installed}에 알려진 취약점이 {count}건 있습니다"
        );
        for vulnerability in &self.vulnerabilities {
            text.push_str("\n\n- ");
            text.push_str(&vulnerability.describe());
        }
        Some(text)
    }
}

impl Vulnerability {
    fn describe(&self) -> String {
        let title = &self.title;
        let severity = severity_name(self.severity.as_deref());
        match &self.fixed {
            Some(fixed) => tr_format!(
                "{title}（深刻度: {severity}、{fixed} で修正）",
                "{title} (severity: {severity}, fixed in {fixed})",
                "{title}(심각도: {severity}, {fixed}에서 수정됨)"
            ),
            None => tr_format!(
                "{title}（深刻度: {severity}、修正された版なし）",
                "{title} (severity: {severity}, no fixed version)",
                "{title}(심각도: {severity}, 수정된 버전 없음)"
            ),
        }
    }
}

fn severity_name(severity: Option<&str>) -> &'static str {
    match severity {
        Some("critical") => tr!("重大", "critical", "치명적"),
        Some("high") => tr!("高", "high", "높음"),
        Some("moderate" | "medium") => tr!("中", "moderate", "보통"),
        Some("low") => tr!("低", "low", "낮음"),
        Some("info") => tr!("情報", "info", "정보"),
        _ => tr!("不明", "unknown", "알 수 없음"),
    }
}

/// レジストリの書いた題を、マークダウンのリンク・画像・HTML にならない 1 行にする（説明を出しただけで
/// 外の画像を取りに行かないように）。
fn plain(title: &str) -> String {
    let mut plain = String::new();
    for ch in title.chars().take(300) {
        match ch {
            '[' | ']' | '<' | '\\' => {
                plain.push('\\');
                plain.push(ch);
            }
            ch if ch.is_whitespace() || ch.is_control() => plain.push(' '),
            ch => plain.push(ch),
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::{Status, Tone};
    use crate::dependencies::ecosystem::Ecosystem::Npm;
    use crate::dependencies::registry::{Advisory, Versions, parse_versions};

    fn versions() -> Versions {
        let response = br#"{"dist-tags": {"latest": "2.1.0"},
            "versions": {"1.0.0": {}, "1.0.1": {}, "1.2.0": {}, "2.1.0": {}}}"#;
        parse_versions(Npm, "a", response).unwrap()
    }

    fn status(installed: Option<&str>, advisories: &[Advisory]) -> Status {
        let installed = installed.map(str::to_owned);
        Status::new(Npm, "^1.0.0", installed, Some(&versions()), advisories)
    }

    fn text(status: &Status) -> String {
        status
            .label(Npm)
            .into_iter()
            .map(|(text, _)| text)
            .collect()
    }

    #[test]
    fn the_three_versions_are_shown_unless_the_latest_is_installed() {
        let old = status(Some("1.0.0"), &[]);
        assert_eq!(text(&old), "1.0.0 / 1.2.0 / 2.1.0");
        assert_eq!(old.label(Npm)[0].1, Tone::Muted);
        assert_eq!(old.label(Npm)[2].1, Tone::Newer);
        assert_eq!(old.label(Npm)[4].1, Tone::Newer);
        let in_range = status(Some("1.2.0"), &[]);
        assert_eq!(in_range.label(Npm)[2].1, Tone::Muted);
        assert_eq!(
            status(Some("2.1.0"), &[]).label(Npm),
            [("2.1.0".into(), Tone::Muted)]
        );
        assert_eq!(text(&status(None, &[])), "– / 1.2.0 / 2.1.0");
    }

    #[test]
    fn without_the_registry_only_the_installed_version_is_shown() {
        let status = |installed: Option<&str>| {
            Status::new(Npm, "^1.0.0", installed.map(str::to_owned), None, &[])
        };
        assert_eq!(text(&status(Some("1.0.0"))), "1.0.0");
        assert_eq!(text(&status(None)), "");
    }

    #[test]
    fn vulnerabilities_tell_the_title_the_severity_and_the_fixed_version() {
        let advisory = |title: &str, affected: &str| Advisory {
            title: title.into(),
            severity: Some("high".into()),
            affected: affected.into(),
        };
        let found = [
            advisory("Bad ![x](https://example.com/x.png)\n<b>", "<1.0.1"),
            advisory("Worse", "*"),
        ];
        let status = status(Some("1.0.0"), &found);
        assert_eq!(status.label(Npm)[0].1, Tone::Vulnerable);
        assert_eq!(
            status.warning("a").unwrap(),
            "a 1.0.0 には既知の脆弱性が 2 件あります\n\n\
             - Bad !\\[x\\](https://example.com/x.png) \\<b>（深刻度: 高、1.0.1 で修正）\n\n\
             - Worse（深刻度: 高、修正された版なし）"
        );
        assert_eq!(super::Status::default().warning("a"), None);
    }
}
