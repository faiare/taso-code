//! 公開されている最新の版。GitHub のリリースから読む。

use std::fmt;

use anyhow::{Context as _, Result};
use serde::Deserialize;

/// リリースのあるリポジトリ。
const REPOSITORY: &str = "faiare/taso-code";

/// 最新のリリースを返す API。下書きと先行版は入らない。
pub fn latest_url() -> String {
    format!("https://api.github.com/repos/{REPOSITORY}/releases/latest")
}

/// 利用者が自分でダウンロードするページ。
pub fn download_page() -> String {
    format!("https://github.com/{REPOSITORY}/releases/latest")
}

/// アプリの版（`0.1.0`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    /// このアプリの版。
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("the version in Cargo.toml has three numbers")
    }

    /// 数を 3 つ並べた形だけを読む。
    pub fn parse(text: &str) -> Option<Self> {
        let mut numbers = text.split('.').map(|number| {
            // `+1` も数として読めてしまうので除く。
            number
                .bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| number.parse().ok())
                .flatten()
        });
        let version = [numbers.next()??, numbers.next()??, numbers.next()??];
        numbers.next().is_none().then_some(Self(version))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// 公開されているリリースと、その dmg。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// dmg の URL。
    pub image: String,
    /// dmg の大きさ（バイト）。
    pub size: u64,
    /// dmg の SHA-256（16 進）。
    pub sha256: String,
}

impl Release {
    /// GitHub の応答を読む。
    pub fn parse(response: &str) -> Result<Self> {
        #[derive(Deserialize)]
        struct Response {
            tag_name: String,
            assets: Vec<Asset>,
        }
        #[derive(Deserialize)]
        struct Asset {
            name: String,
            size: u64,
            digest: Option<String>,
            browser_download_url: String,
        }
        let response: Response = serde_json::from_str(response)?;
        let tag = &response.tag_name;
        let version = tag
            .strip_prefix('v')
            .and_then(Version::parse)
            .with_context(|| format!("unexpected tag: {tag}"))?;
        // 名前は `macos/release.sh` が付ける。
        let name = format!("Taso-Code-{version}-aarch64.dmg");
        let asset = response
            .assets
            .into_iter()
            .find(|asset| asset.name == name)
            .with_context(|| format!("{name} is not in the release"))?;
        let sha256 = asset
            .digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .with_context(|| format!("{name} has no SHA-256"))?
            .to_owned();
        Ok(Self {
            version,
            image: asset.browser_download_url,
            size: asset.size,
            sha256,
        })
    }

    /// 変更点を読むページ。
    pub fn page(&self) -> String {
        let version = self.version;
        format!("https://github.com/{REPOSITORY}/releases/tag/v{version}")
    }

    /// dmg のおおよその大きさ（MB）。
    pub fn megabytes(&self) -> u64 {
        self.size.div_ceil(1_000_000)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Release, Version};

    #[test]
    fn only_three_plain_numbers_are_a_version() {
        assert_eq!(Version::parse("1.2.3"), Some(Version([1, 2, 3])));
        assert_eq!(Version::parse("0.0.0"), Some(Version([0, 0, 0])));
        for text in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.3-beta",
            "+1.2.3",
            "1.+2.3",
            "-1.2.3",
            "1..3",
            "1.2.",
            " 1.2.3",
            "1.2.3\n",
        ] {
            assert_eq!(Version::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn versions_are_compared_number_by_number() {
        let version = |text| Version::parse(text).unwrap();
        assert!(version("0.10.0") > version("0.9.9"));
        assert!(version("1.0.0") > version("0.99.99"));
        assert!(version("0.1.10") > version("0.1.9"));
        assert_eq!(version("0.10.0").to_string(), "0.10.0");
    }

    const DIGEST: &str = "sha256:0123abcd";
    const IMAGE: &str = "Taso-Code-1.2.3-aarch64.dmg";

    /// `releases/latest` の応答のうち、読むところと、読まないところ。
    fn response(tag: &str, assets: &Value) -> String {
        json!({"tag_name": tag, "name": "Release", "draft": false, "assets": assets}).to_string()
    }

    fn asset(name: &str, size: u64, digest: Option<&str>) -> Value {
        json!({
            "name": name,
            "size": size,
            "digest": digest,
            "browser_download_url": format!("https://example.invalid/{name}"),
            "content_type": "application/octet-stream",
        })
    }

    #[test]
    fn the_disk_image_of_the_release_is_read() {
        let assets = json!([
            asset("Taso-Code-1.2.3-x86_64.dmg", 1, Some("sha256:ffff")),
            asset(IMAGE, 12_000_001, Some(DIGEST)),
        ]);

        let release = Release::parse(&response("v1.2.3", &assets)).unwrap();

        assert_eq!(
            release,
            Release {
                version: Version([1, 2, 3]),
                image: format!("https://example.invalid/{IMAGE}"),
                size: 12_000_001,
                sha256: "0123abcd".to_owned(),
            }
        );
        assert_eq!(release.megabytes(), 13);
        assert_eq!(
            release.page(),
            "https://github.com/faiare/taso-code/releases/tag/v1.2.3"
        );
    }

    #[test]
    fn a_release_that_cannot_be_checked_is_an_error() {
        let good = json!([asset(IMAGE, 1, Some(DIGEST))]);
        for (what, text) in [
            ("v のないタグ", response("1.2.3", &good)),
            ("数が 2 つのタグ", response("v1.2", &good)),
            ("先行版のタグ", response("v1.2.3-beta", &good)),
            ("dmg がない", response("v1.2.3", &json!([]))),
            ("別の版の dmg しかない", response("v1.2.4", &good)),
            (
                "digest がない",
                response("v1.2.3", &json!([asset(IMAGE, 1, None)])),
            ),
            (
                "SHA-256 でない digest",
                response("v1.2.3", &json!([asset(IMAGE, 1, Some("sha512:00"))])),
            ),
            ("エラーの応答", r#"{"message": "Not Found"}"#.to_owned()),
            ("JSON でない", "<html></html>".to_owned()),
        ] {
            assert!(Release::parse(&text).is_err(), "{what}: {text}");
        }
    }
}
