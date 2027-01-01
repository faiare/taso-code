//! テストを、Docker Compose のコンテナの中で動かす流れ。
//!
//! `docker` は、頼まれたことを `docker-calls` に書き、`exec` のコマンドを手元で動かすだけのシェル
//! スクリプト。本物の `docker` は、`test_runs/tool_tests.rs` と、下の `#[ignore]` のテストで確かめる。

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;

use gpui_kit::TestAppContext;

use super::running::click_label;
use super::shortcuts::wait_notice;
use super::testing::wait_status;
use super::{Dir, Win, keep_restricted, open_trusted, start, start_with, wait_for};
use crate::child_process::tests::{wait_for_pids, wait_until_gone};
use crate::lsp::tests::OnlyServers;
use crate::windows::{self, RevokeTrust, RunAllTests};

const SOURCE: &str = r"<?php
class CalcTest extends TestCase
{
    public function test_adds(): void {}
    public function test_fails(): void
    {
        $this->assertSame(1, 2);
    }
}
";

const COMPOSE: &str = "services:\n  app:\n    volumes: ['.:/srv/app']\n";

/// 結果を、コンテナの中のパスで書く。手元で動かしたら、`test_adds` だけを書く。
/// `slow` があれば、止められるまで待つ（`sleep` だけが先に止まっても、続きを書かない）。
const PHPUNIT: &str = r###"#!/bin/sh
case "$2" in php://fd/3) in=1; exec 5>&3 ;; *) in=; exec 5>>"$2" ;; esac
hint="locationHint='php_qn:///srv/app/tests/CalcTest.php::\\CalcTest::"
printf '%s\n' "##teamcity[testStarted name='test_adds' ${hint}test_adds']" >&5
printf '%s\n' "##teamcity[testFinished name='test_adds' duration='12']" >&5
echo .
[ -n "$in" ] || exit 0
if [ -e slow ]; then
  echo $$ > tmp; mv tmp pids; while :; do sleep 60; done
fi
printf '%s\n' "##teamcity[testStarted name='test_fails' ${hint}test_fails']" >&5
printf '%s\n' "##teamcity[testFailed name='test_fails' message='1 is not 2' details='/srv/app/tests/CalcTest.php:7|n']" >&5
printf '%s\n' "##teamcity[testFinished name='test_fails' duration='3']" >&5
exit 1
"###;

const DOCKER: &str = r#"#!/bin/sh
echo "$@" >> docker-calls
shift
case "$1" in
config) printf '{"services":{"app":{"volumes":[{"type":"bind","source":"%s","target":"/srv/app"}]}}}' "$PWD" ;;
ps) cat running 2>/dev/null; exit 0 ;;
exec) while [ "$1" != app ]; do shift; done; shift; exec "$@" ;;
esac
"#;

fn put_script(dir: &Dir, name: &str, script: &str) {
    dir.write(name, script);
    fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o755)).unwrap();
}

fn project() -> Dir {
    let project = Dir::with_files(&[
        ("tests/CalcTest.php", SOURCE),
        ("phpunit.xml", ""),
        ("compose.yaml", COMPOSE),
        ("running", "db\napp\n"),
    ]);
    put_script(&project, "vendor/bin/phpunit", PHPUNIT);
    project
}

/// 偽の `docker` だけが見つかるシェルで始める。
fn start_with_docker(cx: &mut TestAppContext, data: &Dir) {
    put_script(data, "bin/docker", DOCKER);
    let path = format!("{}:/usr/bin:/bin", data.join("bin").display());
    start_with(cx, &data.path, vec![("PATH".into(), path)]);
    cx.update(|cx| cx.set_global(OnlyServers(&[])));
}

fn run_all(cx: &mut TestAppContext, window: Win) {
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(RunAllTests), cx);
    });
}

/// 動かす場所のメニューから `name` を選ぶ。
#[track_caller]
fn choose_place(cx: &mut TestAppContext, window: Win, name: &str) {
    window.click(cx, "test-place");
    click_label(cx, window, name);
}

/// 場所を選んでいない間は手元で動かし、1 度だけ知らせる。知らせのボタンだけで、コンテナに替わる。
#[gpui_kit::test]
fn tests_move_into_the_only_container_with_one_click(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    start_with_docker(cx, &data);
    let window = open_trusted(cx, &project.path);
    run_all(cx, window);
    wait_status(cx, window, "失敗 0、成功 1、スキップ 0（");
    assert!(!project.join("docker-calls").exists());
    window.wait_label(cx, "test-place", "手元");

    window.click(cx, "notice-action");
    wait_status(cx, window, "失敗 1、成功 1、スキップ 0（");
    window.wait_label(cx, "test-place", "app");
    assert!(
        project
            .read("docker-calls")
            .contains("compose exec -T -w /srv/app app sh -c ")
    );
    // 中のパスは、手元のファイルの行になる。
    click_label(cx, window, "test_fails、失敗、3 ms");
    window.wait_for_label(cx, "7 行、1 列");
    let place = project.join("tests/CalcTest.php");
    let message = format!("1 is not 2\n\n{}:7", place.display());
    window.wait_label(cx, "test-message", &message);
    // コンテナの中のファイルも、プロジェクトの中のファイルも増えない。
    assert!(!project.join("php:").exists());

    // 選んだものは、メニューで戻せる。もう知らせない。
    let calls = project.read("docker-calls");
    choose_place(cx, window, "手元");
    window.wait_label(cx, "test-place", "手元");
    run_all(cx, window);
    wait_status(cx, window, "失敗 0、成功 1、スキップ 0（");
    assert_eq!(project.read("docker-calls"), calls);
}

#[gpui_kit::test]
fn a_container_that_is_not_running_is_not_started(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    project.write("running", "db\n");
    start_with_docker(cx, &data);
    let window = open_trusted(cx, &project.path);
    window.toggle_tool(cx, "tests");
    choose_place(cx, window, "app");
    run_all(cx, window);
    wait_notice(cx, window, "コンテナ「app」が動いていません");
    wait_notice(cx, window, "docker compose up -d app");
    let calls = project.read("docker-calls");
    assert_eq!(calls.lines().count(), 2, "{calls}");

    // 選んだサービスがなくなったら、手元で動かさずに知らせる。
    project.write("compose.yaml", "services: {}\n");
    run_all(cx, window);
    wait_notice(cx, window, "Compose のファイルに見つかりません");
}

#[gpui_kit::test]
fn a_missing_docker_is_reported(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    let path = data.join("bin").display().to_string();
    // `sh` と `env` は絶対パスで呼ぶので、ほかは見つからなくてよい。
    start_with(cx, &data.path, vec![("PATH".into(), path)]);
    cx.update(|cx| cx.set_global(OnlyServers(&[])));
    let window = open_trusted(cx, &project.path);
    window.toggle_tool(cx, "tests");
    choose_place(cx, window, "app");
    run_all(cx, window);
    wait_notice(cx, window, "docker が見つかりません");
}

/// 選んだ場所は、開き直しても残る。プロジェクトの中には書かない。
#[gpui_kit::test]
fn the_choice_is_kept_outside_of_the_project(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    start_with_docker(cx, &data);
    let window = open_trusted(cx, &project.path);
    window.toggle_tool(cx, "tests");
    choose_place(cx, window, "app");
    wait_for(cx, "保存", |_| data.join("test-places").exists());
    assert!(data.read("test-places").contains("::app"));
    assert!(!project.join("docker-calls").exists());
}

#[gpui_kit::test]
fn restricted_projects_do_not_call_docker(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    start_with_docker(cx, &data);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = super::wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    window.toggle_tool(cx, "tests");
    choose_place(cx, window, "app");
    run_all(cx, window);
    wait_notice(cx, window, "制限モードではテストを実行できません");
    cx.run_until_parked();
    assert!(!project.join("docker-calls").exists());
}

#[gpui_kit::test]
fn stopping_keeps_the_results_from_the_container(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    project.write("slow", "");
    start_with_docker(cx, &data);
    let window = open_trusted(cx, &project.path);
    window.toggle_tool(cx, "tests");
    choose_place(cx, window, "app");
    run_all(cx, window);
    let pids = project.join("pids");
    wait_for(cx, "プロセスの番号", |_| pids.exists());
    let pids = wait_for_pids(&pids);
    window.wait_for_label(cx, "test_adds、成功、12 ms");
    window.click(cx, "stop-tests");
    wait_status(cx, window, "停止しました（失敗 0、成功 1、スキップ 0）");
    wait_until_gone(&pids);
}

/// `TASO_DOCKER_TOOLS` の `plain` の中で、終わらないテストを動かしてから `end` を行い、コンテナの中に
/// 何も残らず、コンテナは動いたままなのを確かめる。
#[track_caller]
fn ends_in_a_real_container(cx: &mut TestAppContext, end: impl FnOnce(&mut TestAppContext, Win)) {
    let tools = std::env::var_os("TASO_DOCKER_TOOLS").expect("TASO_DOCKER_TOOLS");
    let plain = fs::canonicalize(tools).unwrap().join("plain");
    let app = tempfile::Builder::new()
        .prefix("Slow")
        .tempdir_in(plain.as_path());
    let app = Dir::new(app.unwrap());
    let mark = app.path.file_name().unwrap().to_str().unwrap().to_owned();
    app.write(
        "SlowTest.php",
        "<?php\nclass SlowTest extends PHPUnit\\Framework\\TestCase {\n  \
         public function test_first(): void { $this->assertTrue(true); }\n  \
         public function test_slow(): void { exec('sleep 97'); }\n}\n",
    );
    app.write("phpunit.xml", "<phpunit><testsuites><testsuite name=\"a\"><directory>.</directory></testsuite></testsuites></phpunit>");
    app.write("compose.yaml", &format!(
        "name: taso-173d-plain\nservices:\n  app:\n    image: x\n    volumes: ['.:/srv/my app/{mark}']\n"
    ));
    let vendor = plain.join("apps/phpunit12/vendor");
    let copied = Command::new("cp")
        .arg("-R")
        .args([&vendor, &app.path])
        .status();
    assert!(copied.unwrap().success());

    let count = |pattern: &str| -> usize {
        let list = "for p in /proc/[0-9]*; do tr '\\0' ' ' <$p/cmdline; readlink $p/cwd; done 2>/dev/null; true";
        let output = Command::new("docker")
            .args(["exec", "taso-173d-plain-app-1", "sh", "-c", list])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8_lossy(&output.stdout)
            .matches(pattern)
            .count()
    };
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| cx.set_global(OnlyServers(&[])));
    let window = open_trusted(cx, &app.path);
    window.toggle_tool(cx, "tests");
    choose_place(cx, window, "app");
    run_all(cx, window);
    // 終わった分は、途中でも出る。
    wait_for(cx, "途中の結果", |cx| {
        window
            .label(cx, "test-status")
            .is_some_and(|label| label.contains("実行中（失敗 0、成功 1"))
    });
    wait_for(cx, "コンテナの中のプロセス", |_| {
        count(&mark) > 0 && count("sleep 97") > 0
    });
    end(cx, window);
    wait_for(cx, "コンテナの中のプロセスの終わり", |_| {
        count(&mark) == 0
    });
}

#[gpui_kit::test]
#[ignore = "docker と TASO_DOCKER_TOOLS を使う"]
fn stopping_ends_the_tests_in_the_container(cx: &mut TestAppContext) {
    ends_in_a_real_container(cx, |cx, window| window.click(cx, "stop-tests"));
}

#[gpui_kit::test]
#[ignore = "docker と TASO_DOCKER_TOOLS を使う"]
fn closing_the_project_ends_the_tests_in_the_container(cx: &mut TestAppContext) {
    ends_in_a_real_container(cx, |cx, window| {
        window.frame(cx, |window, _| window.remove_window());
        cx.run_until_parked();
    });
}

#[gpui_kit::test]
#[ignore = "docker と TASO_DOCKER_TOOLS を使う"]
fn quitting_ends_the_tests_in_the_container(cx: &mut TestAppContext) {
    ends_in_a_real_container(cx, |cx, _| cx.quit());
}

#[gpui_kit::test]
#[ignore = "docker と TASO_DOCKER_TOOLS を使う"]
fn revoking_trust_ends_the_tests_in_the_container(cx: &mut TestAppContext) {
    ends_in_a_real_container(cx, |cx, window| {
        window.frame(cx, |window, cx| {
            window.dispatch_action(Box::new(RevokeTrust), cx);
        });
        cx.run_until_parked();
    });
}
