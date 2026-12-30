use std::process::Command;

use gpui_kit::TestAppContext;

use super::{Case, conforms, plan, project, tools};

const PHP: &str = r"<?php
function add(int $a, int $b): int {
    $sum = $a + $b;
    return $sum;
}
echo add(1, 2);
";
pub(super) const PHP_DEBUG: Option<&str> = Some("php-debug/files");

/// Xdebug を入れた PHP のコマンド。
pub(super) fn php_command() -> Vec<String> {
    let php = std::env::var("TASO_DEBUG_PHP")
        .unwrap_or_else(|_| "/opt/homebrew/opt/php@8.5/bin/php".into());
    let xdebug = tools().join("xdebug/php85/xdebug-3.5.3/modules/xdebug.so");
    let extension = format!("-dzend_extension={}", xdebug.display());
    vec![php, "-n".into(), extension]
}

#[gpui_kit::test]
#[ignore = "php-debug・Xdebug・PHP・Node.js を使う"]
fn script(cx: &mut TestAppContext) {
    let (_temp, source) = project("main.php", PHP);
    let command = php_command().join(" ");
    let values = [
        ("mode", "script"),
        ("program", "main.php"),
        ("php", &command),
    ];
    let case = Case {
        plan: plan("php", &source, PHP_DEBUG, &values),
        source,
        argument: ("$a", "1"),
        sum: ("$sum", "3"),
        after_start: None,
    };
    conforms(cx, case);
}

/// コンテナの中のように、PHP から見たパスが違うプロジェクトにつなぐ。
#[gpui_kit::test]
#[ignore = "php-debug・Xdebug・PHP・Node.js を使う"]
fn listening_with_mapped_paths(cx: &mut TestAppContext) {
    let (_temp, source) = project("main.php", PHP);
    let (_remote, remote) = project("main.php", PHP);
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap()
        .port()
        .to_string();
    let mapping = format!("{}=.", remote.parent().unwrap().display());
    let values = [("port", &*port), ("mappings", &*mapping)];
    let words = php_command();
    let mut command = Command::new(&words[0]);
    command
        .args(&words[1..])
        .args(["-dxdebug.mode=debug", "-dxdebug.start_with_request=yes"])
        .arg(format!("-dxdebug.client_port={port}"))
        .arg(&remote);
    let case = Case {
        plan: plan("php", &source, PHP_DEBUG, &values),
        source,
        argument: ("$a", "1"),
        sum: ("$sum", "3"),
        after_start: Some(command),
    };
    conforms(cx, case);
}
