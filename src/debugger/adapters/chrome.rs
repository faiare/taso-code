//! ブラウザの JavaScript・TypeScript（Chrome。`js-debug` を使う）。

use std::fs;
use std::net::{Ipv4Addr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::node::JS_DEBUG;
use super::{Field, Input, Language, Setup, Suggestion, Text, argument};
use crate::app_data;
use crate::child_process::ProcessGroup;
use crate::debugger::process::Transport;
use crate::debugger::session::{Plan, StartRequest};
use crate::docker_paths::normalize;
use crate::localization::{tr, tr_format};
use crate::lsp::download::Artifact;
use crate::run_configurations::detection::{Candidate, Place};

pub struct Chrome;

/// Chrome の `--remote-debugging-port` によく使われるポート。
const DEBUGGING_PORT: u16 = 9222;

/// 前のデバッグで開いた Chrome が閉じ終わるのを待つ時間。
const CLOSE_TIMEOUT: Duration = Duration::from_secs(3);

const WEB_ROOT: Field = Field {
    key: "web-root",
    label: || {
        tr!(
            "URL のルートに当たるディレクトリ",
            "Directory served at the URL root",
            "URL 루트에 해당하는 디렉터리"
        )
    },
    hint: Some(|| {
        tr!(
            "Vite なら index.html のあるディレクトリ。空なら作業ディレクトリ。",
            "For Vite, the directory with index.html. The working directory if empty.",
            "Vite라면 index.html이 있는 디렉터리. 비워 두면 작업 디렉터리."
        )
    }),
    placeholder: || ".",
    input: Input::Line,
    when: None,
};

static FIELDS: &[Field] = &[
    Field {
        key: "mode",
        label: || tr!("始め方", "Start", "시작 방법"),
        hint: None,
        placeholder: || "",
        input: Input::Choice(&[
            ("launch", || {
                tr!(
                    "Chrome で URL を開く",
                    "Open a URL in Chrome",
                    "Chrome에서 URL 열기"
                )
            }),
            ("attach", || {
                tr!(
                    "動いている Chrome につなぐ",
                    "Attach to a running Chrome",
                    "실행 중인 Chrome에 연결"
                )
            }),
        ]),
        when: None,
    },
    Field {
        key: "url",
        label: || "URL",
        hint: Some(|| {
            tr!(
                "開発サーバーは、先に動かしておきます。Chrome は、普段と別のプロファイルで開きます。",
                "Start the development server first. Chrome opens with a profile separate from your usual one.",
                "개발 서버를 먼저 실행해 두세요. Chrome은 평소와 다른 프로필로 열립니다."
            )
        }),
        placeholder: || "http://localhost:5173",
        input: Input::Line,
        when: Some(("mode", &["launch"])),
    },
    Field {
        key: "port",
        label: || tr!("ポート", "Port", "포트"),
        hint: Some(|| {
            tr!(
                "--remote-debugging-port と、普段と別の --user-data-dir を付けて開いた Chrome のポート。",
                "The port of a Chrome started with --remote-debugging-port and a separate --user-data-dir.",
                "--remote-debugging-port와 평소와 다른 --user-data-dir을 지정해 연 Chrome의 포트."
            )
        }),
        placeholder: || "9222",
        input: Input::Line,
        when: Some(("mode", &["attach"])),
    },
    WEB_ROOT,
];

impl Language for Chrome {
    fn id(&self) -> &'static str {
        "chrome"
    }

    fn name(&self) -> Text {
        || tr!("ブラウザ（Chrome）", "Browser (Chrome)", "브라우저(Chrome)")
    }

    fn file_types(&self) -> &'static [&'static str] {
        &["javascript", "typescript", "tsx", "vue"]
    }

    fn fields(&self) -> &'static [Field] {
        FIELDS
    }

    fn artifact(&self, _: &Setup) -> Option<&'static Artifact> {
        Some(&JS_DEBUG)
    }

    fn suggest(&self, place: &Place, commands: &[Candidate]) -> Vec<Suggestion> {
        // コマンドが見つかっていれば、読んでよい大きさの普通のファイルと分かっている。
        if !commands.iter().any(|command| command.is_in("package.json")) {
            return Vec::new();
        }
        let ports = fs::read_to_string(place.path.join("package.json")).map_or_else(
            |_| Vec::new(),
            |manifest| server_ports(&manifest, place.has("artisan")),
        );
        ports
            .into_iter()
            .map(|port| {
                let address = format!("localhost:{port}");
                let url = format!("http://{address}");
                let values = [("mode", "launch"), ("url", &*url)];
                Suggestion::new(place.named(&format!("Chrome {address}")), &values)
            })
            .collect()
    }

    fn prepare(&self, setup: &Setup) -> Result<Plan> {
        let root = normalize(
            &setup
                .directory
                .join(setup.value(WEB_ROOT.key).unwrap_or(".")),
        );
        if !root.is_dir() {
            let root = root.display();
            bail!(tr_format!(
                "URL のルートに当たるディレクトリがありません: {root}",
                "The directory served at the URL root doesn't exist: {root}",
                "URL 루트에 해당하는 디렉터리가 없습니다: {root}"
            ));
        }
        let mut arguments = json!({
            "type": "pwa-chrome",
            "name": "Chrome",
            "cwd": setup.directory,
            "webRoot": argument(&root)?,
            // 依存パッケージの中には、ステップで入らない。
            "skipFiles": ["**/node_modules/**"],
        });
        // js-debug は、始められないと、直し方を言わずに落ちる。分かるものは先に確かめる。
        let request = if setup.choice("mode", "launch") == "attach" {
            let port = setup.port(DEBUGGING_PORT)?;
            if TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err() {
                bail!(tr_format!(
                    "ポート {port} で待っている Chrome がありません。--remote-debugging-port={port} と --user-data-dir を付けて Chrome を開いてください。",
                    "No Chrome is listening on port {port}. Start Chrome with --remote-debugging-port={port} and --user-data-dir.",
                    "포트 {port}에서 대기 중인 Chrome이 없습니다. --remote-debugging-port={port}와 --user-data-dir을 지정해 Chrome을 여세요."
                ));
            }
            arguments["port"] = port.into();
            arguments["address"] = "127.0.0.1".into();
            StartRequest::Attach
        } else {
            let url = url(setup)?;
            let profile = profile(&setup.directory, url)?;
            wait_until_closed(&profile)?;
            arguments["url"] = url.into();
            arguments["runtimeExecutable"] = argument(&find_chrome()?)?.into();
            arguments["userDataDir"] = argument(&profile)?.into();
            arguments["env"] = setup.environment();
            StartRequest::Launch
        };
        arguments["request"] = Value::from(match request {
            StartRequest::Launch => "launch",
            StartRequest::Attach => "attach",
        });
        let server = argument(&setup.installed(JS_DEBUG.marker)?)?;
        Ok(Plan {
            // ポート 0 で、空いているものを選ばせる。
            adapter: setup.adapter(
                setup.program("node")?,
                vec![server, "0".into(), "127.0.0.1".into()],
                Transport::Tcp,
            ),
            adapter_id: "pwa-chrome".into(),
            request,
            arguments,
            passing_stops: &[],
        })
    }
}

fn url(setup: &Setup) -> Result<&str> {
    let url = setup.value("url").context(tr!(
        "URL を入れてください",
        "Enter a URL",
        "URL을 입력하세요"
    ))?;
    if !["http://", "https://"]
        .iter()
        .any(|scheme| url.starts_with(scheme))
    {
        bail!(tr!(
            "URL は http:// か https:// から書いてください",
            "The URL must start with http:// or https://",
            "URL은 http:// 또는 https://로 시작해야 합니다"
        ));
    }
    Ok(url)
}

fn find_chrome() -> Result<PathBuf> {
    let app = "Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
    [Some(PathBuf::from("/")), app_data::home_dir()]
        .into_iter()
        .flatten()
        .map(|base| base.join(app))
        .find(|path| path.is_file())
        .context(tr!(
            "Google Chrome が見つかりません。「アプリケーション」に入れてください。",
            "Google Chrome was not found. Install it in the Applications folder.",
            "Google Chrome을 찾을 수 없습니다. 응용 프로그램 폴더에 설치하세요."
        ))
}

/// デバッグで開く Chrome のプロファイル。
///
/// 開発中のページへのログインなどを次も使えるよう、同じ構成では同じものを使う。1 つの
/// プロファイルを 2 つの Chrome では開けないので、ほかの構成とは分ける。
fn profile(directory: &Path, url: &str) -> Result<PathBuf> {
    let base = app_data::default_dir().context(tr!(
        "Chrome のプロファイルの置き場所が決められません",
        "Couldn't determine where to keep the Chrome profile",
        "Chrome 프로필을 저장할 위치를 정할 수 없습니다"
    ))?;
    let digest = Sha256::digest(format!("{}\n{url}", argument(directory)?));
    let id = digest[..8]
        .iter()
        .fold(0_u64, |id, byte| (id << 8) | u64::from(*byte));
    Ok(base.join("debug-chrome").join(format!("{id:016x}")))
}

/// `profile` を開いている Chrome が閉じるのを、少しだけ待つ。
fn wait_until_closed(profile: &Path) -> Result<()> {
    let deadline = Instant::now() + CLOSE_TIMEOUT;
    while is_open(profile)? {
        if Instant::now() > deadline {
            bail!(tr!(
                "この URL のデバッグで開いた Chrome が、まだ動いています。閉じてから、もう一度始めてください。",
                "The Chrome opened to debug this URL is still running. Close it and start again.",
                "이 URL을 디버그하려고 연 Chrome이 아직 실행 중입니다. 닫은 다음 다시 시작하세요."
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

fn is_open(profile: &Path) -> Result<bool> {
    // Chrome が開いている間だけ置く、`<ホスト名>-<プロセスの番号>` へのリンク。
    let Ok(owner) = fs::read_link(profile.join("SingletonLock")) else {
        return Ok(false);
    };
    let owner = owner.to_string_lossy();
    let Some((_, pid)) = owner.rsplit_once('-') else {
        return Ok(false);
    };
    // 落ちた Chrome のリンクは残り、番号はほかのプロセスに使い回されるので、何かまで見る。
    let output =
        ProcessGroup::output(Command::new("/bin/ps").args(["-ww", "-o", "command=", "-p", pid]))?;
    Ok(String::from_utf8_lossy(&output.stdout).contains(argument(profile)?.as_str()))
}

/// `package.json` のスクリプトが動かす、開発サーバーのポート。
fn server_ports(manifest: &str, has_artisan: bool) -> Vec<u16> {
    let manifest: Value = serde_json::from_str(manifest).unwrap_or_default();
    let mut ports = Vec::new();
    for script in manifest["scripts"].as_object().into_iter().flatten() {
        let commands = script.1.as_str().unwrap_or_default().split(['&', '|', ';']);
        for port in commands.filter_map(server_port) {
            // Laravel では、Vite はスクリプトだけを配り、ページは `artisan serve` が出す。
            let port = if has_artisan { 8000 } else { port };
            if !ports.contains(&port) {
                ports.push(port);
            }
        }
    }
    ports
}

/// 1 つのコマンドが開発サーバーなら、そのポート。
fn server_port(command: &str) -> Option<u16> {
    let mut words = command
        .split_whitespace()
        .skip_while(|word| word.contains('=') || matches!(*word, "cross-env" | "npx" | "bunx"));
    let tool = words.next()?;
    let args: Vec<&str> = words.collect();
    let action = args.first().filter(|word| !word.starts_with('-'));
    let default = match (tool, action.copied()) {
        ("vite", None | Some("dev" | "serve")) | ("react-router", Some("dev")) => 5173,
        ("vite", Some("preview")) => 4173,
        ("next" | "nuxt" | "nuxi", Some("dev")) | ("react-scripts", Some("start")) => 3000,
        ("astro", Some("dev")) => 4321,
        ("ng", Some("serve")) => 4200,
        ("vue-cli-service" | "webpack", Some("serve")) | ("webpack-dev-server", None) => 8080,
        _ => return None,
    };
    let given = args.iter().enumerate().find_map(|(ix, word)| {
        if matches!(*word, "--port" | "-p") {
            return args.get(ix + 1).copied();
        }
        word.strip_prefix("--port=")
    });
    given.map_or(Some(default), |port| port.parse().ok())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::{Chrome, is_open, profile, server_ports};
    use crate::debugger::adapters::{Language as _, Setup};

    #[test]
    fn development_servers_are_found_in_the_scripts() {
        for (script, ports) in [
            ("vite", &[5173][..]),
            ("vite --host --port 3001", &[3001]),
            ("tsc -b && vite build", &[]),
            ("vite build --watch", &[]),
            ("vite preview", &[4173]),
            ("NODE_ENV=development npx next dev -p 4000", &[4000]),
            ("cross-env A=1 nuxt dev", &[3000]),
            ("ng serve --port=4300 & vite", &[4300, 5173]),
            ("vite --port $PORT", &[]),
            ("eslint .", &[]),
        ] {
            let manifest = serde_json::json!({"scripts": {"x": script, "y": script}}).to_string();
            assert_eq!(server_ports(&manifest, false), ports, "{script}");
        }
        assert_eq!(server_ports(r#"{"scripts":{"dev":"vite"}}"#, true), [8000]);
        assert_eq!(server_ports("[", false), [0; 0]);
    }

    #[test]
    fn mistakes_in_the_fields_are_explained() {
        let temp = tempfile::tempdir().unwrap();
        let fails = |values: &[(&str, &str)], expected: &str| {
            let setup = Setup {
                directory: temp.path().into(),
                environment: Vec::new(),
                values: values
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                    .collect(),
                search_path: Vec::new(),
                installed: None,
            };
            let error = Chrome.prepare(&setup).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        };
        fails(&[], "URL を入れてください");
        fails(&[("url", "localhost:5173")], "http://");
        fails(&[("web-root", "missing")], "missing");
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .unwrap()
            .port()
            .to_string();
        let port = [("mode", "attach"), ("port", &*closed)];
        fails(&port, &format!("--remote-debugging-port={closed}"));
    }

    #[test]
    fn each_page_has_its_own_profile() {
        let of = |directory: &str, url| profile(directory.as_ref(), url).unwrap();
        assert_eq!(of("/p", "http://a"), of("/p", "http://a"));
        assert_ne!(of("/p", "http://a"), of("/p", "http://b"));
        assert_ne!(of("/p", "http://a"), of("/q", "http://a"));
    }

    /// 落ちた Chrome の残したリンクの番号が、ほかのプロセスのものになっていても、始められる。
    #[test]
    fn a_stale_lock_does_not_count_as_open() {
        let temp = tempfile::tempdir().unwrap();
        assert!(!is_open(temp.path()).unwrap());
        let owner = format!("some-host-{}", std::process::id());
        symlink(owner, temp.path().join("SingletonLock")).unwrap();
        assert!(!is_open(temp.path()).unwrap());
    }
}
