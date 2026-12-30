//! `gh api` の呼び出し。利用者の `gh` で、github.com だけに送る。
//!
//! `gh` は認証情報を更新することがあり、途中で止めると失われうる（SIGTERM でも後始末をしない）。
//! 終わるのを待ち、アプリが先に終わっても止めない（[`child_process::run_to_end`]）。自動では送り直さない（二重に投稿しないため）。

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;

use gpui_kit::{App, AppContext as _, Global, Task};
use serde_json::{Value, json};

use crate::app_data;
use crate::child_process::{self, Overdue};
use crate::localization::{tr, tr_format};
use crate::lsp::servers;
use crate::settings::Settings;
use crate::shutdown::{self, Shutdown};
use crate::trust::Trust;

/// `gh` が、ログインしていないときに返す終了コード。
const NOT_AUTHENTICATED: i32 = 4;

/// 1 件の問い合わせ。
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// GraphQL の問い合わせか変更。値は、文に埋め込まず必ず `variables` で渡す。
    GraphQl {
        query: &'static str,
        variables: Value,
    },
    /// REST の `path`（`repos/…`）を読む。
    Get { path: String },
}

/// 失敗した理由。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    NotInstalled,
    NotAuthenticated,
    /// 権限か、トークンのスコープが足りない。
    Forbidden(String),
    /// リポジトリなどがないか、見る権限がない（GitHub は区別しない）。
    NotFound(String),
    RateLimited,
    /// プロジェクトの信頼が取り消されたので、送らなかった。
    Revoked,
    /// 通信の失敗など。変更を送ったときは、届いたかどうかが分からない。
    Other(String),
}

impl Failure {
    /// 応答が、思っていた形でない。
    pub fn unreadable() -> Self {
        Self::Other(
            tr!(
                "GitHub の応答を読めません",
                "Couldn't read the response from GitHub",
                "GitHub의 응답을 읽을 수 없습니다"
            )
            .to_owned(),
        )
    }

    pub fn text(&self) -> String {
        match self {
            Self::NotInstalled => tr!(
                "GitHub CLI（gh）が見つかりません",
                "GitHub CLI (gh) was not found",
                "GitHub CLI(gh)를 찾을 수 없습니다"
            )
            .to_owned(),
            Self::NotAuthenticated => tr!(
                "GitHub CLI（gh）が GitHub にログインしていません",
                "GitHub CLI (gh) is not logged in to GitHub",
                "GitHub CLI(gh)가 GitHub에 로그인되어 있지 않습니다"
            )
            .to_owned(),
            Self::RateLimited => tr!(
                "GitHub の利用回数の上限に達しました。しばらく待ってから読み直してください",
                "GitHub's rate limit was reached. Wait a while, then refresh",
                "GitHub 사용 한도에 도달했습니다. 잠시 후 새로 고치십시오"
            )
            .to_owned(),
            Self::Revoked => tr!(
                "プロジェクトの信頼を取り消したので、送りませんでした",
                "Not sent, because this project is no longer trusted",
                "프로젝트의 신뢰를 취소했으므로 보내지 않았습니다"
            )
            .to_owned(),
            Self::Forbidden(message) => tr_format!(
                "GitHub の権限が足りません: {message}",
                "You don't have permission on GitHub: {message}",
                "GitHub 권한이 부족합니다: {message}"
            ),
            Self::NotFound(message) => tr_format!(
                "GitHub で見つからないか、見る権限がありません: {message}",
                "Not found on GitHub, or you can't access it: {message}",
                "GitHub에서 찾을 수 없거나 볼 권한이 없습니다: {message}"
            ),
            Self::Other(message) => message.clone(),
        }
    }
}

pub type Result<T> = std::result::Result<T, Failure>;

/// 呼び出すときの環境。
pub struct Environment {
    /// `gh` を探すディレクトリ。
    pub search_path: Vec<PathBuf>,
    pub shutdown: Shutdown,
}

/// 問い合わせを送り、応答を返す。GraphQL なら `data` の中身。バックグラウンドで呼ぶ。
pub type Transport = Arc<dyn Fn(&Request, &Environment) -> Result<Value> + Send + Sync>;

struct Enabled(Transport);

impl Global for Enabled {}

/// 通信に使うものを決める。呼ばなければ、どこにも送らない（テストが利用者の `gh` を動かさないように）。
pub fn init(transport: Transport, cx: &mut App) {
    cx.set_global(Enabled(transport));
}

/// `request` をバックグラウンドで送る。通信はすべてここを通る。
///
/// `trust` は、送り始めたときのプロジェクトの信頼。取り消されていれば、何も起動せず
/// [`Failure::Revoked`] を返す。すでに動いている `gh` は、終わるのを待つ。
pub fn send(request: Request, trust: &Trust, cx: &App) -> Task<Result<Value>> {
    let Some(Enabled(transport)) = cx.try_global::<Enabled>() else {
        return Task::ready(Err(Failure::NotInstalled));
    };
    let transport = transport.clone();
    let mut search_path = Settings::tool_directories(cx);
    search_path.extend(servers::search_path(
        std::env::var_os("PATH").as_deref(),
        app_data::home_dir().as_deref(),
    ));
    let environment = Environment {
        search_path,
        shutdown: shutdown::of(cx),
    };
    let trust = trust.clone();
    cx.background_spawn(async move {
        // 順番を待つ間に取り消されることもあるので、起動する直前に確かめる。
        if !trust.is_valid() {
            return Err(Failure::Revoked);
        }
        transport(&request, &environment)
    })
}

/// 利用者の `gh` で通信する。
pub fn gh() -> Transport {
    Arc::new(|request, environment| {
        let program = servers::find_executable("gh", &environment.search_path)
            .ok_or(Failure::NotInstalled)?;
        let mut command = Command::new(program);
        let input = prepare(&mut command, request);
        if let Ok(path) = std::env::join_paths(&environment.search_path) {
            command.env("PATH", path);
        }
        let output = child_process::run_to_end(
            &mut command,
            input.as_deref().map(str::as_bytes),
            &environment.shutdown,
            Overdue::Leave,
        )
        .map_err(|error| {
            Failure::Other(tr_format!(
                "gh を実行できません: {error}",
                "Couldn't run gh: {error}",
                "gh를 실행할 수 없습니다: {error}"
            ))
        })?;
        read(request, &output)
    })
}

/// `request` を送る引数を付け、標準入力に渡すものを返す。中身は、ほかの利用者に見える引数に置かない。
fn prepare(command: &mut Command, request: &Request) -> Option<String> {
    command
        // リポジトリの中で動かすと、`gh` がその設定に従って `git` を呼びうる。
        .current_dir("/")
        .args(["api", "--hostname", "github.com"])
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        // 送る先と出力を、利用者の環境変数に左右させない。
        .env_remove("GH_REPO")
        .env_remove("GH_HOST")
        // 送った文が、エラーの文に出る。`gh` は `DEBUG` も見る。
        .env_remove("GH_DEBUG")
        .env_remove("DEBUG")
        // `gh` は Go で書かれていて、これが付いていると、通信の記録にトークンまで出る。
        .env_remove("GODEBUG")
        // どちらも、応答の JSON に色を付けうる。`CLICOLOR_FORCE` は `NO_COLOR` より優先される。
        .env_remove("CLICOLOR_FORCE")
        .env_remove("GH_FORCE_TTY")
        .stdin(Stdio::null());
    match request {
        Request::GraphQl { query, variables } => {
            command.args(["graphql", "--input", "-"]);
            Some(json!({ "query": query, "variables": variables }).to_string())
        }
        Request::Get { path } => {
            command.args(["--method", "GET", "--"]).arg(path);
            None
        }
    }
}

/// 失敗の種類は、`gh` の文でなく、終了コードと応答の JSON で見分ける。
fn read(request: &Request, output: &Output) -> Result<Value> {
    if output.status.code() == Some(NOT_AUTHENTICATED) {
        return Err(Failure::NotAuthenticated);
    }
    let body = serde_json::from_slice::<Value>(&output.stdout).ok();
    if let Some(failure) = body.as_ref().and_then(|body| rejected(request, body)) {
        return Err(failure);
    }
    match (output.status.success(), body) {
        (true, Some(mut body)) => Ok(match request {
            Request::GraphQl { .. } => body["data"].take(),
            Request::Get { .. } => body,
        }),
        (true, None) => Err(Failure::unreadable()),
        (false, _) => {
            let message = String::from_utf8_lossy(&output.stderr);
            let status = output.status;
            Err(Failure::Other(match message.trim() {
                "" => tr_format!(
                    "gh が失敗しました（{status}）",
                    "gh failed ({status})",
                    "gh가 실패했습니다({status})"
                ),
                message => message.to_owned(),
            }))
        }
    }
}

/// GitHub が断ったときの応答なら、その理由。
fn rejected(request: &Request, body: &Value) -> Option<Failure> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    if let (Request::GraphQl { .. }, Some(errors)) = (request, body["errors"].as_array())
        && let Some(first) = errors.first()
    {
        let messages: Vec<String> = errors.iter().map(|error| text(&error["message"])).collect();
        let message = messages.join("\n");
        return Some(match first["type"].as_str() {
            Some("NOT_FOUND") => Failure::NotFound(message),
            Some("FORBIDDEN" | "INSUFFICIENT_SCOPES") => Failure::Forbidden(message),
            Some("RATE_LIMITED" | "RATE_LIMIT") => Failure::RateLimited,
            _ => Failure::Other(message),
        });
    }
    let message = text(&body["message"]);
    match body["status"].as_str()? {
        "401" => Some(Failure::NotAuthenticated),
        // 回数の上限も 403 で届く。
        "429" => Some(Failure::RateLimited),
        "403" if message.to_ascii_lowercase().contains("rate limit") => Some(Failure::RateLimited),
        "403" => Some(Failure::Forbidden(message)),
        "404" => Some(Failure::NotFound(message)),
        status if status.starts_with(['4', '5']) => Some(Failure::Other(message)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use gpui_kit::TestAppContext;
    use serde_json::{Value, json};

    use super::{Environment, Failure, Request, Result, gh, init, prepare, send};
    use crate::child_process::tests::wait_for;
    use crate::shutdown::Shutdown;
    use crate::trust::TrustStore;

    #[gpui_kit::test]
    async fn nothing_is_started_once_trust_is_revoked(cx: &mut TestAppContext) {
        let count = Arc::<AtomicUsize>::default();
        let started = count.clone();
        let (one, two) = (Path::new("/one"), Path::new("/two"));
        cx.update(|cx| {
            crate::settings::Settings::init_with_file(None, cx);
            TrustStore::init_trusting(one, cx);
            TrustStore::trust(two.into(), cx);
            init(
                Arc::new(move |_, _| {
                    started.fetch_add(1, Ordering::SeqCst);
                    Ok(Value::Null)
                }),
                cx,
            );
        });
        // 頼んだ後、動き出す前に取り消す。
        let (waiting, other, again) = cx.update(|cx| {
            let first = TrustStore::current(one, cx);
            let waiting = send(query(), &first, cx);
            TrustStore::revoke(one, cx);
            TrustStore::trust(one.into(), cx);
            (
                waiting,
                send(query(), &TrustStore::current(two, cx), cx),
                send(query(), &TrustStore::current(one, cx), cx),
            )
        });

        assert_eq!(waiting.await, Err(Failure::Revoked));
        // ほかのプロジェクトと、信頼し直した後のものは、止めない。
        assert_eq!(other.await, Ok(Value::Null));
        assert_eq!(again.await, Ok(Value::Null));
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    fn query() -> Request {
        Request::GraphQl {
            query: "query($name: String!) { viewer { login } }",
            variables: json!({ "name": "秘密 \"引用\"" }),
        }
    }

    /// `script` を `gh` として動かす。
    fn run(script: &str, request: &Request) -> (Result<Value>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("gh");
        let here = dir.path().display();
        fs::write(&program, format!("#!/bin/sh\nhere='{here}'\n{script}\n")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let environment = Environment {
            search_path: vec![dir.path().to_path_buf(), "/bin".into(), "/usr/bin".into()],
            shutdown: Shutdown::default(),
        };
        let result = gh()(request, &environment);
        assert!(environment.shutdown.is_idle());
        (result, dir)
    }

    #[test]
    fn a_query_is_sent_on_the_standard_input_from_outside_the_project() {
        let (result, dir) = run(
            r#"cat > "$here/input"; echo "$@" > "$here/args"; pwd > "$here/cwd"
               echo '{"data":{"viewer":{"login":"me"}}}'"#,
            &query(),
        );

        assert_eq!(result, Ok(json!({ "viewer": { "login": "me" } })));
        let read = |name: &str| fs::read_to_string(dir.path().join(name)).unwrap();
        let input: Value = serde_json::from_str(&read("input")).unwrap();
        assert_eq!(input["variables"]["name"], "秘密 \"引用\"");
        assert_eq!(
            read("args").trim(),
            "api --hostname github.com graphql --input -"
        );
        assert_eq!(read("cwd").trim(), "/");
    }

    #[test]
    fn a_request_in_progress_is_not_cut_off_when_the_app_quits() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("gh");
        let started = dir.path().join("started");
        let script = format!(
            "#!/bin/sh\necho > '{}'\nsleep 2\necho '{{\"data\":1}}'\n",
            started.display()
        );
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let shutdown = Shutdown::default();
        let environment = Environment {
            search_path: vec![dir.path().to_path_buf(), "/bin".into(), "/usr/bin".into()],
            shutdown: shutdown.clone(),
        };
        let worker = std::thread::spawn(move || gh()(&query(), &environment));
        wait_for("gh の起動", || started.exists().then_some(()));

        shutdown.finish();

        assert!(!worker.is_finished(), "終了を待つ上限より長くかかる");
        assert_eq!(worker.join().unwrap(), Ok(json!(1)));
    }

    #[test]
    fn debug_and_colored_output_are_never_asked_for() {
        let mut command = Command::new("gh");
        prepare(&mut command, &query());
        for name in ["GH_DEBUG", "DEBUG", "GODEBUG", "CLICOLOR_FORCE"] {
            assert!(
                command
                    .get_envs()
                    .any(|(key, value)| key == name && value.is_none()),
                "{name}"
            );
        }
    }

    #[test]
    fn failures_are_told_apart_by_the_exit_code_and_the_response() {
        let graphql = |kind: &str| {
            format!(
                r#"echo '{{"data":null,"errors":[{{"type":"{kind}","message":"m"}}]}}'; exit 1"#
            )
        };
        let rest = |status: &str, message: &str| {
            format!(r#"echo '{{"message":"{message}","status":"{status}"}}'; exit 1"#)
        };
        for (script, failure) in [
            ("exit 4".to_owned(), Failure::NotAuthenticated),
            (rest("401", "Bad credentials"), Failure::NotAuthenticated),
            (graphql("NOT_FOUND"), Failure::NotFound("m".into())),
            (
                graphql("INSUFFICIENT_SCOPES"),
                Failure::Forbidden("m".into()),
            ),
            (graphql("RATE_LIMITED"), Failure::RateLimited),
            (rest("403", "API rate limit exceeded"), Failure::RateLimited),
            (rest("403", "m"), Failure::Forbidden("m".into())),
            (
                "echo broken >&2; exit 1".to_owned(),
                Failure::Other("broken".into()),
            ),
        ] {
            assert_eq!(run(&script, &query()).0, Err(failure), "{script}");
        }
    }

    #[test]
    fn without_gh_nothing_is_sent() {
        let environment = Environment {
            search_path: Vec::new(),
            shutdown: Shutdown::default(),
        };
        assert_eq!(gh()(&query(), &environment), Err(Failure::NotInstalled));
    }
}
