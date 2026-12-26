//! キー操作（編集・行へ移動・整形・検索・ツールウィンドウ）を、画面から行う流れ。
//!
//! 言語サーバーを起動しない種類のファイル（`.py`・`.yaml`・`.txt`）を使う。言語サーバーが要る
//! ものは、偽の php-taso-lsp（`lsp::tests::FakePhpServer`）を使う。

use std::fs;
use std::ops::Range;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::AnyInputState;
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _};
use gpui_kit::{Action, Modifiers, Role, TestAppContext};
use serde_json::{Value, json};

use super::{
    Dir, Win, element_id, keep_restricted, open_file, open_trusted, secondary, start, wait_for,
    wait_for_project_window,
};
use crate::lsp::tests::{FakePhpServer, logged};
use crate::settings::Settings;
use crate::settings::formatting::Method;
use crate::windows::{self, RecentFiles, SearchEverywhere, ToggleGit, ToggleProject};
use crate::workbench::tests::language_servers;

/// `macos` なら前の、ほかは後のキー。
fn key(macos: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        macos
    } else {
        other
    }
}

/// macOS はキー `macos` を押し、キーのないほかの OS では `action` を直接送る。
pub(super) fn macos_key(cx: &mut TestAppContext, window: Win, macos: &str, action: impl Action) {
    if cfg!(target_os = "macos") {
        window.press(cx, macos);
    } else {
        window.frame(cx, |window, cx| {
            window.dispatch_action(Box::new(action), cx);
        });
        cx.run_until_parked();
    }
}

/// `files` を置いたプロジェクトを、信頼して開く。
fn project(cx: &mut TestAppContext, files: &[(&str, &str)]) -> (Dir, Dir, Win) {
    let project = Dir::with_files(files);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    (project, data, window)
}

/// Shift を 2 度続けて押して離す。
pub(super) fn double_shift(cx: &mut TestAppContext, window: Win) {
    window.frame(cx, |window, cx| {
        for _ in 0..2 {
            window.change_modifiers(Modifiers::shift(), cx);
            window.change_modifiers(Modifiers::default(), cx);
        }
    });
    cx.run_until_parked();
}

/// どこでも検索をキー（macOS は ⌘⇧O）で開いて、出るのを待つ。
#[track_caller]
pub(super) fn open_search(cx: &mut TestAppContext, window: Win) {
    macos_key(cx, window, "cmd-shift-o", SearchEverywhere);
    window.wait(cx, "command");
}

/// 検索に出ている結果の名前（出ている順）。
pub(super) fn results(cx: &mut TestAppContext, window: Win) -> Vec<String> {
    let command = element_id("command");
    window.frame(cx, |window, _| {
        window
            .elements()
            .iter()
            .filter(|element| {
                element.role() == Some(Role::ListBoxOption) && element.path().contains(&command)
            })
            .filter_map(|element| element.label().map(str::to_owned))
            .collect()
    })
}

/// 検索の先頭の結果が `name` になるのを待つ。
#[track_caller]
pub(super) fn wait_first_result(cx: &mut TestAppContext, window: Win, name: &str) {
    wait_for(cx, &format!("先頭の結果「{name}」"), |cx| {
        results(cx, window)
            .first()
            .is_some_and(|first| first == name)
    });
}

/// `name` を含む知らせが出るまで待つ。
#[track_caller]
pub(super) fn wait_notice(cx: &mut TestAppContext, window: Win, text: &str) {
    if !window.tool_open(cx, "notifications") {
        window.toggle_tool(cx, "notifications");
    }
    wait_for(cx, &format!("「{text}」の知らせ"), |cx| {
        window.frame(cx, |window, _| {
            window.elements().iter().any(|element| {
                element.role() == Some(Role::ListItem)
                    && element.label().is_some_and(|label| label.contains(text))
            })
        })
    });
}

// ---- 編集操作 ----

#[gpui_kit::test]
fn each_editing_key_changes_the_text_and_one_undo_restores_it(cx: &mut TestAppContext) {
    const LINES: &str = "a = 1\nb = 2\n";
    // (ファイル, 中身, 前もって押すキー, キー, 期待する中身)
    let cases: [(&str, &str, &[&str], String, &str); 6] = [
        (
            "complete.py",
            "if x\ny = 1\n",
            &[],
            secondary("shift-enter"),
            "if x:\n    \ny = 1\n",
        ),
        ("comment.py", LINES, &[], secondary("/"), "# a = 1\nb = 2\n"),
        (
            "duplicate.py",
            LINES,
            &[],
            secondary("d"),
            "a = 1\na = 1\nb = 2\n",
        ),
        (
            "delete.py",
            LINES,
            &[],
            key("cmd-backspace", "ctrl-shift-k").to_owned(),
            "b = 2\n",
        ),
        (
            "down.py",
            LINES,
            &[],
            "alt-shift-down".to_owned(),
            "b = 2\na = 1\n",
        ),
        (
            "up.py",
            LINES,
            &["down"],
            "alt-shift-up".to_owned(),
            "b = 2\na = 1\n",
        ),
    ];
    let files: Vec<_> = cases.iter().map(|case| (case.0, case.1)).collect();
    let (project, _data, window) = project(cx, &files);

    for (name, before, setup, keys, after) in &cases {
        open_file(cx, window, &project, name);
        for setup in *setup {
            window.press(cx, setup);
        }

        window.press(cx, keys);
        assert_eq!(
            window.editor_text(cx).as_deref(),
            Some(*after),
            "{name} で {keys}"
        );

        window.press(cx, &secondary("z"));
        assert_eq!(
            window.editor_text(cx).as_deref(),
            Some(*before),
            "{name} で {keys} を取り消す"
        );
    }
}

#[gpui_kit::test]
fn the_selection_grows_and_shrinks_without_trusting_the_project(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("main.rs", "f(値, b);\ng();\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let before = cx.windows();
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(cx, &before);
    keep_restricted(cx, window);
    open_file(cx, window, &project, "main.rs");
    window.press(cx, "right");
    window.press(cx, "right");

    window.press(cx, "alt-up");
    window.wait_label(cx, "selection-size", "1 文字、1 行を選択");
    window.press(cx, "alt-up");
    window.wait_label(cx, "selection-size", "4 文字、1 行を選択");
    window.press(cx, "alt-down");
    window.wait_label(cx, "selection-size", "1 文字、1 行を選択");

    window.input(cx, "a");
    window.wait_editor(cx, "f(a, b);\ng();\n");
}

#[gpui_kit::test]
fn editing_keys_leave_the_text_alone_while_the_find_field_has_focus(cx: &mut TestAppContext) {
    const TEXT: &str = "if x\nb = 2\n";
    let (project, _data, window) = project(cx, &[("main.py", TEXT)]);
    open_file(cx, window, &project, "main.py");

    window.press(cx, &secondary("f"));
    wait_for(cx, "検索欄にフォーカスが移るの", |cx| {
        window.editor_text(cx).is_none()
            && window.frame(cx, |window, cx| window.focused(cx).is_some())
    });
    for keys in [
        secondary("shift-enter"),
        secondary("/"),
        secondary("d"),
        key("cmd-backspace", "ctrl-shift-k").to_owned(),
        "alt-shift-down".to_owned(),
        "alt-shift-up".to_owned(),
        "alt-up".to_owned(),
        "alt-down".to_owned(),
        key("cmd-alt-l", "ctrl-alt-l").to_owned(),
    ] {
        window.press(cx, &keys);
        assert!(
            window.editor_text(cx).is_none(),
            "{keys} でエディタに移った"
        );
    }

    window.press(cx, "escape");

    window.wait_editor(cx, TEXT);
    assert_eq!(project.read("main.py"), TEXT);
}

// ---- 行へ移動 ----

#[gpui_kit::test]
fn go_to_line_moves_the_cursor_to_the_typed_line_and_column(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx, &[("note.txt", "one\ntwo\nthree\n")]);
    open_file(cx, window, &project, "note.txt");

    window.press(cx, key("cmd-l", "ctrl-g"));
    window.wait(cx, "ok");
    window.input(cx, "3:2");
    window.press(cx, "enter");
    window.wait_dialog_closed(cx, "ok");
    window.input(cx, "X");

    window.wait_editor(cx, "one\ntwo\ntXhree\n");
}

// ---- 整形 ----

const YAML: &str = "key: value   \nother: 1";
const YAML_TIDIED: &str = "key: value\nother: 1\n";

/// `node_modules/.bin/prettier` に、`body` を行う `sh` のスクリプトを置く。
fn fake_prettier(project: &Dir, body: &str) {
    fake_program(project, "node_modules/.bin/prettier", body);
}

/// `relative` に、`body` を行う `sh` のスクリプトを置く。
pub(super) fn fake_program(project: &Dir, relative: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    project.write(relative, &format!("#!/bin/sh\n{body}\n"));
    fs::set_permissions(project.join(relative), fs::Permissions::from_mode(0o755))
        .expect("make the program executable");
}

pub(super) fn reformat(cx: &mut TestAppContext, window: Win) {
    window.press(cx, key("cmd-alt-l", "ctrl-alt-l"));
}

#[gpui_kit::test]
fn reformat_uses_the_prettier_of_the_project_and_can_be_undone(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx, &[("main.yaml", YAML)]);
    fake_prettier(&project, "tr a-z A-Z");
    open_file(cx, window, &project, "main.yaml");

    reformat(cx, window);

    window.wait_editor(cx, "KEY: VALUE   \nOTHER: 1");
    window.press(cx, &secondary("z"));
    window.wait_editor(cx, YAML);
}

#[gpui_kit::test]
fn reformat_uses_the_ruff_of_the_virtual_environment(cx: &mut TestAppContext) {
    let (project, _data, window) = project(
        cx,
        &[("main.py", "a = 1"), ("pyproject.toml", "[tool.ruff]\n")],
    );
    // 渡された引数も、結果に出す。
    fake_program(
        &project,
        ".venv/bin/ruff",
        "tr a-z A-Z\necho\necho \"# $1 ${5##*/}\"",
    );
    open_file(cx, window, &project, "main.py");

    reformat(cx, window);

    window.wait_editor(cx, "A = 1\n# format main.py\n");
}

#[gpui_kit::test]
fn in_restricted_mode_reformat_does_not_run_the_project_formatter(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("main.yaml", YAML)]);
    let marker = project.join("ran");
    fake_prettier(&project, &format!(": > '{}'\ntr a-z A-Z", marker.display()));
    let data = Dir::empty();
    start(cx, &data.path);
    let before = cx.windows();
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(cx, &before);
    keep_restricted(cx, window);
    open_file(cx, window, &project, "main.yaml");

    reformat(cx, window);

    window.wait_editor(cx, YAML_TIDIED);
    assert!(!marker.exists(), "制限モードでフォーマッタを実行した");

    // 信頼すれば同じスクリプトが動く（印ができないのは、制限モードだから）。
    window.click(cx, "trust");
    window.double_click(cx, &project.row("main.yaml"));
    window.wait_editor(cx, YAML_TIDIED);
    reformat(cx, window);
    window.wait_editor(cx, "KEY: VALUE\nOTHER: 1\n");
    assert!(marker.exists());
}

#[gpui_kit::test]
fn a_failing_formatter_leaves_the_text_and_is_reported(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx, &[("main.yaml", YAML)]);
    fake_prettier(
        &project,
        "echo half-done\necho 'prettier exploded' >&2\nexit 2",
    );
    open_file(cx, window, &project, "main.yaml");

    reformat(cx, window);

    wait_notice(cx, window, "prettier exploded");
    wait_notice(cx, window, "main.yaml を整形できません");
    assert_eq!(project.read("main.yaml"), YAML);
    window.double_click(cx, &project.row("main.yaml"));
    window.wait_editor(cx, YAML);
}

#[gpui_kit::test]
fn without_a_formatter_reformat_trims_line_ends_and_adds_the_final_newline(
    cx: &mut TestAppContext,
) {
    let (project, _data, window) = project(cx, &[("main.py", "a = 1   \nif a:\n    b = 2\t")]);
    open_file(cx, window, &project, "main.py");

    reformat(cx, window);

    window.wait_editor(cx, "a = 1\nif a:\n    b = 2\n");
}

/// 偽の php-taso-lsp（能力 `capability` を持ち、`results` を答える）を使うプロジェクト。
/// `open` を開いて、サーバーに届くまで待つ。
fn php_project(
    cx: &mut TestAppContext,
    files: &[(&str, &str)],
    open: &str,
    capability: &str,
    results: &Value,
) -> (Dir, Dir, FakePhpServer, Win) {
    let mut capabilities = json!({"positionEncoding": "utf-16", "textDocumentSync": 2});
    capabilities[capability] = json!(true);
    let php = FakePhpServer::new(&json!({"capabilities": capabilities, "results": results}));
    let (project, data, window) = project(cx, files);
    let servers = language_servers(cx, window.0);
    cx.update(|cx| servers.update(cx, |servers, _| php.serve(servers)));
    open_file(cx, window, &project, open);
    wait_for(cx, "サーバーがファイルを開くの", |_| {
        !logged(php.log(), "textDocument/didOpen").is_empty()
    });
    (project, data, php, window)
}

#[gpui_kit::test]
fn the_language_server_is_given_the_indentation_of_editorconfig(cx: &mut TestAppContext) {
    let edits = json!({"textDocument/formatting": [{
        "range": {
            "start": {"line": 1, "character": 0},
            "end": {"line": 1, "character": 0}
        },
        "newText": "\t"
    }]});
    let (_project, _data, php, window) = php_project(
        cx,
        &[
            (
                ".editorconfig",
                "root = true\n[*]\nindent_style = tab\nindent_size = 8\n",
            ),
            ("index.php", "<?php\necho 1;"),
        ],
        "index.php",
        "documentFormattingProvider",
        &edits,
    );

    reformat(cx, window);

    window.wait_editor(cx, "<?php\n\techo 1;\n");
    let asked = logged(php.log(), "textDocument/formatting");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["params"]["options"]["tabSize"], 8);
    assert_eq!(asked[0]["params"]["options"]["insertSpaces"], false);
}

/// Pint のあるプロジェクトで、言語サーバーを先に試す。偽の php-taso-lsp は `answer` を答え、
/// エディタは `expected` になる。
fn reformat_with_the_server_first(cx: &mut TestAppContext, answer: &Value, expected: &str) {
    let (project, _data, _php, window) = php_project(
        cx,
        &[("index.php", "<?php\necho 1;\n")],
        "index.php",
        "documentFormattingProvider",
        &json!({"textDocument/formatting": answer}),
    );
    // 一時ファイルを書き換える。
    fake_program(
        &project,
        "vendor/bin/pint",
        "for file; do :; done\necho '<?php // pint' > \"$file\"",
    );
    cx.update(|cx| {
        let order = [Method::LanguageServer, Method::Formatter];
        Settings::set_formatting_order(Some("php"), &order, cx);
    });

    reformat(cx, window);

    window.wait_editor(cx, expected);
}

#[gpui_kit::test]
fn the_language_server_formats_before_the_formatter_when_ordered(cx: &mut TestAppContext) {
    let edit = json!([{
        "range": {
            "start": {"line": 1, "character": 0},
            "end": {"line": 1, "character": 0}
        },
        "newText": "  "
    }]);
    reformat_with_the_server_first(cx, &edit, "<?php\n  echo 1;\n");
}

#[gpui_kit::test]
fn a_file_the_server_does_not_format_goes_to_the_next_method(cx: &mut TestAppContext) {
    reformat_with_the_server_first(cx, &Value::Null, "<?php // pint\n");
}

#[gpui_kit::test]
fn in_restricted_mode_a_chosen_formatter_is_not_run_but_told(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("main.yaml", YAML)]);
    let marker = project.join("ran");
    fake_prettier(&project, &format!(": > '{}'", marker.display()));
    let data = Dir::with_files(&[(
        "settings.json",
        r#"{"languageFormatting": {"yaml": {"order": ["formatter"], "formatter": "prettier"}}}"#,
    )]);
    start(cx, &data.path);
    let before = cx.windows();
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(cx, &before);
    keep_restricted(cx, window);
    open_file(cx, window, &project, "main.yaml");

    reformat(cx, window);

    wait_notice(cx, window, "制限モードでは使えません");
    assert!(!marker.exists(), "制限モードでフォーマッタを実行した");
}

/// 字下げを空白 4 つとするプロジェクトで、タブで字下げしたテンプレートを整形する。偽の
/// php-taso-lsp は `answer` を答え、エディタは `expected` になる。
fn reformat_template(cx: &mut TestAppContext, answer: &Value, expected: &str) {
    let (_project, _data, php, window) = php_project(
        cx,
        &[
            (
                ".editorconfig",
                "root = true\n[*]\nindent_style = space\nindent_size = 4\n",
            ),
            ("home.blade.php", "<pre>\n\ta  \n</pre>"),
        ],
        "home.blade.php",
        "documentFormattingProvider",
        &json!({"textDocument/formatting": answer}),
    );

    reformat(cx, window);

    window.wait_editor(cx, expected);
    let asked = logged(php.log(), "textDocument/formatting");
    assert_eq!(asked.len(), 1, "{asked:?}");
}

#[gpui_kit::test]
fn a_template_the_server_does_not_format_takes_the_indentation_of_editorconfig(
    cx: &mut TestAppContext,
) {
    reformat_template(cx, &Value::Null, "<pre>\n    a\n</pre>\n");
}

#[gpui_kit::test]
fn a_template_the_server_finds_well_formatted_keeps_its_indentation(cx: &mut TestAppContext) {
    reformat_template(cx, &json!([]), "<pre>\n\ta\n</pre>\n");
}

// ---- 選択範囲だけの整形 ----

/// 前面のエディタの選択を `ranges`（バイトの範囲と、カーソルが先頭にあるか）にする。
fn select(cx: &mut TestAppContext, window: Win, ranges: &[(Range<usize>, bool)]) {
    window.frame(cx, |window, cx| {
        let Some(AnyInputState::Editor(editor)) = window.focused_input(cx) else {
            panic!("エディタにフォーカスがない");
        };
        editor.update(cx, |editor, cx| editor.set_selections(ranges.to_vec(), cx));
    });
}

fn selections(cx: &mut TestAppContext, window: Win) -> Vec<(Range<usize>, bool)> {
    window.frame(cx, |window, cx| match window.focused_input(cx) {
        Some(AnyInputState::Editor(editor)) => editor.read(cx).selections(),
        _ => panic!("エディタにフォーカスがない"),
    })
}

const BLOCKS: &str = "a=1\n\nb=2\n\nc=3\n";

/// Black の代わりに、`--line-ranges` の行（なければ全体）の `=` の前後に空白を入れる。`also` は、
/// いつも一緒に変える行。
fn black_project(cx: &mut TestAppContext, also: &str) -> (Dir, Dir, Win) {
    let (project, data, window) = project(
        cx,
        &[("main.py", BLOCKS), ("pyproject.toml", "[tool.black]\n")],
    );
    fake_program(
        &project,
        ".venv/bin/black",
        &format!(
            "lines=1,99\nfor arg; do case $arg in --line-ranges=*) \
             lines=$(echo \"${{arg#*=}}\" | tr - ,);; esac; done\n\
             sed -e \"${{lines}}s/=/ = /\" {also}"
        ),
    );
    open_file(cx, window, &project, "main.py");
    (project, data, window)
}

#[gpui_kit::test]
fn reformat_with_selections_changes_only_them_and_keeps_them(cx: &mut TestAppContext) {
    let (_project, _data, window) = black_project(cx, "");
    let before = [(10..13, false), (0..3, true)];
    select(cx, window, &before);

    reformat(cx, window);

    window.wait_editor(cx, "a = 1\n\nb=2\n\nc = 3\n");
    assert_eq!(selections(cx, window), [(12..17, false), (0..5, true)]);
    window.press(cx, &secondary("z"));
    window.wait_editor(cx, BLOCKS);
    assert_eq!(selections(cx, window), before);
}

#[gpui_kit::test]
fn a_selection_whose_formatting_changes_distant_lines_is_left_alone(cx: &mut TestAppContext) {
    let (project, _data, window) = black_project(cx, "-e '1s/a/A/'");
    select(cx, window, &[(10..13, false)]);

    reformat(cx, window);

    wait_notice(cx, window, "選択範囲から離れた所も変わる");
    window.double_click(cx, &project.row("main.py"));
    window.wait_editor(cx, BLOCKS);
}

#[gpui_kit::test]
fn a_formatter_without_ranges_reports_it_unless_everything_is_selected(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx, &[("main.yaml", "a: 1\nb: 2\n")]);
    fake_prettier(&project, "tr a-z A-Z");
    open_file(cx, window, &project, "main.yaml");
    select(cx, window, &[(0..4, false)]);

    reformat(cx, window);

    wait_notice(cx, window, "Prettier は、この種類のファイルでは");
    window.double_click(cx, &project.row("main.yaml"));
    window.wait_editor(cx, "a: 1\nb: 2\n");
    select(cx, window, &[(0..9, false)]);
    reformat(cx, window);
    window.wait_editor(cx, "A: 1\nB: 2\n");
    assert_eq!(selections(cx, window), [(0..9, false)]);
}

#[gpui_kit::test]
fn without_a_formatter_reformat_tidies_only_the_selected_lines(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx, &[("main.py", "a = 1  \nb = 2  \nc = 3  ")]);
    open_file(cx, window, &project, "main.py");
    select(cx, window, &[(8..9, false)]);

    reformat(cx, window);

    window.wait_editor(cx, "a = 1  \nb = 2\nc = 3  ");
}

#[gpui_kit::test]
fn the_language_server_formats_each_selection(cx: &mut TestAppContext) {
    // どの範囲にも同じ答えが返るが、1 度だけ行う。
    let edits = json!({"textDocument/rangeFormatting": [{
        "range": {
            "start": {"line": 1, "character": 0},
            "end": {"line": 1, "character": 0}
        },
        "newText": "  "
    }]});
    let (_project, _data, php, window) = php_project(
        cx,
        &[("index.php", "<?php\necho 1;\necho 2;\necho 3;  \n")],
        "index.php",
        "documentRangeFormattingProvider",
        &edits,
    );
    select(cx, window, &[(6..13, false), (14..21, false)]);

    reformat(cx, window);

    window.wait_editor(cx, "<?php\n  echo 1;\necho 2;\necho 3;  \n");
    let asked = logged(php.log(), "textDocument/rangeFormatting");
    let ranges: Vec<_> = asked
        .iter()
        .map(|asked| &asked["params"]["range"])
        .collect();
    let line = |line| {
        json!({
            "start": {"line": line, "character": 0},
            "end": {"line": line, "character": 7}
        })
    };
    assert_eq!(ranges, [&line(1), &line(2)]);
}

#[gpui_kit::test]
fn a_language_server_without_ranges_is_named(cx: &mut TestAppContext) {
    let (_project, _data, php, window) = php_project(
        cx,
        &[("index.php", "<?php\necho 1;  \necho 2;\n")],
        "index.php",
        "documentFormattingProvider",
        &json!({"textDocument/formatting": []}),
    );
    select(cx, window, &[(6..13, false)]);

    reformat(cx, window);

    wait_notice(
        cx,
        window,
        "php-taso-lsp は、選択範囲だけの整形に対応していません",
    );
    assert_eq!(logged(php.log(), "textDocument/formatting").len(), 0);
}

// ---- 検索 ----

#[gpui_kit::test]
fn double_shift_opens_the_search_and_enter_opens_the_named_file(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx, &[("main.py", "a = 1\n"), ("other.py", "b\n")]);
    open_file(cx, window, &project, "main.py");

    double_shift(cx, window);
    window.wait(cx, "command");
    window.input(cx, "other");
    wait_first_result(cx, window, "other.py");
    window.press(cx, "enter");

    window.wait_gone(cx, "command");
    window.wait(cx, &project.tab("other.py"));
    window.wait_editor(cx, "b\n");
}

#[gpui_kit::test]
fn a_name_followed_by_a_line_number_opens_the_file_at_that_line(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx, &[("note.txt", "one\ntwo\nthree\n")]);

    open_search(cx, window);
    window.input(cx, "note:3");
    wait_first_result(cx, window, "note.txt");
    window.press(cx, "enter");

    window.wait(cx, &project.tab("note.txt"));
    window.wait_editor(cx, "one\ntwo\nthree\n");
    window.input(cx, "X");
    window.wait_editor(cx, "one\ntwo\nXthree\n");
}

#[gpui_kit::test]
fn escape_closes_the_search_and_returns_the_focus_to_the_editor(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx, &[("main.py", "a = 1\n")]);
    open_file(cx, window, &project, "main.py");

    macos_key(cx, window, "cmd-shift-a", SearchEverywhere);
    window.wait(cx, "command");
    assert!(window.editor_text(cx).is_none());
    window.input(cx, "main");
    window.press(cx, "escape");

    window.wait_gone(cx, "command");
    window.wait_editor(cx, "a = 1\n");
    window.input(cx, "X");
    window.wait_editor(cx, "Xa = 1\n");
}

#[gpui_kit::test]
fn close_tab_key_while_searching_closes_only_the_search(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx, &[("main.py", "a = 1\n")]);
    open_file(cx, window, &project, "main.py");
    open_search(cx, window);

    window.press(cx, &secondary("w"));

    window.wait_gone(cx, "command");
    assert!(window.is_open(cx));
    assert!(window.has(cx, &project.tab("main.py")));
    window.wait_editor(cx, "a = 1\n");
}

#[gpui_kit::test]
fn an_operation_can_be_run_by_its_name(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx, &[("main.py", "a = 1\n")]);
    open_file(cx, window, &project, "main.py");

    open_search(cx, window);
    window.input(cx, "行コメント");
    wait_first_result(cx, window, "行コメントの切り替え");
    window.press(cx, "enter");

    window.wait_gone(cx, "command");
    window.wait_editor(cx, "# a = 1\n");
}

#[gpui_kit::test]
fn a_symbol_found_by_the_language_server_can_be_jumped_to(cx: &mut TestAppContext) {
    const TARGET: &str = "<?php\n\nclass UserRepository {}\n";
    let project_files = [("index.php", "<?php\n"), ("src/a.php", TARGET)];
    // シンボルの場所はプロジェクトのパスで答えるので、先にディレクトリを作る。
    let project = Dir::with_files(&project_files);
    let php = FakePhpServer::new(&json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "textDocumentSync": 2,
            "workspaceSymbolProvider": true
        },
        "results": {"workspace/symbol": [{
            "name": "UserRepository",
            "kind": 5,
            "location": {
                "uri": format!("file://{}", project.join("src/a.php").display()),
                "range": {
                    "start": {"line": 2, "character": 6},
                    "end": {"line": 2, "character": 20}
                }
            }
        }]}
    }));
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    let servers = language_servers(cx, window.0);
    cx.update(|cx| servers.update(cx, |servers, _| php.serve(servers)));
    open_file(cx, window, &project, "index.php");
    wait_for(cx, "サーバーがファイルを開くの", |_| {
        !logged(php.log(), "textDocument/didOpen").is_empty()
    });

    open_search(cx, window);
    window.input(cx, "UserRepo");
    wait_first_result(cx, window, "UserRepository");
    window.press(cx, "enter");

    window.wait(cx, &project.tab("src/a.php"));
    window.wait_editor(cx, TARGET);
    window.input(cx, "X");
    window.wait_editor(cx, "<?php\n\nclass XUserRepository {}\n");
}

#[gpui_kit::test]
fn recent_files_include_closed_ones_but_not_the_front_one(cx: &mut TestAppContext) {
    let (project, _data, window) =
        project(cx, &[("a.py", "a\n"), ("b.py", "b\n"), ("c.py", "c\n")]);
    for name in ["a.py", "b.py", "c.py"] {
        open_file(cx, window, &project, name);
    }
    window.click(cx, &project.tab("b.py"));
    window.wait_gone(cx, &project.tab("b.py"));

    macos_key(cx, window, "cmd-e", RecentFiles);
    window.wait(cx, "command");

    wait_for(cx, "最近のファイル", |cx| {
        !results(cx, window).is_empty()
    });
    assert_eq!(results(cx, window), ["b.py", "a.py"]);

    window.press(cx, "enter");
    window.wait_gone(cx, "command");
    window.wait(cx, &project.tab("b.py"));
    window.wait_editor(cx, "b\n");
}

// ---- ツールウィンドウ ----

#[gpui_kit::test]
fn the_project_key_focuses_the_tree_then_closes_it_and_returns_to_the_editor(
    cx: &mut TestAppContext,
) {
    let (project, _data, window) = project(cx, &[("main.py", "a = 1\n")]);
    open_file(cx, window, &project, "main.py");
    assert!(window.tool_open(cx, "project"));

    macos_key(cx, window, "cmd-1", ToggleProject);

    assert!(window.tool_open(cx, "project"));
    assert!(window.editor_text(cx).is_none());
    // ツリーのキー（名前の変更）が効く。
    window.press(cx, "f2");
    window.wait(cx, "ok");
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "ok");

    macos_key(cx, window, "cmd-1", ToggleProject);

    assert!(!window.tool_open(cx, "project"));
    window.wait_editor(cx, "a = 1\n");
}

#[gpui_kit::test]
fn the_git_key_focuses_the_git_window_then_closes_it_and_returns_to_the_editor(
    cx: &mut TestAppContext,
) {
    let project = Dir::repository(&[("note.txt", "one\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.wait_label(cx, "branch", "main");
    window.wait_for_label(cx, "Add files");
    open_file(cx, window, &project, "note.txt");

    macos_key(cx, window, "cmd-9", ToggleGit);

    assert!(window.tool_open(cx, "git"));
    assert!(window.editor_text(cx).is_none());

    macos_key(cx, window, "cmd-9", ToggleGit);

    assert!(!window.tool_open(cx, "git"));
    window.wait_editor(cx, "one\n");
}
