//! 利用者の `curl` でのダウンロードと、ハッシュの計算。言語サーバーなどと、アプリのアップデートが使う。

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read as _};
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, bail};

use crate::child_process::ProcessGroup;
use crate::localization::{tr, tr_format};

/// `url`（https のみ）を `to` に保存する。取得した割合（%）が変わるたびに `report` を呼ぶ。
pub fn fetch(url: &str, to: &Path, report: impl FnMut(u8)) -> Result<()> {
    let mut group = ProcessGroup::new()?;
    let mut command = Command::new("curl");
    command
        .args(["--fail", "--progress-bar", "--show-error", "--location"])
        // リダイレクトの先も https に限る。
        .args(["--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"])
        .args(["--max-filesize", "200000000", "--max-time", "600"])
        .arg("--output")
        .arg(to)
        .arg("--")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let curl = group.spawn(&mut command).context(tr!(
        "curl を実行できません",
        "Couldn't run curl",
        "curl을 실행할 수 없습니다"
    ))?;
    let stderr = curl.stderr.take().expect("stderr is piped");
    let error = read_curl_output(stderr, report);
    let status = curl.wait().context(tr!(
        "curl を実行できません",
        "Couldn't run curl",
        "curl을 실행할 수 없습니다"
    ))?;
    if !status.success() {
        let error = error?;
        bail!(tr_format!(
            "ダウンロードできません: {error}",
            "Couldn't download the file: {error}",
            "파일을 다운로드할 수 없습니다: {error}"
        ));
    }
    Ok(())
}

/// curl の標準エラー出力を最後まで読む。進み具合（`--progress-bar` の行）の割合が変わるたびに
/// `report` を呼び、残りのエラーの文を返す。
fn read_curl_output(output: impl io::Read, mut report: impl FnMut(u8)) -> io::Result<String> {
    let mut line = Vec::new();
    let mut error = String::new();
    let mut reported = None;
    let mut finish_line = |line: &mut Vec<u8>| {
        let text = String::from_utf8_lossy(line);
        // エラーの文は、改行せずに進み具合の後に続くことがある。
        if let Some(start) = text.find("curl: ") {
            if !error.is_empty() {
                error.push('\n');
            }
            error.push_str(text[start..].trim_end());
        }
        line.clear();
    };
    for byte in io::BufReader::new(output).bytes() {
        match byte? {
            // 進み具合は、行の先頭に戻って書き直される。
            b'\r' | b'\n' => finish_line(&mut line),
            byte => {
                line.push(byte);
                if byte == b'%'
                    && let Some(percent) = progress_percent(&line)
                    && reported != Some(percent)
                {
                    reported = Some(percent);
                    report(percent);
                }
            }
        }
    }
    finish_line(&mut line);
    Ok(error)
}

/// curl の進み具合の行（`####    12.3%`）の割合。小数点以下は捨てる。
fn progress_percent(line: &[u8]) -> Option<u8> {
    let number = std::str::from_utf8(line)
        .ok()?
        .strip_suffix('%')?
        .trim_start_matches(['#', ' ']);
    // 小数点の文字はロケールで変わりうる。
    let (whole, _) = number.split_once(['.', ','])?;
    whole.parse().ok().filter(|percent| *percent <= 100)
}

/// `url`（https のみ）の応答を返す。大きなものには使わない。
pub fn fetch_text(url: &str) -> Result<String> {
    let output = ProcessGroup::output(
        Command::new("curl")
            .args(["--fail", "--silent", "--show-error", "--location"])
            .args(["--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"])
            .args(["--max-filesize", "4000000"])
            .args(["--connect-timeout", "10", "--max-time", "30"])
            .arg("--")
            .arg(url),
    )
    .context(tr!(
        "curl を実行できません",
        "Couldn't run curl",
        "curl을 실행할 수 없습니다"
    ))?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8(output.stdout)?)
}

/// `file` のハッシュを、16 進の小文字で返す。
pub fn hash_file<D: sha2::Digest>(file: &Path) -> io::Result<String> {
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
        write!(hex, "{byte:02x}").expect("writing to a String does not fail");
    }
    Ok(hex)
}

#[cfg(test)]
mod tests {
    use super::read_curl_output;

    /// curl の出力から読んだ、割合の並びとエラーの文。
    fn read(output: &str) -> (Vec<u8>, String) {
        let mut percents = Vec::new();
        let error = read_curl_output(output.as_bytes(), |percent| percents.push(percent)).unwrap();
        (percents, error)
    }

    #[test]
    fn reports_each_percentage_of_the_curl_progress_bar_once() {
        let output = "#=#=#          \r               \r\r#      4.3%\r##     4.8%\r\
                      ######   34,3%\r############ 100.0%\n";
        assert_eq!(read(output), (vec![4, 34, 100], String::new()));
    }

    #[test]
    fn keeps_the_curl_error_that_follows_the_progress_on_the_same_line() {
        let output = "\r#    1.7%\r###    7.6%curl: (28) Operation timed out at 50.0%\n\n";
        assert_eq!(
            read(output),
            (
                vec![1, 7],
                "curl: (28) Operation timed out at 50.0%".to_owned()
            )
        );
        let output = "#=#=#      \rcurl: (22) The requested URL returned error: 404\n";
        assert_eq!(
            read(output),
            (
                Vec::new(),
                "curl: (22) The requested URL returned error: 404".to_owned()
            )
        );
    }
}
