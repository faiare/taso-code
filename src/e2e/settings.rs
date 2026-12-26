//! 設定の画面を開き、変えた項目が開いているウィンドウに効く流れ。

use futures::channel::mpsc;
use gpui_kit::component::{ActiveTheme as _, ThemeMode};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{MouseButton, TestAppContext, px, size};
use serde_json::{Value, json};

use super::shortcuts::{
    double_shift, fake_program, open_search, reformat, results, wait_first_result, wait_notice,
};
use super::tools::press_label;
use super::{
    Dir, Win, element_id, open_file, open_trusted, open_welcome, secondary, start, wait_for,
    welcome_window,
};
use crate::appearance::to_u32;
use crate::localization::Language;
use crate::lsp::tests::{logged, project as typescript_project};
use crate::settings::Settings;
use crate::settings::colors::ColorRole;
use crate::windows;

/// 設定のウィンドウ（分類の一覧がある）。
fn settings_window(cx: &mut TestAppContext) -> Option<Win> {
    cx.windows()
        .into_iter()
        .map(Win)
        .find(|window| window.has(cx, "settings-categories"))
}

/// `from` のウィンドウから、キーで設定を開く。
#[track_caller]
pub(super) fn open_settings(cx: &mut TestAppContext, from: Win) -> Win {
    from.press(cx, &secondary(","));
    wait_for(cx, "設定のウィンドウ", |cx| {
        settings_window(cx).is_some()
    });
    settings_window(cx).expect("settings window")
}

/// `button` のメニューから `label` を選ぶ。
#[track_caller]
fn choose(cx: &mut TestAppContext, window: Win, button: &str, label: &str) {
    window.click(cx, button);
    press_label(cx, window, label, MouseButton::Left);
}

/// 設定の画面の分類。
const CATEGORIES: [&str; 5] = ["general", "appearance", "formatting", "tools", "keymap"];

/// 左の一覧で分類を選ぶ。
#[track_caller]
fn show(cx: &mut TestAppContext, settings: Win, category: &str) {
    settings.click(cx, &format!("category:{category}"));
}

/// 一覧で選ばれている分類。
fn shown_category(cx: &mut TestAppContext, settings: Win) -> Vec<&'static str> {
    settings.frame(cx, |window, _| {
        CATEGORIES
            .into_iter()
            .filter(|category| {
                window
                    .try_find(element_id(&format!("category:{category}")))
                    .is_some_and(|row| row.selected() == Some(true))
            })
            .collect()
    })
}

/// 操作の一覧を `text` で絞り込む。
fn filter_operations(cx: &mut TestAppContext, settings: Win, text: &str) {
    press_label(cx, settings, "操作の名前で絞り込む", MouseButton::Left);
    settings.press(cx, &secondary("a"));
    settings.input(cx, text);
}

fn saved(data: &Dir) -> Value {
    serde_json::from_str(&data.read("settings.json")).unwrap_or_default()
}

#[gpui_kit::test]
fn settings_open_once_from_any_window_and_are_remembered(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "one\n")]);
    let single = Dir::with_files(&[("single.txt", "two\n")]);
    let data = Dir::empty();
    start(cx, &data.path);

    let welcome = open_welcome(cx);
    let settings = open_settings(cx, welcome);
    show(cx, settings, "appearance");
    choose(cx, settings, "theme", "ダーク");
    assert_eq!(cx.read(|cx| cx.theme().mode), ThemeMode::Dark);
    // メニューを使った後も、⌘W は設定だけを閉じる。
    settings.press(cx, &secondary("w"));
    assert!(!settings.is_open(cx));
    assert!(welcome_window(cx).is_some());

    // 新しく開くウィンドウでも、OS の外観（ライト）に戻らない。
    let window = open_trusted(cx, &project.path);
    assert_eq!(cx.read(|cx| cx.theme().mode), ThemeMode::Dark);
    let settings = open_settings(cx, window);
    show(cx, settings, "appearance");
    assert_eq!(
        settings.label(cx, "theme").as_deref(),
        Some("テーマ: ダーク")
    );
    cx.update(|cx| windows::open_paths(vec![single.join("single.txt")], cx));
    let tab = single.tab("single.txt");
    wait_for(cx, "単体のファイルのウィンドウ", |cx| {
        cx.windows().into_iter().any(|w| Win(w).has(cx, &tab))
    });
    let files = cx.windows().into_iter().map(Win);
    let files = files.filter(|w| w.has(cx, &tab)).last().unwrap();
    assert!(open_settings(cx, files) == settings);
    assert_eq!(cx.windows().len(), 3);

    settings.click(cx, "reset-theme");
    assert_eq!(cx.read(|cx| cx.theme().mode), ThemeMode::Light);
    assert!(!settings.has(cx, "reset-theme"));
    // 押したボタンが消えても、キーが届く。
    settings.press(cx, &secondary("w"));
    assert!(!settings.is_open(cx));
    wait_for(cx, "設定の保存", |_| saved(&data) == json!({}));

    // どこでも検索からも開ける。
    open_search(cx, window);
    window.input(cx, "設定…");
    wait_first_result(cx, window, "設定…");
    window.press(cx, "enter");
    wait_for(cx, "設定のウィンドウ", |cx| {
        settings_window(cx).is_some()
    });
}

#[gpui_kit::test]
fn categories_are_reached_by_keys_and_by_searching(cx: &mut TestAppContext) {
    let data = Dir::empty();
    start(cx, &data.path);
    let welcome = open_welcome(cx);
    let settings = open_settings(cx, welcome);
    assert_eq!(shown_category(cx, settings), ["general"]);
    // 開いたらすぐ、上下のキーで動ける。端では止まる。
    settings.press(cx, "up");
    assert_eq!(shown_category(cx, settings), ["general"]);
    settings.press(cx, "down");
    assert_eq!(shown_category(cx, settings), ["appearance"]);
    assert!(settings.has(cx, "theme"));
    assert!(!settings.has(cx, "language"));

    // Tab で中身へ移り、操作できる。
    settings.press(cx, "tab");
    settings.press(cx, "enter");
    settings.wait_for_label(cx, "ダーク");
    settings.press(cx, "escape");

    press_label(cx, settings, "設定を検索", MouseButton::Left);
    settings.input(cx, "整形");
    assert_eq!(shown_category(cx, settings), ["formatting"]);
    assert!(!settings.has(cx, "category:general"));
    assert!(settings.has(cx, "formatting-language"));
    // Enter で一覧へ移る。
    settings.press(cx, "enter");
    settings.press(cx, "down");
    assert_eq!(shown_category(cx, settings), ["formatting"]);

    press_label(cx, settings, "設定を検索", MouseButton::Left);
    settings.press(cx, &secondary("a"));
    settings.input(cx, "存在しない");
    settings.wait(cx, "no-settings-found");
    settings.press(cx, &secondary("a"));
    settings.press(cx, "backspace");
    assert!(settings.has(cx, "category:general"));
    settings.press(cx, &secondary("w"));
    assert!(!settings.is_open(cx));
}

#[gpui_kit::test]
fn leaving_the_keymap_stops_waiting_for_a_key(cx: &mut TestAppContext) {
    let data = Dir::empty();
    start(cx, &data.path);
    let welcome = open_welcome(cx);
    let settings = open_settings(cx, welcome);
    show(cx, settings, "keymap");
    filter_operations(cx, settings, "行へ");
    settings.click(cx, "keys:goToLine");
    show(cx, settings, "tools");
    settings.press(cx, "down");
    assert_eq!(shown_category(cx, settings), ["keymap"]);
    settings.press(cx, &secondary("w"));
    assert!(!settings.is_open(cx));
}

#[gpui_kit::test]
fn nothing_sticks_out_of_the_smallest_window(cx: &mut TestAppContext) {
    let data = Dir::empty();
    start(cx, &data.path);
    let welcome = open_welcome(cx);
    let settings = open_settings(cx, welcome);
    let smallest = size(px(560.), px(360.));
    cx.simulate_window_resize(settings.0, smallest);
    for language in Language::ALL {
        cx.update(|cx| Settings::set_language(Some(language), cx));
        for category in CATEGORIES {
            show(cx, settings, category);
            let outside = settings.frame(cx, |window, _| {
                window
                    .elements()
                    .iter()
                    .filter(|element| element.bounds().right() > smallest.width)
                    .map(|element| format!("{:?} {:?}", element.label(), element.bounds()))
                    .collect::<Vec<_>>()
            });
            assert!(outside.is_empty(), "{language:?} {category}: {outside:#?}");
        }
    }
}

#[gpui_kit::test]
fn the_font_size_follows_what_is_typed(cx: &mut TestAppContext) {
    let data = Dir::with_files(&[("settings.json", r#"{"fontSize": 15}"#)]);
    start(cx, &data.path);
    let size = |cx: &mut TestAppContext| cx.read(|cx| cx.theme().mono_font_size);
    assert_eq!(size(cx), px(15.));
    let welcome = open_welcome(cx);
    let settings = open_settings(cx, welcome);

    show(cx, settings, "appearance");
    press_label(cx, settings, "フォントの大きさ", MouseButton::Left);
    settings.press(cx, &secondary("a"));
    // 打っている途中の「1」は、小さすぎるので使わない。
    settings.input(cx, "1");
    assert_eq!(size(cx), px(15.));
    settings.input(cx, "8");
    assert_eq!(size(cx), px(18.));
    wait_for(cx, "設定の保存", |_| {
        saved(&data) == json!({"fontSize": 18})
    });

    settings.click(cx, "reset-fontSize");
    assert_eq!(size(cx), px(13.));
    wait_for(cx, "設定の保存", |_| saved(&data) == json!({}));
}

#[gpui_kit::test]
fn colors_are_chosen_and_adjusted_from_the_settings(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "one\n")]);
    let contents = json!({"colors": {"light": {"string": "red"}}}).to_string();
    let data = Dir::with_files(&[("settings.json", &contents)]);
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    wait_notice(cx, window, "light.string");

    let settings = open_settings(cx, window);
    show(cx, settings, "appearance");
    settings.wait(cx, "colors-problem");
    choose(cx, settings, "light-colors", "Gruvbox");
    let background = |cx: &mut TestAppContext| cx.read(|cx| to_u32(cx.theme().background));
    assert_eq!(background(cx), 0x00fb_f1c7);

    cx.update(|cx| Settings::set_color(false, ColorRole::Background, Some(0x00ff_ffff), cx));
    assert_eq!(background(cx), 0x00ff_ffff);
    settings.click(cx, "reset-color:background");
    assert_eq!(background(cx), 0x00fb_f1c7);
    // 読めない値も、まとめて戻すと消える。
    settings.click(cx, "reset-colors");
    assert!(!settings.has(cx, "colors-problem"));
    wait_for(cx, "設定の保存", |_| {
        saved(&data) == json!({"lightColors": "gruvbox"})
    });
}

#[gpui_kit::test]
fn a_broken_settings_file_is_told_where_the_app_opens(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "one\n")]);
    let data = Dir::with_files(&[("settings.json", "{")]);
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    wait_notice(cx, window, "設定のファイル");

    let settings = open_settings(cx, window);
    settings.wait(cx, "settings-problem");
    show(cx, settings, "appearance");
    choose(cx, settings, "theme", "ライト");
    wait_for(cx, "設定の保存", |_| {
        saved(&data) == json!({"theme": "light"})
    });
    assert_eq!(data.read("settings.broken.json"), "{");
    let problem = settings.label(cx, "settings-problem").unwrap();
    assert!(problem.contains("settings.broken.json"), "{problem}");
}

#[gpui_kit::test]
fn a_broken_settings_file_is_told_in_the_welcome_window(cx: &mut TestAppContext) {
    let data = Dir::with_files(&[("settings.json", "[]")]);
    start(cx, &data.path);
    let welcome = open_welcome(cx);
    welcome.wait(cx, "open-error");
    let error = welcome.label(cx, "open-error").unwrap();
    assert!(error.contains("settings.json"), "{error}");
}

#[gpui_kit::test]
fn an_added_directory_is_searched_before_the_path(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.go", "package a\n")]);
    let tools = Dir::empty();
    fake_program(&tools, "gofmt", "echo 'package chosen'");
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    let settings = open_settings(cx, window);

    show(cx, settings, "tools");
    settings.click(cx, "add-tool-directory");
    let chosen = vec![tools.path.clone()];
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.directories && !options.files);
        Some(chosen)
    });
    wait_for(cx, "設定の保存", |_| {
        saved(&data) == json!({"toolDirectories": [tools.path]})
    });

    // プロジェクトを開き直さなくても、次の整形から使う。
    open_file(cx, window, &project, "a.go");
    reformat(cx, window);
    window.wait_editor(cx, "package chosen\n");

    settings.click(cx, "remove-tool-directory-0");
    wait_for(cx, "設定の保存", |_| saved(&data) == json!({}));
}

#[gpui_kit::test]
fn language_servers_restart_from_the_settings(cx: &mut TestAppContext) {
    let project = typescript_project("7.1.2");
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);
    window.click(cx, &project.root.join("src").display().to_string());
    window.click(cx, &project.file.display().to_string());
    let opened = |times: usize| {
        let log = project.log.clone();
        move |_: &mut TestAppContext| logged(&log, "textDocument/didOpen").len() == times
    };
    wait_for(cx, "言語サーバーの起動", opened(1));

    let settings = open_settings(cx, window);
    show(cx, settings, "tools");
    settings.click(cx, "restart-language-servers");
    wait_for(cx, "言語サーバーの起動し直し", opened(2));
    assert_eq!(logged(&project.log, "exit").len(), 1);
}

#[gpui_kit::test]
fn the_chosen_formatter_and_order_are_used_from_the_next_reformat(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.graphql", "type A"), ("biome.json", "{}")]);
    fake_program(&project, "node_modules/.bin/biome", "echo 'by biome'");
    fake_program(&project, "node_modules/.bin/prettier", "echo 'by prettier'");
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    let settings = open_settings(cx, window);
    show(cx, settings, "formatting");
    choose(cx, settings, "formatting-language", "GraphQL");
    choose(cx, settings, "formatting-tool", "Prettier");
    wait_for(cx, "設定の保存", |_| {
        saved(&data) == json!({"languageFormatting": {"graphql": {"formatter": "prettier"}}})
    });

    open_file(cx, window, &project, "a.graphql");
    reformat(cx, window);
    window.wait_editor(cx, "by prettier\n");

    // 既定に戻せば、プロジェクトの設定にある Biome になる。
    settings.click(cx, "reset-formatting");
    assert!(!settings.has(cx, "reset-formatting"));
    reformat(cx, window);
    window.wait_editor(cx, "by biome\n");

    settings.click(cx, "raise-formatting-languageServer");
    wait_for(cx, "設定の保存", |_| {
        saved(&data)
            == json!({"languageFormatting": {"graphql": {
                "order": ["languageServer", "formatter", "whitespace"]
            }}})
    });
}

#[gpui_kit::test]
fn choosing_the_vs_code_keymap_works_at_once_everywhere(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "one\ntwo\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "a.txt");
    let settings = open_settings(cx, window);
    show(cx, settings, "keymap");
    choose(cx, settings, "keymap", "VS Code");
    wait_for(cx, "設定の保存", |_| {
        saved(&data) == json!({"keymap": "vscode"})
    });

    // 開いているウィンドウの、エディタ・ツール・続けて押すキー。
    window.press(cx, "alt-down");
    window.wait_editor(cx, "two\none\n");
    window.press(cx, &secondary("shift-e"));
    assert!(window.editor_text(cx).is_none());
    window.press(cx, &secondary("shift-e"));
    assert!(!window.tool_open(cx, "project"));
    // Shift の 2 度押しは変わらない。操作には、新しいキーを出す。
    double_shift(cx, window);
    window.wait(cx, "command");
    window.input(cx, "プロジェクトを閉じる");
    wait_first_result(cx, window, "プロジェクトを閉じる");
    assert_eq!(results(cx, window)[0], "プロジェクトを閉じる");
    window.press(cx, "escape");
    window.press(cx, &secondary("k"));
    window.press(cx, "f");
    wait_for(cx, "プロジェクトが閉じるの", |cx| {
        !window.is_open(cx)
    });
}

#[gpui_kit::test]
fn turning_off_every_method_is_told_instead_of_formatting(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.yaml", "a: 1  ")]);
    fake_program(&project, "node_modules/.bin/prettier", "echo 'by prettier'");
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    let settings = open_settings(cx, window);
    show(cx, settings, "formatting");
    // フォーマッタを外すと、言語サーバーのない YAML では、空白だけが整う。
    settings.click(cx, "formatting-formatter");
    open_file(cx, window, &project, "a.yaml");
    reformat(cx, window);
    window.wait_editor(cx, "a: 1\n");

    settings.click(cx, "formatting-whitespace");
    wait_for(cx, "設定の保存", |_| {
        saved(&data) == json!({"formattingOrder": ["languageServer"]})
    });
    reformat(cx, window);
    wait_notice(cx, window, "いま使えるものがありません");
    settings.click(cx, "formatting-languageServer");
    reformat(cx, window);
    wait_notice(cx, window, "すべて外されています");
}

#[gpui_kit::test]
fn a_pressed_key_is_assigned_after_asking_about_the_one_using_it(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "one\ntwo\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "a.txt");
    let settings = open_settings(cx, window);
    show(cx, settings, "keymap");
    filter_operations(cx, settings, "行へ");
    assert!(settings.has(cx, "operation:goToLine"));
    assert!(!settings.has(cx, "operation:save"));

    // 待っている間は、文字のキーを断り、Esc でやめる。
    let shown = |cx: &mut TestAppContext| settings.label(cx, "keys:goToLine").unwrap();
    let before = shown(cx);
    settings.click(cx, "keys:goToLine");
    settings.press(cx, "x");
    assert!(shown(cx).contains("使えません"), "{}", shown(cx));
    settings.press(cx, "escape");
    assert_eq!(shown(cx), before);
    // 割り当て済みのキーも、その操作を行わずに受け取る。
    settings.click(cx, "keys:goToLine");
    settings.press(cx, &secondary("w"));
    assert!(settings.is_open(cx));
    settings.click(cx, "cancel");
    settings.wait_dialog_closed(cx, "ok");
    assert_eq!(shown(cx), before);

    let duplicate = secondary("d");
    settings.click(cx, "keys:goToLine");
    settings.press(cx, &duplicate);
    settings.wait_for_label(cx, "ほかから外して割り当てる");
    settings.click(cx, "ok");
    settings.wait_dialog_closed(cx, "ok");
    wait_for(cx, "設定の保存", |_| {
        saved(&data) == json!({"keys": {"goToLine": duplicate, "duplicateLine": []}})
    });
    window.press(cx, &duplicate);
    window.wait(cx, "ok");
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "ok");

    settings.click(cx, "reset-keys:goToLine");
    filter_operations(cx, settings, "行を複製");
    settings.click(cx, "reset-keys:duplicateLine");
    wait_for(cx, "設定の保存", |_| saved(&data) == json!({}));
    window.press(cx, &duplicate);
    window.wait_editor(cx, "one\none\ntwo\n");
    settings.click(cx, "clear-keys:duplicateLine");
    wait_for(cx, "設定の保存", |_| {
        saved(&data) == json!({"keys": {"duplicateLine": []}})
    });
    window.press(cx, &duplicate);
    window.wait_editor(cx, "one\none\ntwo\n");
}

#[gpui_kit::test]
fn unusable_keys_in_the_file_are_told_where_the_app_opens(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "one\n")]);
    let data = Dir::with_files(&[("settings.json", r#"{"keys": {"save": "cmd-hoge"}}"#)]);
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    wait_notice(cx, window, "cmd-hoge");
    let settings = open_settings(cx, window);
    // 開く前から、どの分類を見ればよいか分かる。
    settings.wait_label(cx, "category:keymap", "キーマップ（問題があります）");
    show(cx, settings, "keymap");
    settings.wait(cx, "keymap-problem");
}

#[gpui_kit::test]
fn the_chosen_language_is_shown_at_once(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "one\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    let settings = open_settings(cx, window);
    choose(cx, settings, "language", "English");
    settings.wait_label(cx, "language", "Language: English");
    wait_for(cx, "設定の保存", |_| {
        saved(&data) == json!({"language": "en"})
    });
    settings.click(cx, "reset-language");
    settings.wait_label(cx, "language", "言語: システムに合わせる");
    wait_for(cx, "設定の保存", |_| saved(&data) == json!({}));
}

#[gpui_kit::test]
fn the_saved_language_is_used_from_the_start(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "one\n")]);
    let data = Dir::with_files(&[("settings.json", r#"{"language": "ko"}"#)]);
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    let settings = open_settings(cx, window);
    settings.wait_label(cx, "language", "언어: 한국어");
}

/// パスを渡さずに起動し、ウェルカム画面が出るのを待つ。
#[track_caller]
fn launch(cx: &mut TestAppContext) -> Win {
    let (_, receiver) = mpsc::unbounded();
    cx.update(|cx| windows::launch(Vec::new(), receiver, cx));
    wait_for(cx, "ウェルカム画面", |cx| {
        welcome_window(cx).is_some()
    });
    welcome_window(cx).expect("welcome window")
}

#[gpui_kit::test]
fn the_first_launch_asks_for_the_language_the_theme_and_the_keymap(cx: &mut TestAppContext) {
    let data = Dir::empty();
    start(cx, &data.path);
    let welcome = launch(cx);
    welcome.wait(cx, "start");
    choose(cx, welcome, "keymap", "VS Code");
    choose(cx, welcome, "theme", "ダーク");
    choose(cx, welcome, "language", "English");
    welcome.wait_label(cx, "theme", "Theme: Dark");
    welcome.click(cx, "start");
    welcome.wait_dialog_closed(cx, "start");
    wait_for(cx, "設定の保存", |_| {
        saved(&data) == json!({"keymap": "vscode", "theme": "dark", "language": "en"})
    });
}

#[gpui_kit::test]
fn the_first_launch_dialog_is_not_shown_again(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let data = Dir::empty();
    start(first, &data.path);
    let welcome = launch(first);
    welcome.wait(first, "start");
    welcome.press(first, "escape");
    welcome.wait_dialog_closed(first, "start");
    wait_for(first, "設定の保存", |_| {
        data.join("settings.json").exists()
    });
    assert_eq!(saved(&data), json!({}));

    start(second, &data.path);
    let welcome = launch(second);
    second.run_until_parked();
    assert!(!welcome.has(second, "start"));
}

#[gpui_kit::test]
fn someone_with_recent_projects_is_not_asked(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "one\n")]);
    let recent = format!("{}\n", project.path.display());
    let data = Dir::with_files(&[("recent-projects", &recent)]);
    start(cx, &data.path);
    let welcome = launch(cx);
    cx.run_until_parked();
    assert!(!welcome.has(cx, "start"));
}
