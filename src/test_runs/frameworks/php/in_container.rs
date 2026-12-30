//! PHP のテストを、Laravel Sail か Docker Compose のコンテナの中で動かす。

use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

use super::super::shell_line;
use crate::localization::{tr, tr_format};
use crate::run_configurations::DebugTarget;
use crate::shutdown::POLL;
use crate::test_runs::containers::{self, Connected, Container};

/// 結果を書く先。コンテナの中にファイルを作らずに、手元へ流す（[`Connected::command`]）。
pub const REPORT: &str = "php://fd/3";

const SAIL: &str = "vendor/bin/sail";

/// Xdebug があるかと、手元の待ち受けに届くつなぎ先を調べる。引数は、ポートと合い言葉。
///
/// 誰も待っていなくても接続を受ける中継があるので、合い言葉が返ってくるかで確かめる。
const CHECK: &str = r#"if (!extension_loaded("xdebug")) { echo "missing"; exit; }
[, $port, $word] = $argv;
preg_match("/client_host=([^\s,]+)/", (string) getenv("XDEBUG_CONFIG"), $set);
foreach (array_unique(array_filter(["host.docker.internal", $set[1] ?? "", ini_get("xdebug.client_host")])) as $host) {
    $socket = @fsockopen($host, (int) $port, $code, $error, 3);
    if (!$socket) continue;
    stream_set_timeout($socket, 3);
    fwrite($socket, "$word\n");
    if (trim((string) fgets($socket)) === $word) { echo "host:$host"; exit; }
}
echo "unreachable";"#;

/// `directory` を動かせるコンテナ。Sail のサービスは、Sail を通して動かす。
pub fn find(root: &Path, directory: &Path) -> Vec<Container> {
    let mut found = containers::services(root, directory);
    if directory.join(SAIL).is_file() {
        let settings = fs::read_to_string(directory.join(".env")).unwrap_or_default();
        let service = setting(&settings, "APP_SERVICE").unwrap_or("laravel.test");
        let is_sail = |it: &Container| it.base == directory && it.service == service;
        if let Some(ix) = found.iter().position(is_sail) {
            let user = setting(&settings, "APP_USER").unwrap_or("sail");
            let sail = Container {
                id: "sail".into(),
                name: format!("Sail ({service})"),
                // 付けないと、終わっているコンテナを見つけた Sail が、`docker compose down` で消す。
                compose: ["env", "SAIL_SKIP_CHECKS=1", SAIL]
                    .map(str::to_owned)
                    .to_vec(),
                user: Some(user.to_owned()),
                start: match directory.strip_prefix(root).ok().and_then(Path::to_str) {
                    None | Some("") => format!("{SAIL} up -d"),
                    Some(inner) => match shell_line(["cd", inner]) {
                        Ok(enter) => format!("{enter} && {SAIL} up -d"),
                        Err(_) => format!("{SAIL} up -d"),
                    },
                },
                ..found[ix].clone()
            };
            found.retain(|it| !is_sail(it));
            found.insert(0, sail);
        }
    }
    found
}

/// `.env` の中の `name` の値。
fn setting<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let value = text.lines().rev().find_map(|line| {
        let (key, value) = line.trim().split_once('=')?;
        (key.trim_start_matches("export ").trim() == name).then_some(value)
    })?;
    let value = value.split(" #").next()?.trim().trim_matches(['"', '\'']);
    (!value.is_empty() && !value.contains('$')).then_some(value)
}

/// コンテナに渡す、手元の `file` のパス。
pub fn path(container: &Connected, file: &Path) -> Result<String> {
    container.to_container(file).with_context(|| {
        let (name, file) = (&container.container.name, file.display());
        tr_format!(
            "コンテナ「{name}」の中に {file} が見えません",
            "The container “{name}” doesn't mount {file}",
            "컨테이너 ‘{name}’에서 {file}이(가) 보이지 않습니다"
        )
    })
}

/// `details` の `パス:行` だけの行を、手元のパスにする。手元にないものは、そのまま。
pub fn local_lines(container: &Connected, details: &str) -> String {
    let lines = details.split('\n').map(|line| {
        let place = line.trim().rsplit_once(':');
        let place = place.filter(|(_, number)| number.parse::<u32>().is_ok());
        match place.and_then(|(path, number)| Some((container.to_local(path)?, number))) {
            Some((path, number)) => format!("{}:{number}", path.display()),
            None => line.to_owned(),
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// 同じテストを、コンテナの Xdebug から手元につながせてデバッグする構成。つながらないなら、直し方を返す。
pub fn debug(container: &Connected, program: &str, arguments: &[String]) -> Result<DebugTarget> {
    let host = debugger_host(container)?;
    // 環境変数（Sail は XDEBUG_MODE=off を渡す）は `-d` より優先されるので、上書きする。
    let environment = [("XDEBUG_MODE", "debug"), ("XDEBUG_CONFIG", "")];
    let client = format!("-dxdebug.client_host={host}");
    let command = [
        "php",
        "-dxdebug.mode=debug",
        "-dxdebug.start_with_request=yes",
        &client,
        "-dxdebug.client_port=${port}",
        program,
    ];
    let command = container.program(&environment, &command)?;
    let mappings: serde_json::Map<_, _> = container
        .mappings()
        .into_iter()
        .filter_map(|(remote, local)| Some((remote, local.to_str()?.into())))
        .collect();
    let line = |words: &[String]| shell_line(words.iter().map(String::as_str));
    let values = [
        ("mode", "command".to_owned()),
        ("command", line(&command)?),
        ("args", line(arguments)?),
        (
            "path_mappings",
            serde_json::Value::from(mappings).to_string(),
        ),
    ];
    Ok(DebugTarget {
        language: "php".into(),
        values: values
            .map(|(key, value)| (key.to_owned(), value))
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .collect(),
    })
}

/// コンテナから手元の待ち受けに届く、ホストの名前。
fn debugger_host(container: &Connected) -> Result<String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port().to_string();
    let word = format!("taso-code-{}-{port}", std::process::id());
    let done = AtomicBool::new(false);
    let answer = thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // 答えられなくても、次の接続を待つ。
                        echo(&stream, &word).ok();
                    }
                    Err(_) => thread::sleep(POLL),
                }
            }
        });
        let environment = [("XDEBUG_MODE", "off")];
        let answer = container.output(&environment, &["php", "-r", CHECK, "--", &port, &word]);
        done.store(true, Ordering::Relaxed);
        answer
    })?;
    // PHP の警告などが、前に出ることがある。
    let answer = answer.lines().last().unwrap_or_default().trim();
    if let Some(host) = answer.strip_prefix("host:") {
        return Ok(host.to_owned());
    }
    let name = &container.container.name;
    let start = &container.container.start;
    if answer == "unreachable" {
        bail!(tr_format!(
            "コンテナ「{name}」から、このマシンのデバッガーにつながりません。Compose のファイルのサービスに extra_hosts: [\"host.docker.internal:host-gateway\"] を足し、コンテナを作り直してください: {start}",
            "The container “{name}” can't reach the debugger on this machine. Add extra_hosts: [\"host.docker.internal:host-gateway\"] to the service in the Compose file, then recreate the container: {start}",
            "컨테이너 ‘{name}’에서 이 컴퓨터의 디버거에 연결할 수 없습니다. Compose 파일의 서비스에 extra_hosts: [\"host.docker.internal:host-gateway\"]를 추가하고 컨테이너를 다시 만드세요: {start}"
        ));
    }
    if answer != "missing" {
        bail!(tr_format!(
            "コンテナ「{name}」の Xdebug を調べられません: {answer}",
            "Couldn't check Xdebug in the container “{name}”: {answer}",
            "컨테이너 ‘{name}’의 Xdebug를 확인할 수 없습니다: {answer}"
        ));
    }
    if container.container.compose.iter().any(|word| word == SAIL) {
        bail!(tr!(
            "Sail のコンテナの PHP に Xdebug が入っていません。.env に SAIL_XDEBUG_MODE=develop,debug を書き、イメージを作り直してください: vendor/bin/sail build --no-cache && vendor/bin/sail up -d",
            "Xdebug isn't installed in the Sail container. Set SAIL_XDEBUG_MODE=develop,debug in .env, then rebuild the image: vendor/bin/sail build --no-cache && vendor/bin/sail up -d",
            "Sail 컨테이너의 PHP에 Xdebug가 설치되어 있지 않습니다. .env에 SAIL_XDEBUG_MODE=develop,debug를 쓰고 이미지를 다시 빌드하세요: vendor/bin/sail build --no-cache && vendor/bin/sail up -d"
        ));
    }
    bail!(tr_format!(
        "コンテナ「{name}」の PHP に Xdebug が入っていません。イメージに入れて（公式の php のイメージなら、Dockerfile に RUN pecl install xdebug && docker-php-ext-enable xdebug）、コンテナを作り直してください。",
        "Xdebug isn't installed in the container “{name}”. Add it to the image (for the official php image: RUN pecl install xdebug && docker-php-ext-enable xdebug in the Dockerfile), then recreate the container.",
        "컨테이너 ‘{name}’의 PHP에 Xdebug가 설치되어 있지 않습니다. 이미지에 추가하고(공식 php 이미지라면 Dockerfile에 RUN pecl install xdebug && docker-php-ext-enable xdebug) 컨테이너를 다시 만드세요."
    ));
}

/// 合い言葉が来たら、そのまま返す。
fn echo(mut stream: &TcpStream, word: &str) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut line = String::new();
    BufReader::new(stream.take(256)).read_line(&mut line)?;
    if line.trim() == word {
        stream.write_all(line.as_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::super::tests::write;
    use super::{find, setting};

    #[test]
    fn sail_takes_the_place_of_its_service() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let compose = "services:\n  laravel.test:\n    volumes: ['.:/var/www/html']\n  \
                       queue:\n    volumes: ['.:/var/www/html']\n  \
                       mysql:\n    volumes: ['db:/var/lib/mysql']\n";
        write(&root, &[("compose.yaml", compose)]);
        let names = || -> Vec<String> {
            let found = find(&root, &root).into_iter();
            found.map(|it| it.name).collect()
        };
        assert_eq!(names(), ["laravel.test", "queue"]);
        write(&root, &[("vendor/bin/sail", "")]);
        assert_eq!(names(), ["Sail (laravel.test)", "queue"]);
        let sail = &find(&root, &root)[0];
        assert_eq!(sail.user.as_deref(), Some("sail"));
        assert_eq!(sail.start, "vendor/bin/sail up -d");
        assert_eq!(
            sail.compose,
            ["env", "SAIL_SKIP_CHECKS=1", "vendor/bin/sail"]
        );

        write(&root, &[(".env", "APP_SERVICE=\"queue\"\nAPP_USER=me\n")]);
        assert_eq!(names(), ["Sail (queue)", "laravel.test"]);
        assert_eq!(find(&root, &root)[0].user.as_deref(), Some("me"));
    }

    #[test]
    fn settings_are_read_without_running_anything() {
        let text = "# A=0\nA=1\nexport B = 'b c' # x\nC=\nD=$(x)\nA=2\n";
        assert_eq!(setting(text, "A"), Some("2"));
        assert_eq!(setting(text, "B"), Some("b c"));
        assert_eq!(setting(text, "C"), None);
        assert_eq!(setting(text, "D"), None);
    }
}
