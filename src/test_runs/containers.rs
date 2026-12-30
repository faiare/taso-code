//! Docker Compose のコンテナの中で、テストを動かす。
//!
//! 候補は、Compose のファイルを読むだけで探す（[`services`]）。動かすときに [`connect`] で、マウントの
//! 本当の値と、コンテナが動いているかを `docker` に尋ねる。コンテナを起動したり止めたりはしない。
//!
//! 手元の `docker` を止めても、コンテナの中のプロセスは残る。そこで、中の見張り（[`GUARD`]）が、
//! 手元とつながる標準入力が閉じたら、自分の起動したものだけを止める。手元がどう終わっても閉じる。

use std::fmt;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, Error, Result, anyhow, bail};
use futures::channel::oneshot;
use futures::future::{Either, select};
use serde_json::Value;

use super::frameworks::{shell_line, utf8};
use crate::child_process::ProcessGroup;
use crate::docker_paths::{self, Service};
use crate::localization::{tr, tr_format};
use crate::shutdown::Shutdown;
use crate::terminal::{Program, run_hidden};

/// `docker` の答えを待つ時間。
const LIMIT: Duration = Duration::from_secs(30);

/// 理由の表示に使う、`docker` のエラーの長さ。
const MAX_ERROR: usize = 600;

/// Compose のファイルを探す、テストのディレクトリとその上のディレクトリの、中の場所。
const PLACES: [&str; 3] = ["", "docker", ".docker"];

/// `docker compose` が、何も指定しなくても読むファイル。先のものほど優先する。
const DEFAULT_FILES: [&str; 4] = [
    "compose.yaml",
    "compose.yml",
    "docker-compose.yml",
    "docker-compose.yaml",
];

/// 引数は、書き出すディレクトリと、Compose を呼ぶ語。終了コードで、どこで失敗したかを知らせる。
const PROBE: &str = "d=$1; shift; /usr/bin/env -0 >\"$d/env\"; \
    command -v docker >/dev/null || exit 90; \
    \"$@\" config --format json >\"$d/config\" 2>\"$d/error\" || exit 91; \
    \"$@\" ps --status running --services >\"$d/running\" 2>\"$d/error\" || exit 92";

/// 手元の側。引数は、Compose を呼ぶディレクトリ・結果のファイル・コマンド。
///
/// コンテナの標準エラー出力は結果だけにしてある。中で始まらなかったら、`docker` のエラーなので見せる。
const RELAY: &str = "cd \"$1\" || exit; r=$2; shift 2; \"$@\" 2>\"$r\"; s=$?; \
    grep -q \"^##taso-started\" \"$r\" || cat \"$r\"; exit \"$s\"";

/// コンテナの側。引数は、始まった印（要らなければ `-`）とコマンド。コマンドは、3 番に結果を書く。
///
/// `docker exec` で始めたプロセスは、自分のグループの先頭になる。もしそうでなければ、グループには
/// ほかのプロセスもいるので、コマンドだけを止める。
const GUARD: &str = "m=$1; shift; exec 4<&0 3>&2 2>&1; [ \"$m\" = - ] || echo \"$m\" >&3; \
    \"$@\" </dev/null 4<&- & p=$!; \
    read -r _ _ _ _ g _ </proc/$$/stat; [ \"$g\" = $$ ] && t=0 || t=$p; \
    (trap \"\" TERM; while read -r _; do :; done; kill -TERM $t; sleep 1; kill -KILL $t) \
    <&4 >/dev/null 2>&1 3>&- & w=$!; \
    exec 4<&-; wait $p; s=$?; kill -KILL $w; exit $s";

const STARTED: &str = "##taso-started";

/// テストを動かせるコンテナ。Compose のファイルから見つけたもので、動いているとは限らない。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    /// 保存に使うので、作り方を変えない。
    pub id: String,
    /// 画面での名前。
    pub name: String,
    /// Compose を呼ぶ語。
    pub compose: Vec<String>,
    /// Compose を呼ぶディレクトリ。
    pub base: PathBuf,
    pub service: String,
    /// 中で動かす利用者。`None` なら、サービスの既定。
    pub user: Option<String>,
    /// 起動するコマンド。
    pub start: String,
}

/// `directory` をコンテナに見せているサービス。`root` の中の Compose のファイルを読むだけで決める。
pub fn services(root: &Path, directory: &Path) -> Vec<Container> {
    let mut found = Vec::new();
    let above = directory.ancestors();
    for near in above.take_while(|near| near.starts_with(root)) {
        for place in PLACES {
            let base = if place.is_empty() {
                near.to_path_buf()
            } else {
                near.join(place)
            };
            if !base.is_dir() {
                continue;
            }
            for (files, services) in projects(&base) {
                let shows = |service: &&Service| {
                    let mut shown = service.shown.iter();
                    shown.any(|local| directory.starts_with(real(&docker_paths::normalize(local))))
                };
                let names = services.iter().filter(shows).map(|service| &*service.name);
                found.extend(names.filter_map(|name| container(root, &base, &files, name)));
            }
        }
    }
    found
}

/// `base` の Compose のファイルの組と、そのサービス。組が空なら、`docker compose` の既定。
fn projects(base: &Path) -> Vec<(Vec<String>, Vec<Service>)> {
    let read: Vec<(String, Vec<Service>)> = docker_paths::compose_services(base)
        .into_iter()
        .filter_map(|(path, services)| Some((path.file_name()?.to_str()?.to_owned(), services)))
        .collect();
    let named = |name: &str| read.iter().find(|(file, _)| file == name);
    let main = DEFAULT_FILES.iter().find_map(|name| named(name));
    let is_override = |file: &str| {
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        matches!(stem, "compose.override" | "docker-compose.override")
    };
    let mut projects = Vec::new();
    if let Some((main, services)) = main {
        let mut services = services.clone();
        for (_, more) in read.iter().filter(|(file, _)| is_override(file)) {
            merge(&mut services, more);
        }
        projects.push((Vec::new(), services));
        for (file, own) in &read {
            if file == main || is_override(file) {
                continue;
            }
            // 既定のファイルに重ねて使うもの（`compose.dev.yaml` など）は、同じサービスを書き足す。
            let is_layer = own.iter().any(|service| {
                let mut known = projects[0].1.iter();
                known.any(|known| known.name == service.name)
            }) && !DEFAULT_FILES.contains(&&**file);
            let files = is_layer.then(|| main.clone()).into_iter();
            projects.push((files.chain([file.clone()]).collect(), own.clone()));
        }
    } else {
        let rest = read.iter().filter(|(file, _)| !is_override(file));
        projects.extend(rest.map(|(file, own)| (vec![file.clone()], own.clone())));
    }
    projects
}

fn merge(services: &mut Vec<Service>, more: &[Service]) {
    for service in more {
        match services.iter_mut().find(|it| it.name == service.name) {
            Some(known) => known.shown.extend(service.shown.iter().cloned()),
            None => services.push(service.clone()),
        }
    }
}

fn container(root: &Path, base: &Path, files: &[String], service: &str) -> Option<Container> {
    let inner = base.strip_prefix(root).ok()?.to_str()?;
    let file = files.last();
    let mut compose = vec!["docker".to_owned(), "compose".to_owned()];
    for file in files {
        compose.extend(["-f".to_owned(), file.clone()]);
    }
    let up = compose.iter().map(String::as_str);
    let mut start = shell_line(up.chain(["up", "-d", service])).ok()?;
    if !inner.is_empty() {
        start = format!("{} && {start}", shell_line(["cd", inner]).ok()?);
    }
    let place = match (inner, file) {
        ("", None) => None,
        (inner, None) => Some(inner.to_owned()),
        ("", Some(file)) => Some(file.clone()),
        (inner, Some(file)) => Some(format!("{inner}/{file}")),
    };
    Some(Container {
        id: format!("{inner}:{}:{service}", file.map_or_default(String::as_str)),
        name: match place {
            Some(place) => format!("{service} ({place})"),
            None => service.to_owned(),
        },
        compose,
        base: base.to_path_buf(),
        service: service.to_owned(),
        user: None,
        start,
    })
}

/// リンクをたどった、実際のパス。なければ、そのまま。
fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// コンテナの中のディレクトリ。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Mounted {
    target: String,
    /// 手元のもの。名前付きのボリュームなど、手元から見えないものは `None`。
    local: Option<PathBuf>,
}

/// 動いているのを確かめたコンテナと、パスの対応。
#[derive(Clone)]
pub struct Connected {
    pub container: Container,
    mounts: Vec<Mounted>,
    /// 手元の作業ディレクトリと、それを見せているマウント。
    directory: PathBuf,
    main: usize,
    /// 利用者のシェルの環境変数。
    environment: Vec<(String, String)>,
}

/// 環境変数の値は秘密かもしれないので、出さない。
impl fmt::Debug for Connected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connected")
            .field("container", &self.container)
            .field("mounts", &self.mounts)
            .field("directory", &self.directory)
            .finish_non_exhaustive()
    }
}

/// `container` が動いているかを確かめ、手元の `directory` で動かす用意をする。`shell` は利用者の
/// シェルで、`docker` のある場所や、つなぐ先の設定をターミナルと同じにするために使う。
///
/// 書き出すものは、空のディレクトリ `scratch` に置く。
pub async fn connect(
    container: Container,
    directory: &Path,
    shell: &Program,
    scratch: &Path,
    shutdown: Shutdown,
) -> Result<Connected> {
    let words = ["/bin/sh", "-c", PROBE, "sh", utf8(scratch)?];
    let compose = container.compose.iter().map(String::as_str);
    let line = shell_line(words.into_iter().chain(compose))?;
    let program = shell.running(&line, Vec::new());
    let probing = Box::pin(run_hidden(&program, &container.base, shutdown));
    let status = match select(probing, expiry()?).await {
        Either::Left((status, _)) => status?,
        Either::Right(_) => return Err(no_answer()),
    };
    let read = |name: &str| fs::read(scratch.join(name)).unwrap_or_default();
    let error = shown_error(&String::from_utf8_lossy(&read("error")));
    match status.and_then(|status| status.code()) {
        Some(0) => {}
        Some(90) => bail!(tr!(
            "docker が見つかりません。Docker を入れて、ターミナルで docker を使えるようにしてください。",
            "docker was not found. Install Docker and make sure docker works in your terminal.",
            "docker를 찾을 수 없습니다. Docker를 설치하고 터미널에서 docker를 사용할 수 있게 하세요."
        )),
        Some(91) => bail!(tr_format!(
            "Compose の設定を読めません: {error}",
            "Couldn't read the Compose configuration: {error}",
            "Compose 설정을 읽을 수 없습니다: {error}"
        )),
        Some(92) => bail!(tr_format!(
            "コンテナの状態が分かりません。Docker が動いているか確かめてください: {error}",
            "Couldn't check the containers. Check that Docker is running: {error}",
            "컨테이너 상태를 확인할 수 없습니다. Docker가 실행 중인지 확인하세요: {error}"
        )),
        _ => bail!(tr!(
            "docker を呼ぶシェルが、途中で終わりました",
            "The shell that calls docker ended early",
            "docker를 호출하는 셸이 도중에 종료되었습니다"
        )),
    }
    let running = String::from_utf8_lossy(&read("running")).into_owned();
    if !running.lines().any(|line| line.trim() == container.service) {
        let (name, start) = (&container.name, &container.start);
        bail!(tr_format!(
            "コンテナ「{name}」が動いていません。ターミナルで次のコマンドを実行してから、もう一度行ってください: {start}",
            "The container “{name}” isn't running. Run this command in the terminal, then try again: {start}",
            "컨테이너 ‘{name}’이(가) 실행 중이 아닙니다. 터미널에서 다음 명령을 실행한 뒤 다시 시도하세요: {start}"
        ));
    }
    let mounts = mounts(&read("config"), &container.service).context(tr!(
        "Compose の設定の形が分かりません",
        "The Compose configuration has an unknown format",
        "Compose 설정의 형식을 알 수 없습니다"
    ))?;
    Connected::new(container, mounts, directory, environment(&read("env")))
}

fn no_answer() -> Error {
    anyhow!(tr!(
        "docker が答えません。Docker が動いているか確かめてください。",
        "docker isn't responding. Check that Docker is running.",
        "docker가 응답하지 않습니다. Docker가 실행 중인지 확인하세요."
    ))
}

/// `command` の終了コードと出力。[`LIMIT`] が過ぎたら止める。
fn output_in_time(command: &mut Command) -> Result<Output> {
    let mut group = ProcessGroup::new()?;
    let child = group.spawn(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )?;
    let (mut out, mut err) = (child.stdout.take(), child.stderr.take());
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let (done, finished) = mpsc::channel::<()>();
    let in_time = thread::scope(|scope| {
        let group = &group;
        let limit = scope.spawn(move || {
            let is_late = finished.recv_timeout(LIMIT) == Err(RecvTimeoutError::Timeout);
            if is_late {
                group.kill();
            }
            !is_late
        });
        // 片方がたまると止まるので、並行して読む。
        let errors = scope.spawn(|| err.as_mut().map(|err| err.read_to_end(&mut stderr)));
        let read = out.as_mut().map(|out| out.read_to_end(&mut stdout));
        errors.join().ok();
        drop(done);
        read.transpose()?;
        anyhow::Ok(limit.join().unwrap_or(false))
    })?;
    if !in_time {
        return Err(no_answer());
    }
    Ok(Output {
        status: group.wait()?,
        stdout,
        stderr,
    })
}

/// [`LIMIT`] が過ぎると終わる。先に落とせば、待つスレッドもすぐに終わる。
fn expiry() -> Result<impl Future<Output = ()> + Unpin> {
    let (expired, wait) = oneshot::channel::<()>();
    let (keep, dropped) = mpsc::channel::<()>();
    thread::Builder::new()
        .name("docker-limit".into())
        .spawn(move || {
            if dropped.recv_timeout(LIMIT) == Err(RecvTimeoutError::Timeout) {
                expired.send(()).ok();
            }
        })?;
    Ok(Box::pin(async move {
        let _keep = keep;
        wait.await.ok();
    }))
}

/// 長いエラーは、終わりの部分だけにする。
fn shown_error(error: &str) -> String {
    let error = super::plain_text(error.trim().as_bytes());
    let start = error.ceil_char_boundary(error.len().saturating_sub(MAX_ERROR));
    error[start..].to_owned()
}

/// `docker compose config --format json` の、`service` のマウント。
fn mounts(config: &[u8], service: &str) -> Option<Vec<Mounted>> {
    let config: Value = serde_json::from_slice(config).ok()?;
    let service = config.get("services")?.get(service)?;
    let volumes = service.get("volumes").and_then(Value::as_array);
    let mounted = volumes.into_iter().flatten().filter_map(|volume| {
        let target = volume["target"].as_str()?;
        let source = volume["source"].as_str();
        Some(Mounted {
            target: match target.trim_end_matches('/') {
                "" => "/".to_owned(),
                target => target.to_owned(),
            },
            local: source
                .filter(|_| volume["type"] == "bind")
                .map(|source| real(Path::new(source))),
        })
    });
    Some(mounted.collect())
}

/// `env -0` の出力。シェルが自分のために変えるものは除く。
fn environment(output: &[u8]) -> Vec<(String, String)> {
    output
        .split(|byte| *byte == 0)
        .filter_map(|item| std::str::from_utf8(item).ok()?.split_once('='))
        .filter(|(name, _)| !matches!(*name, "PWD" | "OLDPWD" | "SHLVL" | "_" | "TERM"))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// `path` が `base` か、その中なら、残りの部分。
fn inside<'a>(path: &'a str, base: &str) -> Option<&'a str> {
    let rest = path.strip_prefix(base.trim_end_matches('/'))?;
    if rest.is_empty() {
        return Some(rest);
    }
    rest.strip_prefix('/')
}

impl Connected {
    fn new(
        container: Container,
        mounts: Vec<Mounted>,
        directory: &Path,
        environment: Vec<(String, String)>,
    ) -> Result<Self> {
        let mut connected = Self {
            container,
            mounts,
            directory: real(directory),
            main: 0,
            environment,
        };
        let shown = (0..connected.mounts.len())
            .filter(|ix| connected.seen_in(*ix, &connected.directory).is_some())
            .max_by_key(|ix| {
                connected.mounts[*ix]
                    .local
                    .as_ref()
                    .map(|it| it.as_os_str().len())
            });
        connected.main = shown.with_context(|| {
            let (name, directory) = (&connected.container.name, directory.display());
            tr_format!(
                "コンテナ「{name}」の中に {directory} が見えません。テストを動かす場所を選び直してください。",
                "The container “{name}” doesn't mount {directory}. Choose where to run the tests again.",
                "컨테이너 ‘{name}’에서 {directory}이(가) 보이지 않습니다. 테스트를 실행할 위치를 다시 선택하세요."
            )
        })?;
        Ok(connected)
    }

    /// `ix` 番目のマウントを通した、手元の `local` のコンテナでのパス。ほかのマウントに隠れて
    /// いれば `None`。
    fn seen_in(&self, ix: usize, local: &Path) -> Option<String> {
        let mount = &self.mounts[ix];
        let rest = local.strip_prefix(mount.local.as_ref()?).ok()?.to_str()?;
        let target = mount.target.trim_end_matches('/');
        let path = match (target, rest) {
            ("", "") => "/".to_owned(),
            (target, "") => target.to_owned(),
            (target, rest) => format!("{target}/{rest}"),
        };
        (self.to_local(&path).as_deref() == Some(local)).then_some(path)
    }

    /// コンテナの中の `path` の、手元でのパス。
    pub fn to_local(&self, path: &str) -> Option<PathBuf> {
        let found = self
            .mounts
            .iter()
            .filter_map(|mount| Some((mount, inside(path, &mount.target)?)))
            .max_by_key(|(mount, _)| mount.target.len());
        let (mount, rest) = found?;
        let local = mount.local.as_ref()?;
        Some(if rest.is_empty() {
            local.clone()
        } else {
            local.join(rest)
        })
    }

    /// 手元の `path` の、コンテナの中でのパス。いくつもあれば、作業ディレクトリのマウントの中に
    /// 重ねたもの、そのマウント、ほかのマウントの順に選ぶ。
    pub fn to_container(&self, path: &Path) -> Option<String> {
        let main = &self.mounts[self.main].target;
        let mut order: Vec<usize> = (0..self.mounts.len()).collect();
        order.sort_by_key(|&ix| match inside(&self.mounts[ix].target, main) {
            Some(_) if ix != self.main => 0,
            Some(_) => 1,
            None => 2,
        });
        order.into_iter().find_map(|ix| self.seen_in(ix, path))
    }

    /// デバッガーに渡す、コンテナのパスと手元のパスの対応。手元のパスごとに 1 つ。
    pub fn mappings(&self) -> Vec<(String, PathBuf)> {
        let mounts = self.mounts.iter();
        let locals = mounts.filter_map(|mount| mount.local.clone());
        let mut mappings: Vec<(String, PathBuf)> = Vec::new();
        for local in locals {
            if let Some(remote) = self.to_container(&local)
                && !mappings.iter().any(|(_, known)| *known == local)
            {
                mappings.push((remote, local));
            }
        }
        mappings
    }

    /// 利用者のシェルの環境変数。
    pub fn environment(&self) -> &[(String, String)] {
        &self.environment
    }

    /// 作業ディレクトリで `command` を動かす、`docker` のコマンド。
    fn exec(&self, environment: &[(&str, &str)], command: &[&str]) -> Result<Vec<String>> {
        let directory = self.to_container(&self.directory);
        let directory = directory.ok_or_else(|| anyhow!("no working directory"))?;
        let mut words = self.container.compose.clone();
        words.extend(["exec", "-T", "-w", &directory].map(str::to_owned));
        if let Some(user) = &self.container.user {
            words.extend(["-u".to_owned(), user.clone()]);
        }
        for (name, value) in environment {
            words.extend(["-e".to_owned(), format!("{name}={value}")]);
        }
        words.push(self.container.service.clone());
        words.extend(command.iter().map(|&word| word.to_owned()));
        Ok(words)
    }

    /// `command` を中で動かし、中の 3 番に書かれたものを `report` に受け取る、シェルの 1 行。
    pub fn command(&self, command: &[&str], report: &Path) -> Result<String> {
        let guarded = [&["sh", "-c", GUARD, "sh", STARTED], command].concat();
        let exec = self.exec(&[], &guarded)?;
        let relay = [
            "/bin/sh",
            "-c",
            RELAY,
            "sh",
            utf8(&self.container.base)?,
            utf8(report)?,
        ];
        shell_line(relay.into_iter().chain(exec.iter().map(String::as_str)))
    }

    /// `command` を中で動かすプログラムと引数。標準入力が閉じると、中のものも止まる。
    pub fn program(&self, environment: &[(&str, &str)], command: &[&str]) -> Result<Vec<String>> {
        let guarded = [&["sh", "-c", GUARD, "sh", "-"], command].concat();
        self.in_base(self.exec(environment, &guarded)?)
    }

    fn in_base(&self, exec: Vec<String>) -> Result<Vec<String>> {
        let script = "cd \"$1\" || exit; shift; exec \"$@\"";
        let base = utf8(&self.container.base)?;
        let mut words = ["/bin/sh", "-c", script, "sh", base]
            .map(str::to_owned)
            .to_vec();
        words.extend(exec);
        Ok(words)
    }

    /// すぐに終わる `command` を中で動かし、標準出力を返す。待つので、バックグラウンドで呼ぶ。
    pub fn output(&self, environment: &[(&str, &str)], command: &[&str]) -> Result<String> {
        let words = self.in_base(self.exec(environment, command)?)?;
        let output = output_in_time(
            Command::new(&words[0])
                .args(&words[1..])
                .envs(self.environment.iter().map(|(name, value)| (name, value))),
        )?;
        if !output.status.success() {
            let name = &self.container.name;
            let error = shown_error(&String::from_utf8_lossy(&output.stderr));
            bail!(tr_format!(
                "コンテナ「{name}」の中でコマンドを動かせません: {error}",
                "Couldn't run a command in the container “{name}”: {error}",
                "컨테이너 ‘{name}’에서 명령을 실행할 수 없습니다: {error}"
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

#[cfg(test)]
pub mod tests {
    use std::fs;
    use std::path::Path;

    use serde_json::json;

    use super::{Connected, Container, Result, inside, mounts, services};
    use crate::test_runs::frameworks::tests::write;

    /// `volumes`（手元のパスとコンテナのパス。手元が空ならボリューム）を見せているコンテナ。
    pub fn connected(directory: &Path, volumes: &[(&Path, &str)]) -> Result<Connected> {
        let volumes: Vec<_> = volumes
            .iter()
            .map(|(local, target)| {
                let is_bind = !local.as_os_str().is_empty();
                let kind = if is_bind { "bind" } else { "volume" };
                json!({ "type": kind, "source": local, "target": target })
            })
            .collect();
        let config = json!({ "services": { "app": { "volumes": volumes } } });
        let container = Container {
            id: "::app".into(),
            name: "app".into(),
            compose: ["docker", "compose"].map(str::to_owned).to_vec(),
            base: directory.to_path_buf(),
            service: "app".into(),
            user: None,
            start: String::new(),
        };
        let mounts = mounts(config.to_string().as_bytes(), "app").unwrap();
        Connected::new(container, mounts, directory, Vec::new())
    }

    fn ids(root: &Path, directory: &str) -> Vec<String> {
        let found = services(root, &root.join(directory));
        found.into_iter().map(|it| it.id).collect()
    }

    #[test]
    fn services_that_mount_the_directory_are_found_by_reading_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        write(
            &root,
            &[
                (
                    "compose.yaml",
                    "services:\n  app:\n    volumes: ['.:${DIR:-/app}']\n  \
                     web:\n    volumes: ['./web:/w']\n  db:\n    volumes: ['data:/d']\n  \
                     late: {image: x}\n  far:\n    volumes: ['.:${UNKNOWN}']\n",
                ),
                (
                    "compose.override.yaml",
                    "services: {late: {volumes: ['./api:/api']}}",
                ),
                ("compose.dev.yaml", "services: {app: {volumes: ['.:/dev']}}"),
                ("api/a.php", ""),
                ("web/a.php", ""),
                (
                    "docker/docker-compose.yml",
                    "services: {php: {volumes: ['../api:/srv']}}",
                ),
                ("other/local.yaml", "services: {no: {volumes: ['.:/x']}}"),
            ],
        );
        assert_eq!(ids(&root, ""), ["::app", "::far", ":compose.dev.yaml:app"]);
        assert_eq!(
            ids(&root, "api"),
            [
                "::app",
                "::late",
                "::far",
                ":compose.dev.yaml:app",
                "docker::php"
            ]
        );
        assert_eq!(ids(&root, "web")[..2], ["::app", "::web"]);
        // 開いているプロジェクトの外の Compose のファイルは使わない。
        assert_eq!(services(&root.join("api"), &root.join("api")), []);

        let found = services(&root, &root.join("api"));
        assert_eq!(found[0].start, "docker compose up -d app");
        assert_eq!(
            found[3].compose.join(" "),
            "docker compose -f compose.yaml -f compose.dev.yaml"
        );
        assert_eq!(found[4].name, "php (docker)");
        assert_eq!(found[4].start, "cd docker && docker compose up -d php");
    }

    #[test]
    fn paths_are_translated_both_ways() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let at = |path: &str| root.join(path);
        for path in ["api/tests", "lib/src", "other", "api/hidden", "api/cache"] {
            fs::create_dir_all(at(path)).unwrap();
        }
        let app = connected(
            &at("api"),
            &[
                (&root, "/srv/app/"),
                (&at("lib"), "/lib"),
                (&at("other"), "/srv/app/api/hidden"),
                (Path::new(""), "/srv/app/api/cache"),
            ],
        )
        .unwrap();
        for (local, remote) in [
            ("api", "/srv/app/api"),
            ("api/tests/a b.php", "/srv/app/api/tests/a b.php"),
            // 2 つの所に見えるもの。
            ("lib/src", "/srv/app/lib/src"),
            ("other/x", "/srv/app/api/hidden/x"),
        ] {
            assert_eq!(app.to_container(&at(local)).as_deref(), Some(remote));
            assert_eq!(app.to_local(remote), Some(at(local)), "{remote}");
        }
        assert_eq!(app.to_local("/lib/src/a.php"), Some(at("lib/src/a.php")));
        assert_eq!(app.to_local("/srv/app/other/x"), Some(at("other/x")));
        // ほかのマウントに隠れているか、手元にないもの。
        assert_eq!(app.to_container(&at("api/hidden/a")), None);
        assert_eq!(app.to_container(&at("api/cache/a")), None);
        assert_eq!(app.to_local("/srv/app/api/cache/a"), None);
        assert_eq!(app.to_local("/srv/application/a"), None);
        assert_eq!(app.to_local("/usr/lib/a"), None);
        assert_eq!(
            app.mappings(),
            [
                ("/srv/app".to_owned(), root.clone()),
                ("/srv/app/lib".to_owned(), at("lib")),
                ("/srv/app/api/hidden".to_owned(), at("other")),
            ]
        );
        assert!(connected(&at("api"), &[(&at("lib"), "/lib")]).is_err());
        assert!(connected(&at("api"), &[]).is_err());

        let whole = connected(&at("api"), &[(&root, "/")]).unwrap();
        assert_eq!(whole.to_container(&at("api")).as_deref(), Some("/api"));
        assert_eq!(whole.to_container(&root).as_deref(), Some("/"));
        assert_eq!(whole.to_local("/api/x"), Some(at("api/x")));
        assert_eq!(inside("/ab", "/a"), None);
    }

    #[test]
    fn commands_keep_every_word_and_stay_on_one_line() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let app = connected(&root, &[(&root, "/a b")]).unwrap();
        let line = app
            .command(&["php", "it's $HOME"], Path::new("/tmp/r 1"))
            .unwrap();
        assert!(!line.contains('\n'));
        assert!(line.contains("exec -T -w '/a b' app sh -c "), "{line}");
        assert!(line.ends_with(r"php 'it'\''s $HOME'"), "{line}");
        let words = app.program(&[("A", "b c")], &["php"]).unwrap();
        assert!(words.windows(2).any(|pair| pair == ["-e", "A=b c"]));
    }
}
