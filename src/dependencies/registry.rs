//! 公開のレジストリへの問い合わせ。利用者の `curl` で、https だけを使う。
//!
//! 送るのはパッケージの名前と、脆弱性を尋ねるための入っている版だけ。認証情報は、利用者の `curl` の
//! 設定（`~/.curlrc`）も含めて使わない。

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs::DirBuilder;
use std::io::Write as _;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context as _, Result};
use gpui_kit::{App, Global};
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::json;

use super::ecosystem::Ecosystem;
use super::installed::without_v;
use super::read_bytes;
use crate::child_process::ProcessGroup;

/// 同時につなぐ数。
const PARALLEL: usize = 6;
/// 1 つの応答を待つ秒数。
const TIMEOUT: usize = 30;
/// 1 つの応答の、圧縮されたままの大きさの上限（`next` で 2 MB ほど）。
const MAX_DOWNLOAD: usize = 16 * 1024 * 1024;

/// 1 件の問い合わせ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub url: String,
    headers: Vec<&'static str>,
    /// あれば POST で送る。
    pub body: Option<String>,
}

/// 問い合わせを送り、応答（失敗したら `None`）を同じ順に返す。バックグラウンドで呼ぶ。
pub type Transport = Arc<dyn Fn(&[Request]) -> Vec<Option<Vec<u8>>> + Send + Sync>;

/// 通信してよいことの印。
struct Enabled(Transport);

impl Global for Enabled {}

/// 通信に使うものを決める。呼ばなければ、どこにも問い合わせない（テストがネットワークに出ないように）。
pub fn init(transport: Transport, cx: &mut App) {
    cx.set_global(Enabled(transport));
}

pub fn transport(cx: &App) -> Option<Transport> {
    Some(cx.try_global::<Enabled>()?.0.clone())
}

/// 利用者の `curl` で通信する。失敗は黙って `None` にする（オフラインでも知らせを出さない）。
pub fn curl() -> Transport {
    Arc::new(|requests| {
        fetch(requests).unwrap_or_else(|error| {
            eprintln!("依存の版を問い合わせられません: {error}");
            vec![None; requests.len()]
        })
    })
}

/// パッケージの、公開されている版。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Versions {
    /// 新しい順。最新の正式な版より古い先行版は除く。
    pub releases: Vec<String>,
    /// 勧められている版（npm の `latest`、Composer では最新の正式な版）。
    pub latest: Option<String>,
    /// npm の、版に付けた名前（`next` など）。
    tags: HashMap<String, String>,
}

/// 入っている版に当てはまる脆弱性。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advisory {
    pub title: String,
    pub severity: Option<String>,
    /// 脆弱性のある版の範囲。
    pub affected: String,
}

impl Versions {
    fn new(ecosystem: Ecosystem, versions: Vec<String>, tags: HashMap<String, String>) -> Self {
        let mut releases = ecosystem.newest_first(versions);
        let newest_stable = releases
            .iter()
            .position(|version| ecosystem.is_stable(version));
        if let Some(newest) = newest_stable {
            // 毎日の版などが数千あるパッケージもあり、覚えておくには多すぎる。
            let mut ix = 0;
            releases.retain(|version| {
                ix += 1;
                ix <= newest + 1 || ecosystem.is_stable(version)
            });
        }
        let latest = tags
            .get("latest")
            .or_else(|| releases.get(newest_stable.unwrap_or_default()))
            .cloned();
        Self {
            releases,
            latest,
            tags,
        }
    }

    /// `constraint` で入る、最も新しい版。
    pub fn newest_in(&self, ecosystem: Ecosystem, constraint: &str) -> Option<&str> {
        if let Some(version) = self.tags.get(constraint) {
            return Some(version);
        }
        let range = ecosystem.range(constraint)?;
        // npm は、範囲に入るなら、数の大きい版より `latest` を選ぶ。
        if let Some(latest) = &self.latest
            && range.contains(latest)
        {
            return Some(latest);
        }
        let mut inside = self
            .releases
            .iter()
            .filter(|version| range.contains(version));
        let first = inside.next()?;
        if ecosystem.is_stable(first) {
            return Some(first);
        }
        // 先行版は、正式な版がなければ使う。
        Some(
            inside
                .find(|version| ecosystem.is_stable(version))
                .unwrap_or(first),
        )
    }

    /// `installed` より新しく、`affected` に入らない、最も古い正式な版。
    pub fn fixed_after(
        &self,
        ecosystem: Ecosystem,
        installed: &str,
        affected: &str,
    ) -> Option<&str> {
        let range = ecosystem.range(affected)?;
        self.releases
            .iter()
            .rev()
            .filter(|version| ecosystem.is_stable(version))
            .find(|version| {
                ecosystem
                    .compare(version, installed)
                    .is_some_and(std::cmp::Ordering::is_gt)
                    && !range.affects(version)
            })
            .map(String::as_str)
    }
}

/// `name` の版の一覧の問い合わせ。
pub fn versions_request(ecosystem: Ecosystem, name: &str) -> Request {
    match ecosystem {
        Ecosystem::Npm => Request {
            url: format!("https://registry.npmjs.org/{}", name.replace('/', "%2F")),
            // 依存の解決に要るものだけの、小さい形。
            headers: vec!["Accept: application/vnd.npm.install-v1+json"],
            body: None,
        },
        Ecosystem::Composer => Request {
            url: format!("https://repo.packagist.org/p2/{}.json", name.to_lowercase()),
            headers: Vec::new(),
            body: None,
        },
    }
}

/// 対応の、キーだけを読む（版ごとの中身は大きく、使わない）。
fn keys<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    struct Keys;
    impl<'de> Visitor<'de> for Keys {
        type Value = Vec<String>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a map")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut keys = Vec::new();
            while let Some((key, IgnoredAny)) = map.next_entry()? {
                keys.push(key);
            }
            Ok(keys)
        }
    }
    deserializer.deserialize_map(Keys)
}

/// [`versions_request`] の応答を読む。
pub fn parse_versions(ecosystem: Ecosystem, name: &str, response: &[u8]) -> Option<Versions> {
    match ecosystem {
        Ecosystem::Npm => {
            #[derive(Deserialize)]
            struct Package {
                #[serde(default, rename = "dist-tags")]
                tags: HashMap<String, String>,
                #[serde(deserialize_with = "keys")]
                versions: Vec<String>,
            }
            let package: Package = serde_json::from_slice(response).ok()?;
            Some(Versions::new(ecosystem, package.versions, package.tags))
        }
        Ecosystem::Composer => {
            #[derive(Deserialize)]
            struct Response {
                packages: HashMap<String, Vec<Release>>,
            }
            #[derive(Deserialize)]
            struct Release {
                version: String,
            }
            let mut response: Response = serde_json::from_slice(response).ok()?;
            let releases = response.packages.remove(&name.to_lowercase())?;
            let versions = releases
                .into_iter()
                .map(|release| without_v(&release.version).to_owned())
                .collect();
            Some(Versions::new(ecosystem, versions, HashMap::new()))
        }
    }
}

/// `installed`（名前と版）の脆弱性の、まとめての問い合わせ。
pub fn advisories_request(ecosystem: Ecosystem, installed: &[(String, String)]) -> Request {
    match ecosystem {
        Ecosystem::Npm => {
            let mut versions: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for (name, version) in installed {
                versions.entry(name).or_default().push(version);
            }
            Request {
                url: "https://registry.npmjs.org/-/npm/v1/security/advisories/bulk".into(),
                headers: vec!["Content-Type: application/json"],
                body: Some(json!(versions).to_string()),
            }
        }
        Ecosystem::Composer => {
            let names: Vec<_> = installed
                .iter()
                .map(|(name, _)| format!("packages[]={}", name.to_lowercase()))
                .collect();
            Request {
                url: "https://packagist.org/api/security-advisories/".into(),
                headers: Vec::new(),
                body: Some(names.join("&")),
            }
        }
    }
}

/// [`advisories_request`] の応答から、入っている版に当てはまるものを、`installed` の順に返す。
pub fn parse_advisories(
    ecosystem: Ecosystem,
    installed: &[(String, String)],
    response: &[u8],
) -> Option<Vec<Vec<Advisory>>> {
    #[derive(Deserialize)]
    struct Entry {
        title: String,
        severity: Option<String>,
        #[serde(alias = "vulnerable_versions", alias = "affectedVersions")]
        affected: String,
    }
    #[derive(Deserialize)]
    struct Packagist {
        advisories: PerPackage,
    }
    /// 1 件もなければ、空の配列を返すレジストリがある。
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum PerPackage {
        Some(HashMap<String, Vec<Entry>>),
        None([IgnoredAny; 0]),
    }
    let per_package: PerPackage = match ecosystem {
        Ecosystem::Npm => serde_json::from_slice(response).ok()?,
        Ecosystem::Composer => {
            serde_json::from_slice::<Packagist>(response)
                .ok()?
                .advisories
        }
    };
    let entries = match per_package {
        PerPackage::Some(entries) => entries,
        PerPackage::None(_) => HashMap::new(),
    };
    let found = installed
        .iter()
        .map(|(name, version)| {
            let key = match ecosystem {
                Ecosystem::Npm => name.clone(),
                Ecosystem::Composer => name.to_lowercase(),
            };
            entries
                .get(&key)
                .into_iter()
                .flatten()
                .filter(|entry| {
                    ecosystem
                        .range(&entry.affected)
                        .is_some_and(|range| range.affects(version))
                })
                .map(|entry| Advisory {
                    title: entry.title.clone(),
                    severity: entry.severity.clone(),
                    affected: entry.affected.clone(),
                })
                .collect()
        })
        .collect();
    Some(found)
}

/// 応答を受け取る間だけのディレクトリ。
struct Downloads(PathBuf);

impl Downloads {
    fn new() -> Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("taso-code-versions-{}-{number}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        // 前に同じ番号のプロセスが残したもの。
        std::fs::remove_dir_all(&dir).ok();
        // すでにあれば失敗するので、ほかの利用者の置いたものは使わない。
        DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Downloads {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// すべての問い合わせを、1 つの `curl` で送る。
fn fetch(requests: &[Request]) -> Result<Vec<Option<Vec<u8>>>> {
    let downloads = Downloads::new()?;
    let mut group = ProcessGroup::new()?;
    let mut command = Command::new("curl");
    command
        // 利用者の `~/.curlrc`（認証情報を足せる）を読まない。必ず最初に置く。
        .arg("--disable")
        .args(["--parallel", "--parallel-max", &PARALLEL.to_string()])
        // 名前がほかの利用者に見えないよう、引数でなく標準入力で渡す。
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let curl = group.spawn(&mut command)?;
    let mut input = curl.stdin.take().context("stdin is piped")?;
    input.write_all(config(requests, &downloads.0).as_bytes())?;
    drop(input);
    // 一部だけが失敗しても、届いたものは使う。
    curl.wait()?;
    Ok((0..requests.len())
        .map(|ix| read_bytes(&downloads.0.join(ix.to_string())))
        .collect())
}

/// `curl` の設定の形で書いた `requests`。応答は `dir` に番号の名前で置く。リダイレクトには従わない。
fn config(requests: &[Request], dir: &Path) -> String {
    let mut config = String::new();
    for (ix, request) in requests.iter().enumerate() {
        if ix > 0 {
            config.push_str("next\n");
        }
        let output = dir.join(ix.to_string());
        let _ = write!(
            config,
            "url = {}\noutput = {}\nproto = \"=https\"\ntlsv1.2\nfail\nsilent\ncompressed\ngloboff\n\
             connect-timeout = 10\nmax-time = {TIMEOUT}\nmax-filesize = {MAX_DOWNLOAD}\n",
            quoted(&request.url),
            quoted(&output.to_string_lossy()),
        );
        for header in &request.headers {
            let _ = writeln!(config, "header = {}", quoted(header));
        }
        if let Some(body) = &request.body {
            let _ = writeln!(config, "data-raw = {}", quoted(body));
        }
    }
    config
}

fn quoted(text: &str) -> String {
    let text = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{}\"", text.replace('\n', "\\n").replace('\r', "\\r"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::{
        Versions, advisories_request, config, curl, parse_advisories, parse_versions,
        versions_request,
    };
    use crate::dependencies::ecosystem::Ecosystem::{self, Composer, Npm};

    fn npm(versions: &[&str], latest: &str) -> Versions {
        let versions: serde_json::Map<_, _> = versions
            .iter()
            .map(|version| ((*version).to_owned(), json!({"dist": {}})))
            .collect();
        let tags = json!({"latest": latest, "next": "3.0.0-rc.1"});
        let response = json!({"name": "a", "dist-tags": tags, "versions": versions});
        parse_versions(Npm, "a", response.to_string().as_bytes()).unwrap()
    }

    fn installed(entries: &[(&str, &str)]) -> Vec<(String, String)> {
        entries
            .iter()
            .map(|(name, version)| ((*name).to_owned(), (*version).to_owned()))
            .collect()
    }

    #[test]
    fn npm_versions_are_listed_from_the_newest_without_old_prereleases() {
        let all = ["1.0.0", "2.0.0-beta.1", "2.10.0", "2.9.0", "3.0.0-rc.1"];
        let versions = npm(&all, "2.9.0");
        assert_eq!(
            versions.releases,
            ["3.0.0-rc.1", "2.10.0", "2.9.0", "1.0.0"]
        );
        assert_eq!(versions.latest.as_deref(), Some("2.9.0"));
        // `latest` が範囲に入れば、数の大きい版より優先する。
        assert_eq!(versions.newest_in(Npm, "^2.0.0"), Some("2.9.0"));
        assert_eq!(versions.newest_in(Npm, ">=2.10.0"), Some("2.10.0"));
        assert_eq!(versions.newest_in(Npm, "^1.0.0"), Some("1.0.0"));
        assert_eq!(versions.newest_in(Npm, "next"), Some("3.0.0-rc.1"));
        assert_eq!(versions.newest_in(Npm, "^9.0.0"), None);
        assert_eq!(versions.newest_in(Npm, "unknown"), None);
    }

    #[test]
    fn composer_versions_are_read_from_the_minified_metadata() {
        let response = json!({"minified": "composer/2.0", "packages": {"a/b": [
            {"name": "a/b", "version": "v2.0.0-beta1"}, {"version": "v1.4.0"}, {"version": "1.3.0"}
        ]}});
        let versions = parse_versions(Composer, "A/b", response.to_string().as_bytes()).unwrap();
        assert_eq!(versions.releases, ["2.0.0-beta1", "1.4.0", "1.3.0"]);
        assert_eq!(versions.latest.as_deref(), Some("1.4.0"));
        assert_eq!(versions.newest_in(Composer, "^1.0"), Some("1.4.0"));
        assert_eq!(versions.newest_in(Composer, "~1.3.0"), Some("1.3.0"));
        assert_eq!(
            versions.newest_in(Composer, "^2.0@beta"),
            Some("2.0.0-beta1")
        );
        assert_eq!(parse_versions(Composer, "a/b", b"<html>"), None);
    }

    #[test]
    fn only_advisories_of_the_installed_version_are_kept() {
        let asked = installed(&[("a", "1.2.0"), ("b", "1.0.0")]);
        let response = json!({"a": [
            {"id": 1, "url": "u", "title": "x", "severity": "high", "vulnerable_versions": "<1.3.0"},
            {"id": 2, "url": "u", "title": "y", "severity": "low", "vulnerable_versions": "<1.2.0"},
        ]});
        let found = parse_advisories(Npm, &asked, response.to_string().as_bytes()).unwrap();
        assert_eq!(found.iter().map(Vec::len).collect::<Vec<_>>(), [1, 0]);
        assert_eq!(found[0][0].title, "x");
        let versions = npm(&["1.2.0", "1.2.9", "1.3.0-rc.1", "1.3.0", "1.4.0"], "1.4.0");
        let affected = &found[0][0].affected;
        assert_eq!(versions.fixed_after(Npm, "1.2.0", affected), Some("1.3.0"));
        assert_eq!(versions.fixed_after(Npm, "1.2.0", "*"), None);

        let asked = installed(&[("A/b", "7.4.0")]);
        let response = json!({"advisories": {"a/b": [
            {"title": "z", "severity": null, "affectedVersions": ">=8.0.0,<8.0.1|>=7.0.0,<7.4.5"}
        ]}});
        let found = parse_advisories(Composer, &asked, response.to_string().as_bytes()).unwrap();
        assert_eq!(found[0][0].severity, None);
        let found = parse_advisories(Composer, &asked, br#"{"advisories": []}"#).unwrap();
        assert_eq!(found[0], []);
        assert_eq!(parse_advisories(Npm, &asked, b"{"), None);
    }

    #[test]
    fn requests_go_only_to_the_public_registries_over_https() {
        let asked = installed(&[("@s/a", "1.0.0"), ("@s/a", "2.0.0")]);
        let request = advisories_request(Npm, &asked);
        assert_eq!(
            request.body.as_deref(),
            Some(r#"{"@s/a":["1.0.0","2.0.0"]}"#)
        );
        let requests = [
            versions_request(Npm, "@s/a"),
            versions_request(Composer, "A/b"),
            request,
            advisories_request(Composer, &installed(&[("A/b", "1.0"), ("c/d", "2.0")])),
        ];
        let config = config(&requests, Path::new("/tmp/x"));
        let lines = |prefix: &str| -> Vec<&str> {
            config
                .lines()
                .filter_map(|line| line.strip_prefix(prefix))
                .collect()
        };
        assert_eq!(
            lines("url = "),
            [
                "\"https://registry.npmjs.org/@s%2Fa\"",
                "\"https://repo.packagist.org/p2/a/b.json\"",
                "\"https://registry.npmjs.org/-/npm/v1/security/advisories/bulk\"",
                "\"https://packagist.org/api/security-advisories/\"",
            ]
        );
        assert_eq!(
            lines("data-raw = "),
            [
                r#""{\"@s/a\":[\"1.0.0\",\"2.0.0\"]}""#,
                "\"packages[]=a/b&packages[]=c/d\"",
            ]
        );
        assert_eq!(lines("proto = "), ["\"=https\""; 4]);
        assert_eq!(lines("next").len(), 3);
        assert!(!config.contains("location"));
    }

    /// 本物のレジストリに尋ねる。応答の形が変わっていないかを、手で確かめるときに動かす。
    #[test]
    #[ignore = "ネットワークを使う"]
    fn the_real_registries_answer() {
        let cases: [(Ecosystem, &str, &str); 2] = [
            (Npm, "lodash", "4.17.15"),
            (Composer, "guzzlehttp/guzzle", "7.0.0"),
        ];
        for (ecosystem, name, version) in cases {
            let asked = installed(&[(name, version)]);
            let responses = curl()(&[
                versions_request(ecosystem, name),
                advisories_request(ecosystem, &asked),
                versions_request(ecosystem, "taso-code-missing/taso-code-missing"),
            ]);
            let versions = parse_versions(ecosystem, name, responses[0].as_ref().unwrap()).unwrap();
            assert!(versions.latest.is_some());
            let found =
                parse_advisories(ecosystem, &asked, responses[1].as_ref().unwrap()).unwrap();
            assert_ne!(found[0], []);
            let affected = &found[0][0].affected;
            assert!(versions.fixed_after(ecosystem, version, affected).is_some());
            assert_eq!(responses[2], None);
        }
    }
}
