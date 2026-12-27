//! リモートのスキーマを、利用者の `curl` で取る。
//!
//! 送り先もヘッダーもプロジェクトの設定に書かれたものなので、利用者が確かめたときだけ呼ぶ。
//! リダイレクトには従わない（確かめていない相手に、ヘッダーを送らないように）。

use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use super::config::{Endpoint, Method};
use super::template::{Lookup, expand};
use crate::child_process::ProcessGroup;
use crate::external_files::MAX_BYTES;
use crate::localization::{tr, tr_format};

/// 応答を待つ秒数。大きなスキーマは、組み立てるのに時間がかかる。
const TIMEOUT: usize = 60;
/// サーバーの返した誤りの文の、見せる長さの上限。
const MAX_MESSAGE: usize = 200;

/// イントロスペクションのクエリ。古いサーバーも答えられるよう、新しい項目（`specifiedByURL` など）は
/// 尋ねない。
const QUERY: &str = "query IntrospectionQuery { __schema { \
queryType { name } mutationType { name } subscriptionType { name } \
types { ...FullType } \
directives { name description locations args { ...InputValue } } } } \
fragment FullType on __Type { kind name description \
fields(includeDeprecated: true) { name description args { ...InputValue } type { ...TypeRef } \
isDeprecated deprecationReason } \
inputFields { ...InputValue } interfaces { ...TypeRef } \
enumValues(includeDeprecated: true) { name description isDeprecated deprecationReason } \
possibleTypes { ...TypeRef } } \
fragment InputValue on __InputValue { name description type { ...TypeRef } defaultValue } \
fragment TypeRef on __Type { kind name ofType { kind name ofType { kind name ofType { kind name \
ofType { kind name ofType { kind name ofType { kind name ofType { kind name } } } } } } } }";

/// 環境変数を値にした、送る内容。値にはトークンもありうるので、表示も記録もしない。
pub struct Request {
    url: String,
    headers: Vec<(String, String)>,
    method: Method,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FetchError {
    /// 値のない環境変数。
    Variable(String),
    Url,
    Header(String),
    /// `curl` を動かせないか、つながらない。
    Connection(String),
    Redirect,
    Status(u16),
    /// サーバーの返した、GraphQL の誤り。
    Server(String),
    NotSchema,
    TooLarge,
}

impl FetchError {
    /// 利用者に見せる理由。
    pub fn message(&self) -> String {
        match self {
            Self::Variable(name) => tr_format!(
                "環境変数 {name} の値がありません",
                "The environment variable {name} has no value",
                "환경 변수 {name}의 값이 없습니다"
            ),
            Self::Url => tr!(
                "http か https の URL ではないか、使えない書き方（ユーザー名やパスワードなど）を含んでいます",
                "It isn't an http or https URL, or it contains parts that can't be used, such as \
                 a user name or password",
                "http 또는 https URL이 아니거나 사용할 수 없는 부분(사용자 이름, 비밀번호 등)이 \
                 포함되어 있습니다"
            )
            .to_owned(),
            Self::Header(name) => tr_format!(
                "ヘッダー「{name}」に、送れない文字があります",
                "The header “{name}” contains characters that can't be sent",
                "헤더 ‘{name}’에 보낼 수 없는 문자가 있습니다"
            ),
            Self::Connection(reason) => reason.clone(),
            Self::Redirect => tr!(
                "ほかの URL に転送されました。転送先を確かめて、設定の URL を直してください",
                "The server redirected to another URL. Check it and update the URL in the \
                 configuration",
                "다른 URL로 리디렉션되었습니다. 확인한 후 설정의 URL을 수정하세요"
            )
            .to_owned(),
            Self::Status(401 | 403) => tr!(
                "認証が必要か、許可されていません。設定のヘッダーを確かめてください",
                "Authentication is required or access is denied. Check the headers in the \
                 configuration",
                "인증이 필요하거나 허용되지 않았습니다. 설정의 헤더를 확인하세요"
            )
            .to_owned(),
            Self::Status(status) => tr_format!(
                "サーバーが HTTP {status} を返しました",
                "The server returned HTTP {status}",
                "서버가 HTTP {status}을(를) 반환했습니다"
            ),
            Self::Server(message) => tr_format!(
                "サーバーが誤りを返しました: {message}",
                "The server returned an error: {message}",
                "서버가 오류를 반환했습니다: {message}"
            ),
            Self::NotSchema => tr!(
                "応答が GraphQL のスキーマではありません",
                "The response is not a GraphQL schema",
                "응답이 GraphQL 스키마가 아닙니다"
            )
            .to_owned(),
            Self::TooLarge => {
                let limit = MAX_BYTES / 1024 / 1024;
                tr_format!(
                    "スキーマが {limit} MB を超えています",
                    "The schema is over {limit} MB",
                    "스키마가 {limit} MB를 넘습니다"
                )
            }
        }
    }
}

/// `url` のホスト（ポートも含む）。使えない URL なら `None`。
///
/// ユーザー名を含むもの（`https://github.com@example.com`）と、ASCII でない文字を含むもの
/// （見た目の似た字や、並びを逆にする文字）は、送り先を見誤りやすいので断る。
pub fn host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    let is_plain = |ch: char| ch.is_ascii_graphic() && ch != '\\';
    (!host.is_empty() && !host.contains('@') && url.chars().all(is_plain)).then_some(host)
}

/// 暗号化されずに、ほかのコンピューターに送られるか。
pub fn is_exposed(url: &str) -> bool {
    let Some(host) = url.strip_prefix("http://").and_then(|_| host(url)) else {
        return false;
    };
    let name = match host.strip_prefix('[') {
        Some(address) => address.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    let is_loopback = name
        .parse::<std::net::IpAddr>()
        .is_ok_and(|address| address.is_loopback());
    !(is_loopback || name == "localhost" || name.ends_with(".localhost"))
}

impl Request {
    pub fn new(endpoint: &Endpoint, lookup: Lookup) -> Result<Self, FetchError> {
        let expand = |text: &str| expand(text, lookup).map_err(FetchError::Variable);
        let url = expand(&endpoint.url)?;
        if host(&url).is_none() {
            return Err(FetchError::Url);
        }
        let mut headers = Vec::new();
        for (name, value) in &endpoint.headers {
            let value = expand(value)?;
            // `curl` は、`@` で始まるヘッダーをファイルの名前とみなして、その中身を送る。
            let is_token = |ch: char| ch.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(ch);
            let is_sendable = !name.is_empty() && name.chars().all(is_token);
            if !is_sendable || value.chars().any(char::is_control) {
                return Err(FetchError::Header(name.clone()));
            }
            headers.push((name.clone(), value));
        }
        Ok(Self {
            url,
            headers,
            method: endpoint.method,
        })
    }

    /// `curl` の設定の形で書いたもの。
    fn config(&self) -> String {
        let mut config = format!(
            "url = {}\nproto = \"=http,https\"\ntlsv1.2\nsilent\nshow-error\ncompressed\ngloboff\n\
             connect-timeout = 10\nmax-time = {TIMEOUT}\nmax-filesize = {MAX_BYTES}\n\
             write-out = \"%{{stderr}}\\n%{{http_code}}\"\n",
            quoted(&self.url),
        );
        let has = |wanted: &str| {
            let mut names = self.headers.iter().map(|(name, _)| name);
            names.any(|name| name.eq_ignore_ascii_case(wanted))
        };
        let mut header = |name: &str, value: &str| {
            // 値のないものは、`curl` では `;` で書く。
            let line = if value.trim().is_empty() {
                format!("{name};")
            } else {
                format!("{name}: {value}")
            };
            let _ = writeln!(config, "header = {}", quoted(&line));
        };
        for (name, value) in &self.headers {
            header(name, value);
        }
        if !has("accept") {
            let accepted = match self.method {
                Method::Post | Method::Get => {
                    "application/graphql-response+json, application/json;q=0.9"
                }
                Method::File { .. } => "*/*",
            };
            header("Accept", accepted);
        }
        let body = json!({"operationName": "IntrospectionQuery", "query": QUERY});
        match self.method {
            Method::Post => {
                if !has("content-type") {
                    header("Content-Type", "application/json");
                }
                let _ = writeln!(config, "data-raw = {}", quoted(&body.to_string()));
            }
            Method::Get => {
                let query = quoted(&format!("query={QUERY}"));
                let _ = writeln!(config, "get\ndata-urlencode = {query}");
            }
            Method::File { .. } => {}
        }
        config
    }

    /// 送って、置くスキーマの中身を返す。バックグラウンドで呼ぶ。
    pub fn send(&self) -> Result<Vec<u8>, FetchError> {
        let (status, body) = self
            .run()
            .map_err(|error| FetchError::Connection(error.to_string()))??;
        let schema = match self.method {
            Method::File { json: false } => sdl(&body),
            Method::Post | Method::Get | Method::File { json: true } => introspection(&body),
        };
        match status {
            200..=299 => schema,
            300..=399 => Err(FetchError::Redirect),
            // 誤りの理由は、400 などの応答にも書かれる。
            _ => match schema {
                Err(error @ FetchError::Server(_)) => Err(error),
                _ => Err(FetchError::Status(status)),
            },
        }
    }

    /// 応答の状態と中身。
    fn run(&self) -> anyhow::Result<Result<(u16, Vec<u8>), FetchError>> {
        let mut group = ProcessGroup::new()?;
        let mut command = Command::new("curl");
        command
            // 利用者の `~/.curlrc`（認証情報を足せる）を読まない。必ず最初に置く。
            .arg("--disable")
            // トークンがほかの利用者に見えないよう、引数でなく標準入力で渡す。
            .args(["--config", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let curl = group.spawn(&mut command)?;
        let (stdin, stdout, stderr) = (curl.stdin.take(), curl.stdout.take(), curl.stderr.take());
        let (Some(mut stdin), Some(stdout), Some(mut stderr)) = (stdin, stdout, stderr) else {
            anyhow::bail!("curl is not piped");
        };
        stdin.write_all(self.config().as_bytes())?;
        drop(stdin);
        let mut body = Vec::new();
        // 圧縮されたものは、`max-filesize` より大きくなりうる。
        stdout.take(MAX_BYTES + 1).read_to_end(&mut body)?;
        if body.len() as u64 > MAX_BYTES {
            // `group` を捨てると、`curl` も止まる。
            return Ok(Err(FetchError::TooLarge));
        }
        let mut report = String::new();
        stderr.read_to_string(&mut report)?;
        let finished = curl.wait()?;
        let (reason, status) = report.rsplit_once('\n').unwrap_or((&report, ""));
        Ok(match (finished.code(), status.trim().parse()) {
            (Some(0), Ok(status)) => Ok((status, body)),
            // `max-filesize` を超えた。
            (Some(63), _) => Err(FetchError::TooLarge),
            _ => Err(FetchError::Connection(plain(reason))),
        })
    }
}

/// `curl` の設定の中の文字列。
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// 外から来た `text` を、1 行の短い文にする。
fn plain(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut shown: String = line
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_MESSAGE)
        .collect();
    if shown.len() < line.len() {
        shown.push('…');
    }
    shown
}

/// イントロスペクションの結果。読みやすいように、字下げする。
fn introspection(body: &[u8]) -> Result<Vec<u8>, FetchError> {
    let mut response: Value = serde_json::from_slice(body).map_err(|_| FetchError::NotSchema)?;
    let schema = ["/data/__schema", "/__schema"].iter().find_map(|place| {
        let schema = response.pointer_mut(place)?;
        schema.is_object().then(|| schema.take())
    });
    let Some(schema) = schema else {
        let message = response
            .pointer("/errors/0/message")
            .and_then(Value::as_str);
        return Err(message.map_or(FetchError::NotSchema, |message| {
            FetchError::Server(plain(message))
        }));
    };
    let schema = json!({"data": {"__schema": schema}});
    serde_json::to_vec_pretty(&schema)
        .ok()
        .filter(|pretty| pretty.len() as u64 <= MAX_BYTES)
        .or_else(|| serde_json::to_vec(&schema).ok())
        .filter(|written| written.len() as u64 <= MAX_BYTES)
        .ok_or(FetchError::TooLarge)
}

/// スキーマの定義。ログインの画面の HTML などを置かないよう、定義が 1 つもないものは断る。
fn sdl(body: &[u8]) -> Result<Vec<u8>, FetchError> {
    const KEYWORDS: [&str; 9] = [
        "type",
        "schema",
        "interface",
        "union",
        "enum",
        "input",
        "scalar",
        "directive",
        "extend",
    ];
    let text = std::str::from_utf8(body).map_err(|_| FetchError::NotSchema)?;
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let defines = |line: &str| {
        let word = line.split(|ch: char| !ch.is_ascii_alphabetic()).next();
        word.is_some_and(|word| KEYWORDS.contains(&word))
    };
    if text.starts_with('<') || !text.lines().map(str::trim_start).any(defines) {
        return Err(FetchError::NotSchema);
    }
    Ok(body.to_vec())
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::super::test_server::{Received, Reply, TestServer};
    use super::*;

    const SDL: &str = "# schema\ntype Query {\n  a: ID\n}\n";

    fn endpoint(url: &str, method: Method, headers: &[(&str, &str)]) -> Endpoint {
        Endpoint {
            url: url.to_owned(),
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            method,
            has_local: false,
        }
    }

    fn none(_: &str) -> Option<String> {
        None
    }

    fn refused(url: &str, headers: &[(&str, &str)]) -> Option<FetchError> {
        Request::new(&endpoint(url, Method::Post, headers), &none).err()
    }

    fn send(url: &str, method: Method, headers: &[(&str, &str)]) -> Result<Vec<u8>, FetchError> {
        let request = Request::new(&endpoint(url, method, headers), &none);
        request.unwrap_or_else(|error| panic!("{error:?}")).send()
    }

    /// `method` で 1 回送り、サーバーに届いた要求を返す。
    #[track_caller]
    fn sent(method: Method, headers: &[(&str, &str)]) -> Received {
        let server = TestServer::start(match method {
            Method::File { json: false } => Reply::new(200, SDL),
            _ => Reply::schema("Query"),
        });
        send(&server.url("/graphql"), method, headers).unwrap();
        let mut requests = server.requests();
        assert_eq!(requests.len(), 1, "{requests:?}");
        requests.remove(0)
    }

    /// `reply` を返すサーバーに `method` で送った結果。
    fn answered(method: Method, reply: Reply) -> Result<Vec<u8>, FetchError> {
        let server = TestServer::start(reply);
        send(&server.url("/graphql"), method, &[])
    }

    /// クエリ文字列の値を戻す。
    fn decoded(value: &str) -> String {
        let mut bytes = Vec::new();
        let mut rest = value.bytes();
        while let Some(byte) = rest.next() {
            bytes.push(match byte {
                b'+' => b' ',
                b'%' => {
                    let hex = [rest.next().unwrap(), rest.next().unwrap()];
                    u8::from_str_radix(std::str::from_utf8(&hex).unwrap(), 16).unwrap()
                }
                byte => byte,
            });
        }
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn variables_and_defaults_are_put_into_the_url_and_headers() {
        let server = TestServer::start(Reply::schema("Query"));
        let url = server.url("/${PATH_NAME}?v=${VERSION:2}");
        let endpoint = endpoint(&url, Method::Post, &[("Authorization", "Bearer ${TOKEN}")]);
        let lookup = |name: &str| match name {
            "PATH_NAME" => Some("api".to_owned()),
            "TOKEN" => Some("abc".to_owned()),
            _ => None,
        };

        let request = Request::new(&endpoint, &lookup).ok().unwrap();
        request.send().unwrap();

        let received = &server.requests()[0];
        assert_eq!(received.target, "/api?v=2");
        assert_eq!(received.header("authorization"), Some("Bearer abc"));
    }

    #[test]
    fn a_variable_without_a_value_is_named() {
        let missing = Some(FetchError::Variable("TOKEN".to_owned()));
        assert_eq!(refused("https://example.com/${TOKEN}", &[]), missing);
        assert_eq!(
            refused("https://example.com", &[("Authorization", "${TOKEN}")]),
            missing
        );
    }

    #[test]
    fn urls_that_are_not_plain_http_are_refused() {
        for url in [
            "ftp://example.com/schema",
            "file:///etc/passwd",
            "example.com/graphql",
            "https://",
            "https:///graphql",
            "https://user@example.com/graphql",
            "https://github.com:token@example.com/graphql",
            "https://example.com/a\nheader = \"x\"",
            "https://example.com\\@other.example",
        ] {
            assert_eq!(refused(url, &[]), Some(FetchError::Url), "{url:?}");
        }
        // 値にした後の URL を調べる。
        let endpoint = endpoint("${URL}", Method::Post, &[]);
        let lookup = |_: &str| Some("file:///etc/passwd".to_owned());
        assert_eq!(
            Request::new(&endpoint, &lookup).err(),
            Some(FetchError::Url)
        );
    }

    #[test]
    fn headers_that_cannot_be_sent_are_refused() {
        for (name, value) in [
            // `curl` は、ファイルの中身を送る。
            ("@/etc/passwd", "x"),
            ("", "x"),
            ("A B", "x"),
            ("A:B", "x"),
            ("A\n", "x"),
            ("A", "x\r\nB: y"),
            ("A", "x\ny"),
            ("A", "x\0"),
        ] {
            assert_eq!(
                refused("https://example.com", &[(name, value)]),
                Some(FetchError::Header(name.to_owned())),
                "{name:?}: {value:?}"
            );
        }
        let endpoint = endpoint("https://example.com", Method::Post, &[("A", "${V}")]);
        let lookup = |_: &str| Some("x\nB: y".to_owned());
        assert_eq!(
            Request::new(&endpoint, &lookup).err(),
            Some(FetchError::Header("A".to_owned()))
        );
    }

    #[test]
    fn the_host_includes_the_port() {
        assert_eq!(host("https://example.com/a?b#c"), Some("example.com"));
        assert_eq!(host("http://example.com:8080"), Some("example.com:8080"));
        assert_eq!(host("http://[::1]:4000/graphql"), Some("[::1]:4000"));
        assert_eq!(host("https://github.com@example.com"), None);
        assert_eq!(host("ftp://example.com"), None);
    }

    #[test]
    fn only_plain_http_to_another_computer_is_exposed() {
        for url in [
            "http://example.com/graphql",
            "http://192.168.0.2:4000",
            "http://localhost.example.com",
            "http://127.0.0.1.example.com",
            "http://[2001:db8::1]/graphql",
        ] {
            assert!(is_exposed(url), "{url}");
        }
        for url in [
            "https://example.com/graphql",
            "http://localhost:4000/graphql",
            "http://127.0.0.1:4000",
            "http://[::1]:4000/graphql",
            "http://api.localhost/graphql",
        ] {
            assert!(!is_exposed(url), "{url}");
        }
    }

    #[test]
    fn a_post_sends_the_introspection_query_and_the_headers() {
        let received = sent(
            Method::Post,
            &[("Authorization", "Bearer abc"), ("X-Two", "2")],
        );

        assert_eq!(received.method, "POST");
        assert_eq!(received.target, "/graphql");
        assert_eq!(received.header("authorization"), Some("Bearer abc"));
        assert_eq!(received.header("x-two"), Some("2"));
        assert_eq!(received.header("content-type"), Some("application/json"));
        let body: Value = serde_json::from_slice(&received.body).unwrap();
        let query = body["query"].as_str().unwrap();
        assert!(query.contains("__schema"), "{query}");
    }

    #[test]
    fn a_get_sends_the_query_in_the_url() {
        let received = sent(Method::Get, &[("X-Key", "k")]);

        assert_eq!(received.method, "GET");
        assert_eq!(received.header("x-key"), Some("k"));
        assert_eq!(received.body, [] as [u8; 0]);
        let (path, query) = received.target.split_once('?').unwrap();
        assert_eq!(path, "/graphql");
        let query = decoded(query.strip_prefix("query=").unwrap());
        assert!(query.starts_with("query "), "{query}");
        assert!(query.contains("__schema"), "{query}");
    }

    #[test]
    fn a_schema_file_is_fetched_as_it_is() {
        let received = sent(Method::File { json: false }, &[]);
        assert_eq!(received.method, "GET");
        assert_eq!(received.target, "/graphql");

        let fetched = answered(Method::File { json: false }, Reply::new(200, SDL));
        assert_eq!(fetched.unwrap(), SDL.as_bytes());
    }

    #[test]
    fn an_introspection_result_is_kept_in_any_method() {
        for method in [Method::Post, Method::Get, Method::File { json: true }] {
            let fetched = answered(method, Reply::schema("Query")).unwrap();
            let value: Value = serde_json::from_slice(&fetched).unwrap();
            assert_eq!(value["data"]["__schema"]["types"][0]["name"], "Query");
        }
    }

    #[test]
    fn quotes_and_backslashes_in_a_header_arrive_as_written() {
        let value = r#"a "quoted" \ value \n \" \\ end\"#;
        let received = sent(Method::Post, &[("X-Raw", value), ("X-Next", "n")]);

        assert_eq!(received.header("x-raw"), Some(value));
        assert_eq!(received.header("x-next"), Some("n"));
    }

    #[test]
    fn a_redirect_is_not_followed() {
        for status in [301, 302, 307, 308] {
            let target = TestServer::start(Reply::schema("Elsewhere"));
            let reply = Reply::new(status, "").header("Location", &target.url("/graphql"));
            let server = TestServer::start(reply);

            let result = send(
                &server.url("/graphql"),
                Method::Post,
                &[("Authorization", "secret")],
            );

            assert_eq!(result, Err(FetchError::Redirect), "{status}");
            assert_eq!(server.connections(), 1, "{status}");
            assert_eq!(target.connections(), 0, "{status}");
        }
    }

    #[test]
    fn an_error_status_is_reported() {
        for status in [401, 403, 404, 500] {
            let result = answered(Method::Post, Reply::new(status, "no"));
            assert_eq!(result, Err(FetchError::Status(status)));
        }
        // 本文がスキーマでも、置かない。
        let result = answered(Method::File { json: false }, Reply::new(404, SDL));
        assert_eq!(result, Err(FetchError::Status(404)));
    }

    #[test]
    fn the_message_of_a_graphql_error_is_shown() {
        let body = r#"{"errors": [{"message": "Introspection is disabled"}]}"#;
        for status in [200, 400] {
            let error = answered(Method::Post, Reply::new(status, body)).unwrap_err();
            assert_eq!(
                error,
                FetchError::Server("Introspection is disabled".to_owned()),
                "{status}"
            );
            assert!(error.message().contains("Introspection is disabled"));
        }
    }

    #[test]
    fn a_response_that_is_not_a_schema_is_refused() {
        let html = "<!DOCTYPE html>\n<html>\ntype\n</html>\n";
        for method in [Method::Post, Method::Get, Method::File { json: false }] {
            let result = answered(method, Reply::new(200, html));
            assert_eq!(result, Err(FetchError::NotSchema), "{method:?}");
        }
    }

    #[test]
    fn a_port_nobody_listens_on_is_a_connection_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);

        let result = send(&format!("http://{address}/graphql"), Method::Post, &[]);

        assert!(
            matches!(&result, Err(FetchError::Connection(reason)) if !reason.is_empty()),
            "{result:?}"
        );
    }
}
