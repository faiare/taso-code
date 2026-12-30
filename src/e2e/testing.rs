//! テストを行の左のボタン・キー・ツールウィンドウから実行し、結果から行へ移る流れ。
//!
//! 道具は、頼まれた引数を `calls` に書き、`TeamCity` の形の結果を書くだけのシェルスクリプト。本物の
//! 道具は、`test_runs/tool_tests.rs` で確かめる。

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use gpui_kit::{MouseButton, TestAppContext};

use super::debugging::click_mark;
use super::running::click_label;
use super::shortcuts::{macos_key, wait_notice};
use super::{Dir, Win, keep_restricted, open_file, open_trusted, start, wait_for, workbench};
use crate::child_process::tests::{wait_for_pids, wait_until_gone};
use crate::lsp::tests::OnlyServers;
use crate::windows::{
    self, DebugTestAtCursor, RerunFailedTests, RevokeTrust, RunAllTests, RunFileTests,
    RunTestAtCursor,
};

const FILE: &str = "CalcTest.php";

const SOURCE: &str = r"<?php
class CalcTest extends TestCase
{
    public function test_adds(): void
    {
        $this->assertSame(2, 1 + 1);
    }

    public function test_fails(): void
    {
        $this->assertSame(1, 2);
    }
}
";

/// `--filter` に名前があるものだけ（なければすべて）の結果を書く。
const PHPUNIT: &str = r###"#!/bin/sh
echo "$@" >> calls
report=$2
hint="locationHint='php_qn://$PWD/CalcTest.php::\\CalcTest::"
case "$*" in *--filter*test_fails*) ;; *)
  printf '%s\n' "##teamcity[testStarted name='test_adds' ${hint}test_adds']" >> "$report"
  printf '%s\n' "##teamcity[testFinished name='test_adds' duration='12']" >> "$report"
esac
if [ -e slow ]; then
  echo $$ > tmp; mv tmp pids; sleep 60; true
fi
case "$*" in *--filter*test_adds*) exit 0 ;; esac
printf '%s\n' "##teamcity[testStarted name='test_fails' ${hint}test_fails']" >> "$report"
printf '%s\n' "##teamcity[testFailed name='test_fails' message='1 is not 2' details='$PWD/CalcTest.php:11|n']" >> "$report"
printf '%s\n' "##teamcity[testFinished name='test_fails' duration='3']" >> "$report"
exit 1
"###;

fn project() -> Dir {
    let project = Dir::with_files(&[
        (FILE, SOURCE),
        ("phpunit.xml", ""),
        ("vendor/bin/phpunit", PHPUNIT),
    ]);
    let script = project.join("vendor/bin/phpunit");
    fs::set_permissions(script, fs::Permissions::from_mode(0o755)).unwrap();
    project
}

/// 言語サーバーのダウンロードを尋ねられないようにして始める。
fn start_without_servers(cx: &mut TestAppContext, data: &Dir) {
    start(cx, &data.path);
    cx.update(|cx| cx.set_global(OnlyServers(&[])));
}

/// テストのファイルを開き、実行のボタンが出るのを待つ。
#[track_caller]
fn open_tests(cx: &mut TestAppContext, window: Win, project: &Dir) {
    open_file(cx, window, project, FILE);
    wait_lines(cx, window, &[2, 4, 9]);
}

#[track_caller]
fn wait_lines(cx: &mut TestAppContext, window: Win, lines: &[u32]) {
    let workbench = workbench(cx, window).unwrap();
    wait_for(cx, &format!("実行のボタン {lines:?}"), |cx| {
        cx.update(|cx| workbench.read(cx).test_lines(cx)) == lines
    });
}

#[track_caller]
pub(super) fn wait_status(cx: &mut TestAppContext, window: Win, text: &str) {
    wait_for(cx, &format!("テストの状態「{text}」"), |cx| {
        window
            .label(cx, "test-status")
            .is_some_and(|label| label.starts_with(text))
    });
}

fn last_call(project: &Dir) -> String {
    let calls = project.read("calls");
    let last = calls.lines().last().unwrap().split_once(' ').unwrap().1;
    // 結果のファイルの場所は、毎回変わる。
    last.split_once(' ').map_or("", |(_, rest)| rest).to_owned()
}

#[gpui_kit::test]
fn tests_run_from_the_gutter_and_failures_lead_to_their_line(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    start_without_servers(cx, &data);
    let window = open_trusted(cx, &project.path);
    open_tests(cx, window, &project);

    // 1 つだけ。
    click_mark(cx, window, 4, MouseButton::Left);
    wait_status(cx, window, "失敗 0、成功 1、スキップ 0（");
    assert!(window.tool_open(cx, "tests"));
    assert_eq!(
        last_call(&project),
        "--filter /(^CalcTest::test_adds( with data set .*)?)$/ CalcTest.php"
    );
    // 通ったものは、書いた行へ移る。
    click_label(cx, window, "test_adds、成功、12 ms");
    window.wait_for_label(cx, "4 行、1 列");

    // ファイルのすべて。失敗したものは、失敗した行へ移り、理由を見せる。
    macos_key(cx, window, "ctrl-shift-r", RunTestAtCursor);
    wait_for(cx, "カーソルの位置の実行", |_| {
        project.read("calls").lines().count() == 2
    });
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(RunFileTests), cx);
    });
    wait_status(cx, window, "失敗 1、成功 1、スキップ 0（");
    assert_eq!(last_call(&project), "CalcTest.php");
    window.wait_for_label(cx, "CalcTest、失敗、15 ms");
    click_label(cx, window, "test_fails、失敗、3 ms");
    window.wait_for_label(cx, "11 行、1 列");
    let place = project.join(FILE);
    window.wait_label(
        cx,
        "test-message",
        &format!("1 is not 2\n\n{}:11", place.display()),
    );

    // 失敗したものだけ。
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(RerunFailedTests), cx);
    });
    wait_status(cx, window, "失敗 1、成功 0、スキップ 0（");
    assert!(last_call(&project).contains("CalcTest::test_fails"));

    // プロジェクトのすべて。
    window.click(cx, "run-all-tests");
    wait_status(cx, window, "失敗 1、成功 1、スキップ 0（");
    assert_eq!(last_call(&project), "");
}

#[gpui_kit::test]
fn buttons_follow_edits_and_the_edited_text_is_what_runs(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    start_without_servers(cx, &data);
    let window = open_trusted(cx, &project.path);
    open_tests(cx, window, &project);
    window.input(cx, "// first\n");
    wait_lines(cx, window, &[3, 5, 10]);

    // ブレークポイントを置いた行は、その印を出し、クリックで消せる。
    click_mark(cx, window, 6, MouseButton::Left);
    assert!(!project.join("calls").exists());
    click_mark(cx, window, 5, MouseButton::Left);
    wait_status(cx, window, "失敗 0、成功 1、スキップ 0（");
    assert!(project.read(FILE).starts_with("// first\n"));
}

#[gpui_kit::test]
fn restricted_projects_only_tell_why_tests_do_not_run(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    start_without_servers(cx, &data);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = super::wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    open_tests(cx, window, &project);
    click_mark(cx, window, 4, MouseButton::Left);
    wait_notice(cx, window, "制限モードではテストを実行できません");
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(RunAllTests), cx);
    });
    cx.run_until_parked();
    assert!(!project.join("calls").exists());
    assert!(!window.tool_open(cx, "tests"));
}

/// 終わらないテストを動かしてから `end` を行い、プロセスが残らないことを確かめる。
#[track_caller]
fn stops_the_tests(cx: &mut TestAppContext, end: impl FnOnce(&mut TestAppContext, Win)) {
    let (project, data) = (project(), Dir::empty());
    project.write("slow", "");
    start_without_servers(cx, &data);
    let window = open_trusted(cx, &project.path);
    window.toggle_tool(cx, "tests");
    window.click(cx, "run-all-tests");
    let pids = project.join("pids");
    wait_for(cx, "プロセスの番号", |_| pids.exists());
    let pids = wait_for_pids(&pids);
    // 動いている間も、終わった分は出る。
    end(cx, window);
    wait_until_gone(&pids);
}

#[gpui_kit::test]
fn stopping_keeps_the_results_so_far(cx: &mut TestAppContext) {
    stops_the_tests(cx, |cx, window| {
        window.click(cx, "stop-tests");
        wait_status(cx, window, "停止しました（失敗 0、成功 1、スキップ 0）");
    });
}

#[gpui_kit::test]
fn closing_the_project_ends_the_tests(cx: &mut TestAppContext) {
    stops_the_tests(cx, |cx, window| {
        window.frame(cx, |window, _| window.remove_window());
        cx.run_until_parked();
    });
}

#[gpui_kit::test]
fn quitting_ends_the_tests(cx: &mut TestAppContext) {
    stops_the_tests(cx, |cx, _| cx.quit());
}

#[gpui_kit::test]
fn revoking_trust_ends_the_tests(cx: &mut TestAppContext) {
    stops_the_tests(cx, |cx, window| {
        window.frame(cx, |window, cx| {
            window.dispatch_action(Box::new(RevokeTrust), cx);
        });
        cx.run_until_parked();
    });
}

/// アダプタは入れていないので、ダウンロードを尋ねるところまで。その先は
/// `debugger/session_tests/test_frameworks.rs` で確かめる。
#[gpui_kit::test]
fn a_test_is_handed_to_the_debugger(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    start_without_servers(cx, &data);
    let window = open_trusted(cx, &project.path);
    open_tests(cx, window, &project);
    click_mark(cx, window, 4, MouseButton::Left);
    wait_status(cx, window, "失敗 0、成功 1、スキップ 0（");
    click_label(cx, window, "test_adds、成功、12 ms");
    window.wait_for_label(cx, "4 行、1 列");
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(DebugTestAtCursor), cx);
    });
    window.wait_for_label(cx, "ダウンロード");
    assert_eq!(project.read("calls").lines().count(), 1);
}
