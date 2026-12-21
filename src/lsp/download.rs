//! 言語サーバーのダウンロードとインストール。
//!
//! 取得先・バージョン・ハッシュはアプリに組み込んで固定し、取得したファイルはハッシュを
//! 確かめてから展開する。通信と展開は利用者の `curl`・`gunzip`・`tar` に任せる
//! （HTTP や展開のクレートを足さない）。インストール先はアプリのデータディレクトリの
//! `servers/<名前>/<バージョン>/`。

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context as _, Result, bail};
use sha2::{Sha256, Sha512};

use super::servers::ServerKind;

/// ダウンロードするもの。
pub struct Artifact {
    /// インストール先のディレクトリの名前。
    pub slug: &'static str,
    pub version: &'static str,
    pub url: &'static str,
    /// 確認のダイアログに出す取得元。
    pub source: &'static str,
    /// おおよその大きさ（MB）。確認のダイアログに出す。
    pub megabytes: u32,
    pub digest: Digest,
    pub format: Format,
    /// インストール先のディレクトリから見た、実行ファイルのパス。
    pub executable: &'static str,
}

/// 取得したファイルの、16 進で書いたハッシュ。
pub enum Digest {
    Sha256(&'static str),
    Sha512(&'static str),
}

pub enum Format {
    /// gzip で圧縮した 1 つの実行ファイル。
    Gzip,
    /// tar.gz（npm のパッケージ）。
    TarGz,
}

const RUST_ANALYZER_VERSION: &str = "2026-12-14";
const TYPESCRIPT_VERSION: &str = "7.1.2";

/// `kind` のサーバーの、この OS・CPU 向けのもの。配っていなければ `None`。
pub fn artifact(kind: ServerKind) -> Option<&'static Artifact> {
    match kind {
        ServerKind::RustAnalyzer => rust_analyzer(),
        ServerKind::TypeScript => typescript(),
    }
}

macro_rules! rust_analyzer_artifact {
    ($target:literal, $megabytes:literal, $sha256:literal) => {
        Artifact {
            slug: "rust-analyzer",
            version: RUST_ANALYZER_VERSION,
            url: concat!(
                "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-14/rust-analyzer-",
                $target,
                ".gz"
            ),
            source: concat!("GitHub の rust-lang/rust-analyzer（rust-analyzer-", $target, ".gz）"),
            megabytes: $megabytes,
            digest: Digest::Sha256($sha256),
            format: Format::Gzip,
            executable: "rust-analyzer",
        }
    };
}

macro_rules! typescript_artifact {
    ($platform:literal, $megabytes:literal, $sha512:literal) => {
        Artifact {
            slug: "typescript",
            version: TYPESCRIPT_VERSION,
            url: concat!(
                "https://registry.npmjs.org/@typescript/typescript-",
                $platform,
                "/-/typescript-",
                $platform,
                "-7.1.2.tgz"
            ),
            source: concat!("npm の @typescript/typescript-", $platform),
            megabytes: $megabytes,
            digest: Digest::Sha512($sha512),
            format: Format::TarGz,
            executable: "package/lib/tsc",
        }
    };
}

fn rust_analyzer() -> Option<&'static Artifact> {
    static AARCH64_MACOS: Artifact = rust_analyzer_artifact!(
        "aarch64-apple-darwin",
        15,
        "ee92f8dc78d46b0e8929d18da8184f40f6e839c009a7bc1b64a3d4ad00ee9e4f"
    );
    static X86_64_MACOS: Artifact = rust_analyzer_artifact!(
        "x86_64-apple-darwin",
        16,
        "558f50537c3852ca9f911c08fbc9252def05aedfa45f9c0ad641e93b4eab04db"
    );
    static AARCH64_LINUX: Artifact = rust_analyzer_artifact!(
        "aarch64-unknown-linux-gnu",
        16,
        "f09f3e77c07f928b9dc8d56589fb33104f8fe0a4c2a7ea8cf3984d33f3f34058"
    );
    static X86_64_LINUX: Artifact = rust_analyzer_artifact!(
        "x86_64-unknown-linux-gnu",
        16,
        "44c2436c03cc11c5d937bcb6724f7af28ee82912bc8dfd40d93d552b4f683584"
    );
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some(&AARCH64_MACOS),
        ("macos", "x86_64") => Some(&X86_64_MACOS),
        ("linux", "aarch64") => Some(&AARCH64_LINUX),
        ("linux", "x86_64") => Some(&X86_64_LINUX),
        _ => None,
    }
}

fn typescript() -> Option<&'static Artifact> {
    static DARWIN_ARM64: Artifact = typescript_artifact!(
        "darwin-arm64",
        11,
        "44e56087c76d8a9a1910f17ff624f42978e649862a12f264134959d38842397b8933b69a664fdcaa8ae48d34f14e0e5f94d3668139229c830a2eca3bc6ca9000"
    );
    static DARWIN_X64: Artifact = typescript_artifact!(
        "darwin-x64",
        10,
        "33a958a8ffd1464fd1eea842d7fd70e76f536bd8fec4f98f0b4ed556a25f7cf443712795ea06a916edf3ea4a63bfca6de43dee9238e89c6ece67eea569ae00f5"
    );
    static LINUX_ARM64: Artifact = typescript_artifact!(
        "linux-arm64",
        10,
        "cead246047890b6dc37e01aa87c9aec4e2440213716d6a6c1e98f3d6249ec7bb0eee65f9b4666c2cf9881903bb22424f41834bc524115f8147a6f1f4f78b93d7"
    );
    static LINUX_X64: Artifact = typescript_artifact!(
        "linux-x64",
        10,
        "2d2bff26d3793961426e9b51381525aa019a605d5fee817c8c30afad988621440965911f09623a40f5735772ffa3c6add0f6af3d2ceb8d585f50f76926f83472"
    );
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some(&DARWIN_ARM64),
        ("macos", "x86_64") => Some(&DARWIN_X64),
        ("linux", "aarch64") => Some(&LINUX_ARM64),
        ("linux", "x86_64") => Some(&LINUX_X64),
        _ => None,
    }
}

impl Artifact {
    fn install_dir(&self, base: &Path) -> PathBuf {
        base.join(self.slug).join(self.version)
    }

    /// インストールしてあれば、その実行ファイル。
    pub fn installed(&self, base: &Path) -> Option<PathBuf> {
        let executable = self.install_dir(base).join(self.executable);
        executable.is_file().then_some(executable)
    }
}

/// `artifact` をダウンロードして `base` の下にインストールし、実行ファイルのパスを返す。
/// 時間がかかるので、バックグラウンドで呼ぶ。
pub fn install(artifact: &Artifact, base: &Path) -> Result<PathBuf> {
    // 同じアプリの別のウィンドウも同時にインストールしうるので、呼び出しごとに名前を変える。
    static STAGING: AtomicUsize = AtomicUsize::new(0);
    if let Some(executable) = artifact.installed(base) {
        return Ok(executable);
    }
    let parent = base.join(artifact.slug);
    fs::create_dir_all(&parent).with_context(|| format!("{} を作れません", parent.display()))?;
    // 途中で失敗しても、インストール先に壊れたものが残らないよう、隣で作ってから置き換える。
    let staging = parent.join(format!(
        ".{}-{}-{}",
        artifact.version,
        std::process::id(),
        STAGING.fetch_add(1, Ordering::Relaxed)
    ));
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    fs::create_dir(&staging)?;
    let result = download_and_unpack(artifact, &staging);
    let finished = result.and_then(|()| {
        let target = artifact.install_dir(base);
        match fs::rename(&staging, &target) {
            Ok(()) => Ok(target.join(artifact.executable)),
            // ほかのウィンドウが先にインストールした。
            Err(_) if artifact.installed(base).is_some() => Ok(target.join(artifact.executable)),
            Err(error) => Err(error.into()),
        }
    });
    if staging.exists() {
        fs::remove_dir_all(&staging).ok();
    }
    finished
}

fn download_and_unpack(artifact: &Artifact, staging: &Path) -> Result<()> {
    let download = staging.join("download");
    fetch(artifact.url, &download)?;
    verify(&download, &artifact.digest)?;
    unpack(&download, &artifact.format, artifact.executable, staging)?;
    fs::remove_file(&download)?;
    let executable = staging.join(artifact.executable);
    if !executable.is_file() {
        bail!("展開したファイルに {} がありません", artifact.executable);
    }
    make_executable(&executable)
}

/// `url`（https のみ）を `to` に保存する。
fn fetch(url: &str, to: &Path) -> Result<()> {
    let output = Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location"])
        // リダイレクトの先も https に限る。
        .args(["--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"])
        .args(["--max-filesize", "200000000", "--max-time", "600"])
        .arg("--output")
        .arg(to)
        .arg("--")
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .context("curl を実行できません")?;
    if !output.status.success() {
        bail!(
            "ダウンロードできません: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// `file` のハッシュが `digest` と一致するかを確かめる。
fn verify(file: &Path, digest: &Digest) -> Result<()> {
    let (actual, expected) = match digest {
        Digest::Sha256(expected) => (hash_file::<Sha256>(file)?, *expected),
        Digest::Sha512(expected) => (hash_file::<Sha512>(file)?, *expected),
    };
    if !actual.eq_ignore_ascii_case(expected) {
        bail!("ダウンロードしたファイルのハッシュが一致しません（改ざんか破損のおそれがあります）");
    }
    Ok(())
}

fn hash_file<D: sha2::Digest>(file: &Path) -> io::Result<String> {
    let mut hasher = D::new();
    let mut file = fs::File::open(file)?;
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let mut hex = String::with_capacity(128);
    for byte in hasher.finalize() {
        write!(hex, "{byte:02x}").expect("String への書き込みは失敗しない");
    }
    Ok(hex)
}

fn unpack(download: &Path, format: &Format, executable: &str, staging: &Path) -> Result<()> {
    match format {
        Format::Gzip => {
            let output = fs::File::create(staging.join(executable))?;
            let status = Command::new("gunzip")
                .arg("--stdout")
                .arg("--")
                .arg(download)
                .stdin(Stdio::null())
                .stdout(output)
                .status()
                .context("gunzip を実行できません")?;
            if !status.success() {
                bail!("展開できません（gunzip）");
            }
        }
        Format::TarGz => {
            let output = Command::new("tar")
                .arg("-xzf")
                .arg(download)
                .arg("-C")
                .arg(staging)
                .stdin(Stdio::null())
                .output()
                .context("tar を実行できません")?;
            if !output.status.success() {
                bail!(
                    "展開できません（tar）: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                );
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;

    use super::{Digest, Format, artifact, hash_file, install, unpack, verify};
    use crate::lsp::servers::ServerKind;

    #[test]
    fn every_supported_platform_has_pinned_artifacts() {
        if !matches!(
            (std::env::consts::OS, std::env::consts::ARCH),
            ("macos" | "linux", "aarch64" | "x86_64")
        ) {
            return;
        }
        for kind in [ServerKind::RustAnalyzer, ServerKind::TypeScript] {
            let artifact = artifact(kind).unwrap();
            assert!(artifact.url.starts_with("https://"));
            let (hex, length) = match artifact.digest {
                Digest::Sha256(hex) => (hex, 64),
                Digest::Sha512(hex) => (hex, 128),
            };
            assert_eq!(hex.len(), length);
            assert!(hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
        }
    }

    #[test]
    fn verify_accepts_the_right_hash_and_rejects_others() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, "abc").unwrap();
        // "abc" の SHA-256。
        let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(hash_file::<sha2::Sha256>(&file).unwrap(), sha256);
        assert!(verify(&file, &Digest::Sha256(sha256)).is_ok());
        assert!(
            verify(
                &file,
                &Digest::Sha256("0000000000000000000000000000000000000000000000000000000000000000")
            )
            .is_err()
        );
    }

    #[test]
    fn unpacks_gzip_and_tar_gz() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("server");
        fs::write(&source, "#!/bin/sh\n").unwrap();
        assert!(
            Command::new("gzip")
                .arg("-k")
                .arg(&source)
                .status()
                .unwrap()
                .success()
        );
        let gz_staging = dir.path().join("gz");
        fs::create_dir(&gz_staging).unwrap();
        unpack(
            &source.with_extension("gz"),
            &Format::Gzip,
            "server",
            &gz_staging,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(gz_staging.join("server")).unwrap(),
            "#!/bin/sh\n"
        );

        let package = dir.path().join("package/lib");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("tsc"), "bin").unwrap();
        let tarball = dir.path().join("p.tgz");
        assert!(
            Command::new("tar")
                .arg("-czf")
                .arg(&tarball)
                .arg("-C")
                .arg(dir.path())
                .arg("package")
                .status()
                .unwrap()
                .success()
        );
        let tar_staging = dir.path().join("tar");
        fs::create_dir(&tar_staging).unwrap();
        unpack(&tarball, &Format::TarGz, "package/lib/tsc", &tar_staging).unwrap();
        assert_eq!(
            fs::read_to_string(tar_staging.join("package/lib/tsc")).unwrap(),
            "bin"
        );
    }

    /// ネットワークから実際にダウンロードする。`cargo test -- --ignored` で実行する。
    #[test]
    #[ignore = "ネットワークを使う"]
    fn installs_the_pinned_servers_from_the_network() {
        let dir = tempfile::tempdir().unwrap();
        for kind in [ServerKind::TypeScript, ServerKind::RustAnalyzer] {
            let artifact = artifact(kind).unwrap();
            let executable = install(artifact, dir.path()).unwrap();
            assert_eq!(artifact.installed(dir.path()), Some(executable.clone()));
            let output = Command::new(&executable).arg("--version").output().unwrap();
            assert!(output.status.success(), "{kind:?}");
        }
    }
}
