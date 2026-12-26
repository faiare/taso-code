//! キーの割り当て。組（`JetBrains`・VS Code）と、利用者が操作ごとに変えたキーから作る。
//!
//! 操作と組のキーは [`operations`]、キーの書き方は [`keys`]、重なりの判定は [`conflicts`]。
//! 設定が変わったら、部品が自分で入れた割り当てを残して、すべてを作り直す。

pub mod conflicts;
pub mod keys;
pub mod operations;

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::{Action, App, Global, KeyBinding, KeyBindingContextPredicate, SharedString};
use serde_json::Value;

use crate::localization::{tr, tr_format};
use crate::settings::{KeymapScheme, Settings};
use crate::{editor_tabs, file_window, run_tabs, terminal, terminal_tabs, workbench};
use keys::Keys;
use operations::{Fixed, Operation, ROOT, Target};

/// 設定から読んだ、いまの組と上書き。
#[derive(Clone, Default, PartialEq)]
struct Choice {
    scheme: KeymapScheme,
    /// 操作の `id` ごとの、組の代わりに使うキー。空なら割り当てない。
    overrides: BTreeMap<&'static str, Vec<Keys>>,
    problems: Vec<Problem>,
}

/// 設定に書いてあるが、使わなかったもの。
#[derive(Clone, PartialEq)]
enum Problem {
    UnknownScheme(Value),
    /// 全体が、操作の名前とキーの組になっていない。
    NotPairs,
    UnknownOperation(String),
    UnusableKey {
        operation: &'static str,
        key: Value,
    },
}

impl Problem {
    fn text(&self, operations: &[Operation]) -> String {
        match self {
            Self::UnknownScheme(unknown) => tr_format!(
                "キーの組 {unknown} はないため、JetBrains にしています。",
                "There is no keymap preset {unknown}, so JetBrains is used.",
                "키맵 프리셋 {unknown}이(가) 없어 JetBrains를 사용합니다."
            ),
            Self::NotPairs => tr!(
                "設定の keys は、操作の名前とキーの組で書きます。",
                "In the settings file, keys must be pairs of an action name and its shortcuts.",
                "설정 파일의 keys는 작업 이름과 단축키의 쌍으로 작성해야 합니다."
            )
            .to_owned(),
            Self::UnknownOperation(id) => tr_format!(
                "キーを割り当てる操作 {id} はありません。",
                "There is no action {id} to assign a shortcut to.",
                "단축키를 할당할 작업 {id}이(가) 없습니다."
            ),
            Self::UnusableKey { operation: id, key } => {
                let name = operations
                    .iter()
                    .find(|operation| operation.id == *id)
                    .map_or(*id, |operation| operation.name);
                tr_format!(
                    "「{name}」（{id}）のキー {key} は使えないため、無視しています。",
                    "The shortcut {key} for “{name}” ({id}) can't be used and is ignored.",
                    "‘{name}’({id})의 단축키 {key}은(는) 사용할 수 없어 무시합니다."
                )
            }
        }
    }
}

/// 作った割り当て。作り直すたびに置き直すので、`observe_global` で変化を知れる。
pub struct Keymap {
    /// 部品が自分で入れた割り当て。操作の一覧にあるアクションのものは除く。
    components: Vec<KeyBinding>,
    choice: Choice,
    /// 起動時に読めなかったものを、設定の画面の外でまだ知らせていない。
    untold: bool,
}

impl Global for Keymap {}

/// いまの設定で割り当て、以後の変更にも合わせる。`gpui_kit::init` と `Settings::init` の後、ほかの
/// 割り当てを足す前に呼ぶ。
pub fn init(cx: &mut App) {
    let operations = operations::operations();
    let components = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|binding| !is_listed(binding, &operations))
        .cloned()
        .collect();
    let choice = read(&operations, cx);
    let keymap = Keymap {
        components,
        untold: !choice.problems.is_empty(),
        choice,
    };
    bind(&keymap, &operations, cx);
    cx.set_global(keymap);
    cx.observe_global::<Settings>(|cx| {
        let operations = operations::operations();
        let choice = read(&operations, cx);
        if cx.global::<Keymap>().choice != choice {
            let mut keymap = cx.remove_global::<Keymap>();
            keymap.choice = choice;
            bind(&keymap, &operations, cx);
            cx.set_global(keymap);
        }
    })
    .detach();
}

/// 部品の割り当てが、操作の一覧にあるアクションのものか。一覧のほうから割り当てないと、外せない。
fn is_listed(binding: &KeyBinding, operations: &[Operation]) -> bool {
    operations
        .iter()
        .flat_map(|operation| &operation.targets)
        .any(|target| target.action.partial_eq(binding.action()))
}

/// 設定を読む。[`Settings::init`] を呼んでいなければ、どれも既定になる。
fn read(operations: &[Operation], cx: &App) -> Choice {
    let mut choice = Choice {
        scheme: Settings::keymap(cx),
        ..Choice::default()
    };
    if let Some(unknown) = Settings::unknown_keymap(cx) {
        choice
            .problems
            .push(Problem::UnknownScheme(unknown.clone()));
    }
    let Some(saved) = Settings::keys(cx) else {
        return choice;
    };
    let Some(saved) = saved.as_object() else {
        choice.problems.push(Problem::NotPairs);
        return choice;
    };
    for (id, value) in saved {
        let Some(operation) = operations.iter().find(|operation| operation.id == id) else {
            choice.problems.push(Problem::UnknownOperation(id.clone()));
            continue;
        };
        let written = match value {
            Value::Null => Vec::new(),
            Value::Array(keys) => keys.iter().collect(),
            key => vec![key],
        };
        let mut keys: Vec<Keys> = Vec::new();
        let mut is_readable = written.is_empty();
        for key in written {
            match key
                .as_str()
                .and_then(Keys::parse)
                .filter(|key| is_assignable(operation, key))
            {
                Some(key) => {
                    is_readable = true;
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
                None => choice.problems.push(Problem::UnusableKey {
                    operation: operation.id,
                    key: key.clone(),
                }),
            }
        }
        if is_readable {
            choice.overrides.insert(operation.id, keys);
        }
    }
    choice
}

/// `keys` を `operation` に割り当ててよいか。文字の入力に使うキーは、どれかの組が割り当てている
/// もの（ツリーの Enter など）だけを認める。
pub fn is_assignable(operation: &Operation, keys: &Keys) -> bool {
    !keys.is_typing()
        || KeymapScheme::ALL.into_iter().any(|scheme| {
            operation
                .default_keys(scheme)
                .into_iter()
                .any(|key| preset(key).is_same(keys))
        })
}

/// 組に書いたキー。
fn preset(key: &str) -> Keys {
    Keys::parse(key).expect("the presets are written correctly")
}

/// 部品の割り当ての後に、操作の割り当てを足す。同じ深さの文脈では、後のものが優先される。
fn bind(keymap: &Keymap, operations: &[Operation], cx: &mut App) {
    let mut bindings = keymap.components.clone();
    bindings.extend(
        operations::fixed()
            .iter()
            .flat_map(|fixed| binding(&preset(fixed.key), &*fixed.action, fixed.context, cx)),
    );
    // 利用者が変えた操作は最後に足し、変えていない操作より優先する。
    let (kept, changed): (Vec<_>, Vec<_>) = operations
        .iter()
        .partition(|operation| !keymap.choice.overrides.contains_key(operation.id));
    for operation in kept.into_iter().chain(changed) {
        for assigned in assigned(operation, keymap) {
            for context in &assigned.contexts {
                bindings.extend(binding(
                    &assigned.keys,
                    &*assigned.target.action,
                    context,
                    cx,
                ));
            }
        }
    }
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
}

fn binding(keys: &Keys, action: &dyn Action, context: &str, cx: &App) -> Vec<KeyBinding> {
    let predicate = predicate(context);
    let load = |keys: &Keys| {
        KeyBinding::load(
            &keys.text(),
            action.boxed_clone(),
            Some(predicate.clone()),
            false,
            None,
            cx,
        )
        .expect("the keys have been parsed")
    };
    match keys.as_delivered() {
        // メニューには最初の、ほかの表示には最後の割り当てが出るので、読みやすい書き方で挟む。
        Some(delivered) => vec![load(keys), load(&delivered), load(keys)],
        None => vec![load(keys)],
    }
}

fn predicate(context: &str) -> Rc<KeyBindingContextPredicate> {
    KeyBindingContextPredicate::parse(context)
        .expect("the contexts are written correctly")
        .into()
}

/// 1 つの文脈の組への割り当て。
struct Assigned<'a> {
    target: &'a Target,
    keys: Keys,
    contexts: Vec<String>,
}

fn assigned<'a>(operation: &'a Operation, keymap: &Keymap) -> Vec<Assigned<'a>> {
    let mut all = Vec::new();
    let changed = keymap.choice.overrides.get(operation.id);
    for target in &operation.targets {
        let keys: Vec<Keys> = match changed {
            Some(keys) if target.takes_overrides() => keys.clone(),
            Some(_) => Vec::new(),
            None => target
                .keys(keymap.choice.scheme)
                .iter()
                .map(|key| preset(key))
                .collect(),
        };
        all.extend(keys.into_iter().map(|keys| Assigned {
            contexts: contexts(operation, target, &keys, &keymap.components),
            target,
            keys,
        }));
    }
    all
}

/// `target` に `keys` を割り当てる文脈。
///
/// - ターミナルのプログラムが使うキーは、動いているターミナルの中では割り当てない。ターミナルのための
///   操作に割り当てたときと、組がターミナルのタブに割り当てているキーだけは、そのまま効かせる。
/// - 入力欄の部品が同じキーを使っていれば、入力欄の中でも優先する。
fn contexts(
    operation: &Operation,
    target: &Target,
    keys: &Keys,
    components: &[KeyBinding],
) -> Vec<String> {
    const OF_TERMINALS: [&str; 3] = [terminal_tabs::CONTEXT, run_tabs::CONTEXT, terminal::CONTEXT];
    const AROUND_INPUTS: [&str; 5] = [
        ROOT,
        workbench::CONTEXT,
        operations::OUTSIDE_TERMINALS,
        file_window::CONTEXT,
        editor_tabs::CONTEXT,
    ];

    let context = target.context;
    let is_of_terminals = OF_TERMINALS.contains(&context);
    let is_wanted_there = is_of_terminals
        && (operation
            .targets
            .iter()
            .all(|target| OF_TERMINALS.contains(&target.context))
            || KeymapScheme::ALL
                .into_iter()
                .flat_map(|scheme| target.keys(scheme))
                .any(|key| preset(key).is_same(keys)));
    let reaches_terminals = is_of_terminals || context == ROOT || context == workbench::CONTEXT;
    let mut contexts = if reaches_terminals && keys.belongs_to_shell() && !is_wanted_there {
        vec![
            format!("{context} && !{}", terminal::CONTEXT),
            format!(
                "{context} > {} && {}",
                terminal::CONTEXT,
                terminal::EXITED_CONTEXT
            ),
        ]
    } else {
        vec![context.to_owned()]
    };
    let input = [gpui_kit::KeyContext::parse("Input").expect("a name")];
    if AROUND_INPUTS.contains(&context)
        && components.iter().any(|binding| {
            binding
                .predicate()
                .is_some_and(|predicate| predicate.eval(&input))
                && conflicts::keys_of(binding).overlaps(keys)
        })
    {
        contexts.push(format!("{context} > Input"));
    }
    contexts
}

/// `keys` を割り当てると、動いているターミナルの中ではシェルに渡して、`operation` を行わないか。
pub fn yields_to_shell(operation: &Operation, keys: &Keys, cx: &App) -> bool {
    let not_in_terminals = format!("!{}", terminal::CONTEXT);
    cx.try_global::<Keymap>().is_some_and(|keymap| {
        operation.targets.iter().any(|target| {
            (target.context == operations::OUTSIDE_TERMINALS && keys.belongs_to_shell())
                || contexts(operation, target, keys, &keymap.components)
                    .iter()
                    .any(|context| context.ends_with(&not_in_terminals))
        })
    })
}

/// `operation` のいまのキー。
pub fn keys_of(operation: &Operation, cx: &App) -> Vec<Keys> {
    let choice = cx.try_global::<Keymap>().map(|keymap| &keymap.choice);
    match choice.and_then(|choice| choice.overrides.get(operation.id)) {
        Some(keys) => keys.clone(),
        None => operation
            .default_keys(choice.map_or_else(KeymapScheme::default, |choice| choice.scheme))
            .into_iter()
            .map(preset)
            .collect(),
    }
}

/// 操作 `id` を呼ぶキーの、画面に出す書き方。割り当てがなければ `None`。
pub fn label(id: &str, cx: &App) -> Option<String> {
    let operations = operations::operations();
    let operation = operations.iter().find(|operation| operation.id == id)?;
    Some(keys_of(operation, cx).first()?.label())
}

/// 組の既定から変えているか。
pub fn is_changed(operation: &Operation, cx: &App) -> bool {
    cx.try_global::<Keymap>()
        .is_some_and(|keymap| keymap.choice.overrides.contains_key(operation.id))
}

/// 使わなかった割り当てについて、利用者に知らせること。
pub fn problem(cx: &App) -> Option<SharedString> {
    let problems = &cx.try_global::<Keymap>()?.choice.problems;
    if problems.is_empty() {
        return None;
    }
    let operations = operations::operations();
    let lines: Vec<_> = problems
        .iter()
        .map(|problem| problem.text(&operations))
        .collect();
    Some(lines.join("\n").into())
}

/// 起動時に使わなかった割り当てを、まだ知らせていなければ返す。
pub fn take_untold_problem(cx: &mut App) -> Option<SharedString> {
    if !cx.try_global::<Keymap>()?.untold {
        return None;
    }
    cx.global_mut::<Keymap>().untold = false;
    problem(cx)
}

/// `operation` のキーを `keys` にする。空なら割り当てない。組の既定と同じなら、設定に残さない。
pub fn assign(operation: &Operation, keys: &[Keys], cx: &mut App) {
    Settings::set_keys([change(operation, keys, cx)], cx);
}

/// 組の既定に戻す。
pub fn reset(operation: &Operation, cx: &mut App) {
    Settings::set_keys([(operation.id, None)], cx);
}

/// `keys` を、使っているほかの操作から外して、`operation` に割り当てる。
pub fn take_over(operation: &Operation, keys: &Keys, cx: &mut App) {
    let operations = operations::operations();
    let mut changes = vec![change(operation, std::slice::from_ref(keys), cx)];
    for conflict in conflicts::find(operation, keys, cx) {
        if let Some(other) = operations
            .iter()
            .find(|other| Some(other.id) == conflict.operation)
        {
            let mut left = keys_of(other, cx);
            left.retain(|key| !key.overlaps(keys));
            changes.push(change(other, &left, cx));
        }
    }
    Settings::set_keys(changes, cx);
}

fn change(operation: &Operation, keys: &[Keys], cx: &App) -> (&'static str, Option<Vec<String>>) {
    let defaults: Vec<Keys> = operation
        .default_keys(Settings::keymap(cx))
        .into_iter()
        .map(preset)
        .collect();
    let value = (defaults != keys).then(|| keys.iter().map(Keys::text).collect());
    (operation.id, value)
}

/// 割り当てを変えられないもの（一覧の中の移動など）。
fn fixed_bindings() -> Vec<(Fixed, Keys)> {
    operations::fixed()
        .into_iter()
        .map(|fixed| {
            let keys = preset(fixed.key);
            (fixed, keys)
        })
        .collect()
}

#[cfg(test)]
mod tests;
