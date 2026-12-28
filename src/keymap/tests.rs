use std::collections::BTreeSet;
use std::fs;

use gpui_kit::{Action, App, Keystroke, TestAppContext};
use serde_json::{Value, json};

use super::conflicts::{self, places, stack};
use super::keys::Keys;
use super::operations::{self, Operation, operations};
use super::{Keymap, assign, assigned, is_changed, keys_of, label, problem, reset, take_over};
use crate::localization::Language;
use crate::settings::{KeymapScheme, Settings};
use crate::windows::ToggleGit;

/// `settings.json` が `settings` のアプリ。
struct Setup {
    dir: tempfile::TempDir,
}

impl Setup {
    fn new(settings: &Value, cx: &mut TestAppContext) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, settings.to_string()).unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            Settings::init_with_file(Some(file), cx);
            super::init(cx);
        });
        Self { dir }
    }

    fn saved(&self, cx: &mut TestAppContext) -> Value {
        cx.run_until_parked();
        let text = fs::read_to_string(self.dir.path().join("settings.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }
}

/// `key` に、macOS なら ⌘、ほかは Ctrl を付ける。
fn secondary(key: &str) -> String {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    format!("{modifier}-{key}")
}

fn keys(text: &str) -> Keys {
    Keys::parse(text).unwrap()
}

fn operation(id: &str) -> Operation {
    operations().into_iter().find(|it| it.id == id).unwrap()
}

fn texts(operation: &Operation, cx: &App) -> Vec<String> {
    keys_of(operation, cx).iter().map(Keys::text).collect()
}

/// `place` にフォーカスがあるとき、`text` のキーで最初に送るアクション。
fn winner(text: &str, place: &str, cx: &App) -> Option<Box<dyn Action>> {
    let (_, contexts) = places()
        .into_iter()
        .find(|(name, _)| *name == place)
        .unwrap();
    let strokes: Vec<_> = text
        .split_whitespace()
        .map(|stroke| Keystroke::parse_with_os(stroke, cx.platform_info().os).unwrap())
        .collect();
    let (bindings, _) = cx
        .key_bindings()
        .borrow()
        .bindings_for_input(&strokes, &stack(contexts));
    Some(bindings.first()?.action().boxed_clone())
}

fn sends(text: &str, place: &str, action: &dyn Action, cx: &App) -> bool {
    winner(text, place, cx).is_some_and(|winner| winner.partial_eq(action))
}

/// いまの割り当て（キー・アクション・文脈）。
fn bindings(cx: &App) -> Vec<String> {
    cx.key_bindings()
        .borrow()
        .bindings()
        .map(|binding| format!("{binding:?}"))
        .collect()
}

#[gpui_kit::test]
fn every_key_of_every_scheme_reaches_its_operation(cx: &mut TestAppContext) {
    let _setup = Setup::new(&json!({}), cx);
    for scheme in KeymapScheme::ALL {
        cx.update(|cx| Settings::set_keymap(scheme, cx));
        cx.run_until_parked();
        cx.update(|cx| {
            let operations = operations();
            let ids: BTreeSet<_> = operations.iter().map(|operation| operation.id).collect();
            assert_eq!(ids.len(), operations.len());
            for operation in &operations {
                let keymap = cx.global::<Keymap>();
                for assigned in assigned(operation, keymap) {
                    let mut is_somewhere = false;
                    for (place, contexts) in places() {
                        let stack = stack(contexts);
                        if !assigned
                            .contexts
                            .iter()
                            .any(|context| super::predicate(context).depth_of(&stack).is_some())
                        {
                            continue;
                        }
                        is_somewhere = true;
                        // 一覧の検索欄の中では、同じ意味の部品のキーに任せる。
                        if [
                            ("searchCommits", "Git の検索欄"),
                            ("searchGithub", "GitHub の一覧の検索欄"),
                        ]
                        .contains(&(operation.id, place))
                        {
                            continue;
                        }
                        let text = assigned.keys.text();
                        // 同じ操作のアクションなら、内側の文脈のものでよい。
                        assert!(
                            operation.targets.iter().any(|target| sends(
                                &text,
                                place,
                                &*target.action,
                                cx
                            )),
                            "{scheme:?} {} {text} {place}: {:?}",
                            operation.id,
                            winner(&text, place, cx)
                        );
                    }
                    assert!(is_somewhere, "{}", operation.id);
                }
            }
        });
    }
}

#[gpui_kit::test]
fn no_scheme_takes_keys_from_a_running_shell(cx: &mut TestAppContext) {
    let _setup = Setup::new(&json!({}), cx);
    for scheme in KeymapScheme::ALL {
        cx.update(|cx| Settings::set_keymap(scheme, cx));
        cx.run_until_parked();
        cx.update(|cx| {
            let own = operations();
            let fixed = operations::fixed();
            let (_, contexts) = places()
                .into_iter()
                .find(|(it, _)| *it == "ターミナル")
                .unwrap();
            for binding in cx.key_bindings().borrow().bindings() {
                let is_own = own
                    .iter()
                    .flat_map(|operation| &operation.targets)
                    .map(|target| &target.action)
                    .chain(fixed.iter().map(|fixed| &fixed.action))
                    .any(|action| action.partial_eq(binding.action()));
                if !is_own {
                    continue;
                }
                let predicate = binding.predicate().expect("a context");
                let keys = conflicts::keys_of(binding);
                if predicate.depth_of(&stack(contexts)).is_some() && keys.belongs_to_shell() {
                    // macOS のほかは、Ctrl+Shift などをターミナルのタブに使う。
                    let is_for_terminals =
                        !cfg!(target_os = "macos") && predicate.to_string().starts_with("Terminal");
                    assert!(is_for_terminals, "{scheme:?} {binding:?}");
                }
            }
        });
    }
}

#[gpui_kit::test]
fn changing_the_scheme_keeps_the_keys_of_the_components(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let of_components = cx.update(|cx| bindings(cx));
    let _setup = Setup::new(&json!({}), cx);
    let jetbrains = cx.update(|cx| bindings(cx));
    let kept = |all: &[String]| {
        of_components
            .iter()
            .filter(|binding| !all.contains(binding))
            .cloned()
            .collect::<Vec<_>>()
    };
    // 一覧にある操作のものだけを、一覧から割り当てる。
    let moved = kept(&jetbrains);
    assert!(
        moved
            .iter()
            .all(|binding| binding.contains("ToggleCodeActions")),
        "{moved:?}"
    );
    cx.update(|cx| Settings::set_keymap(KeymapScheme::VsCode, cx));
    cx.run_until_parked();
    let vscode = cx.update(|cx| bindings(cx));
    assert_ne!(vscode, jetbrains);
    assert_eq!(kept(&vscode), moved);
    cx.update(|cx| Settings::set_keymap(KeymapScheme::JetBrains, cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| bindings(cx)), jetbrains);
}

#[gpui_kit::test]
fn written_keys_are_used_and_unusable_ones_are_told(cx: &mut TestAppContext) {
    let setup = Setup::new(
        &json!({"keys": {
            "toggleGit": "alt-g",
            "goToLine": ["cmd-hoge", "alt-l", 3],
            "duplicateLine": null,
            "joinLines": "a",
            "treeMoveToTrash": "delete",
            "future": "alt-x",
        }}),
        cx,
    );
    cx.update(|cx| {
        assert!(sends("alt-g", "エディタ", &ToggleGit, cx));
        assert!(!sends(&secondary("9"), "エディタ", &ToggleGit, cx));
        assert_eq!(texts(&operation("goToLine"), cx), ["alt-l"]);
        assert_eq!(texts(&operation("duplicateLine"), cx), [""; 0]);
        assert_eq!(texts(&operation("treeMoveToTrash"), cx), ["delete"]);
        // 使えるものが 1 つもなければ、組の既定のまま。
        assert_eq!(texts(&operation("joinLines"), cx), ["ctrl-shift-j"]);
        assert!(!is_changed(&operation("joinLines"), cx));
        let problem = problem(cx).unwrap();
        assert_eq!(problem.lines().count(), 4, "{problem}");
        for text in ["cmd-hoge", "3", "\"a\"", "future"] {
            assert!(problem.contains(text), "{problem}");
        }
        assert!(super::take_untold_problem(cx).is_some());
        assert_eq!(super::take_untold_problem(cx), None);
        assign(
            &operation("save"),
            &[keys("alt-s"), keys("alt-shift-s")],
            cx,
        );
        reset(&operation("goToLine"), cx);
    });
    assert_eq!(
        setup.saved(cx),
        json!({"keys": {
            "toggleGit": "alt-g",
            "duplicateLine": null,
            "joinLines": "a",
            "treeMoveToTrash": "delete",
            "future": "alt-x",
            "save": ["alt-s", "alt-shift-s"],
        }})
    );
}

#[gpui_kit::test]
fn an_unknown_scheme_or_shape_falls_back_and_is_told(cx: &mut TestAppContext) {
    let _setup = Setup::new(&json!({"keymap": "emacs", "keys": []}), cx);
    cx.update(|cx| {
        assert_eq!(Settings::keymap(cx), KeymapScheme::JetBrains);
        assert_eq!(problem(cx).unwrap().lines().count(), 2);
    });
}

#[gpui_kit::test]
fn what_was_not_used_is_told_in_the_language_chosen_later(cx: &mut TestAppContext) {
    let _setup = Setup::new(&json!({"keys": {"save": "cmd-hoge"}}), cx);
    cx.update(|cx| {
        crate::localization::follow_settings(cx);
        assert!(problem(cx).unwrap().contains("「保存」（save）"));
        Settings::set_language(Some(Language::English), cx);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(
            problem(cx).unwrap(),
            "The shortcut \"cmd-hoge\" for “Save” (save) can't be used and is ignored."
        );
    });
}

#[gpui_kit::test]
fn only_keys_that_meet_in_the_same_place_conflict(cx: &mut TestAppContext) {
    let _setup = Setup::new(&json!({}), cx);
    cx.update(|cx| {
        // ツリーの「複製」も同じキーだが、エディタとは重ならない。
        let duplicate = secondary("d");
        let found = conflicts::find(&operation("goToLine"), &keys(&duplicate), cx);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].operation, Some("duplicateLine"));
        assert_eq!(
            found[0].places,
            [
                "エディタ",
                "GitHub のタブの入力欄",
                "ファイルのウィンドウのエディタ"
            ]
        );
        // どこでも効く操作は、どちらとも重なる。
        let found = conflicts::find(&operation("toggleGit"), &keys(&duplicate), cx);
        let ids: Vec<_> = found.iter().map(|it| it.operation).collect();
        let mut expected = vec![Some("duplicateLine"), Some("treeDuplicate")];
        if cfg!(target_os = "macos") {
            expected.insert(1, Some("gitDiff"));
        }
        assert_eq!(ids, expected);
        // 部品のキーと、変えられないキー。
        let found = conflicts::find(&operation("goToLine"), &keys(&secondary("c")), cx);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].operation, None);
        let found = conflicts::find(&operation("toggleGit"), &keys("shift-up"), cx);
        assert!(
            found.iter().any(|it| it.name == "ツリーの行の選択"),
            "{found:?}"
        );
        // 続けて押すキーの 1 つ目は、単独では使えなくなる。
        assert_eq!(
            conflicts::find(&operation("goToLine"), &keys("alt-j"), cx),
            []
        );
        Settings::set_keymap(KeymapScheme::VsCode, cx);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let found = conflicts::find(&operation("goToLine"), &keys(&secondary("k")), cx);
        let ids: Vec<_> = found.iter().filter_map(|it| it.operation).collect();
        assert!(
            ids.contains(&"showHover") && ids.contains(&"closeProject"),
            "{ids:?}"
        );
    });
}

#[gpui_kit::test]
fn taking_a_key_removes_it_from_the_others_and_defaults_are_not_saved(cx: &mut TestAppContext) {
    let setup = Setup::new(&json!({}), cx);
    let duplicate = secondary("d");
    cx.update(|cx| take_over(&operation("goToLine"), &keys(&duplicate), cx));
    assert_eq!(
        setup.saved(cx),
        json!({"keys": {"goToLine": duplicate, "duplicateLine": []}})
    );
    cx.update(|cx| {
        let action = &operation("goToLine").targets[0].action.boxed_clone();
        assert!(sends(&duplicate, "エディタ", &**action, cx));
        let line = operation("duplicateLine");
        let defaults: Vec<_> = line
            .default_keys(KeymapScheme::JetBrains)
            .into_iter()
            .map(keys)
            .collect();
        assign(&line, &defaults, cx);
        reset(&operation("goToLine"), cx);
    });
    assert_eq!(setup.saved(cx), json!({}));
}

#[gpui_kit::test]
fn a_chosen_key_is_left_to_a_running_shell(cx: &mut TestAppContext) {
    let _setup = Setup::new(
        &json!({"keys": {"toggleGit": "ctrl-shift-y", "nextTab": "ctrl-n", "newTerminal": "ctrl-t"}}),
        cx,
    );
    cx.update(|cx| {
        assert!(sends("ctrl-shift-y", "エディタ", &ToggleGit, cx));
        assert!(sends("ctrl-shift-y", "終わった実行の出力", &ToggleGit, cx));
        assert!(winner("ctrl-shift-y", "ターミナル", cx).is_none());
        assert!(winner("ctrl-n", "ターミナル", cx).is_none());
        // ターミナルのためだけの操作は、選んだとおりに効かせる。
        let new = operation("newTerminal").targets[0].action.boxed_clone();
        assert!(sends("ctrl-t", "ターミナル", &*new, cx));
        for (id, key, yields) in [
            ("toggleGit", "ctrl-shift-y", true),
            ("toggleGit", "alt-g", false),
            ("newTerminal", "ctrl-t", false),
        ] {
            let operation = operation(id);
            assert_eq!(
                super::yields_to_shell(&operation, &keys(key), cx),
                yields,
                "{key}"
            );
        }
    });
}

#[gpui_kit::test]
fn a_wide_key_wins_over_the_components_in_an_input(cx: &mut TestAppContext) {
    let find = secondary("f");
    let _setup = Setup::new(&json!({"keys": {"toggleGit": find}}), cx);
    cx.update(|cx| {
        assert!(sends(&secondary("f"), "エディタ", &ToggleGit, cx));
        assert!(sends(&secondary("f"), "入力欄", &ToggleGit, cx));
        assert_eq!(label("toggleGit", cx), Some(keys(&secondary("f")).label()));
    });
}

#[gpui_kit::test]
fn symbols_with_shift_work_as_the_keyboard_sends_them(cx: &mut TestAppContext) {
    let _setup = Setup::new(&json!({"keys": {"toggleGit": "cmd-shift-]"}}), cx);
    cx.update(|cx| {
        assert!(sends("cmd-shift-]", "ファイルツリー", &ToggleGit, cx));
        assert!(sends("cmd-}", "ファイルツリー", &ToggleGit, cx));
    });
}
