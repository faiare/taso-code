//! 同じキーを使う割り当てのうち、同じ場所にフォーカスがあるときに実際にぶつかるものを探す。

use std::rc::Rc;

use gpui_kit::{App, KeyBinding, KeyBindingContextPredicate, KeyContext, is_no_action};

use super::keys::Keys;
use super::operations::{self, Operation, ROOT};
use super::{Keymap, contexts, fixed_bindings, predicate};

/// フォーカスを置ける場所の名前と、そこでの文脈（外側から順）。ビューの `key_context` を足したり
/// 入れ子を変えたりしたら、ここも直す。
pub(super) const PLACES: [(&str, &[&str]); 18] = [
    ("ウェルカム画面", &["Root", "Welcome"]),
    ("設定", &["Root", "Settings"]),
    ("プロジェクトの画面", &["Root", "Workbench"]),
    ("入力欄", &["Root", "Workbench", "Input"]),
    ("プレビューや画像", &["Root", "Workbench", "EditorTabs"]),
    (
        "エディタ",
        &["Root", "Workbench", "EditorTabs", "Input mode=editor"],
    ),
    (
        "ファイルの比較",
        &["Root", "Workbench", "EditorTabs", "Diff"],
    ),
    ("ファイルツリー", &["Root", "Workbench", "FileTree"]),
    ("Git のログ", &["Root", "Workbench", "GitLog"]),
    ("Git の検索欄", &["Root", "Workbench", "GitLog", "Input"]),
    ("変更の一覧", &["Root", "Workbench", "GitLog", "GitChanges"]),
    (
        "ターミナル",
        &["Root", "Workbench", "TerminalTabs", "Terminal"],
    ),
    ("実行の画面", &["Root", "Workbench", "RunTabs"]),
    (
        "実行中の出力",
        &["Root", "Workbench", "RunTabs", "Terminal"],
    ),
    (
        "終わった実行の出力",
        &["Root", "Workbench", "RunTabs", "Terminal exited"],
    ),
    ("ファイルのウィンドウ", &["Root", "FileWindow"]),
    (
        "ファイルのウィンドウのプレビューや画像",
        &["Root", "FileWindow", "EditorTabs"],
    ),
    (
        "ファイルのウィンドウのエディタ",
        &["Root", "FileWindow", "EditorTabs", "Input mode=editor"],
    ),
];

/// 同じキーを使っているもの。
#[derive(Debug, PartialEq)]
pub struct Conflict {
    /// キーを外せる操作なら、その `id`。
    pub operation: Option<&'static str>,
    pub name: &'static str,
    /// ぶつかる場所の名前。
    pub places: Vec<&'static str>,
}

pub(super) fn stack(contexts: &[&str]) -> Vec<KeyContext> {
    contexts
        .iter()
        .map(|context| KeyContext::parse(context).expect("the contexts are written correctly"))
        .collect()
}

pub(super) fn keys_of(binding: &KeyBinding) -> Keys {
    Keys::of_strokes(binding.keystrokes().iter().map(|key| key.inner().clone()))
}

/// `keys` を `operation` に割り当てたときに、ぶつかるもの。
pub fn find(operation: &Operation, keys: &Keys, cx: &App) -> Vec<Conflict> {
    let Some(keymap) = cx.try_global::<Keymap>() else {
        return Vec::new();
    };
    let wanted: Vec<_> = operation
        .targets
        .iter()
        .filter(|target| target.takes_overrides())
        .flat_map(|target| contexts(operation, target, keys, &keymap.components))
        .map(|context| predicate(&context))
        .collect();
    let places: Vec<_> = PLACES
        .into_iter()
        .map(|(name, contexts)| (name, stack(contexts)))
        .filter(|(_, stack)| is_active(&wanted, stack))
        .collect();
    let clash = |operation, name, used: &[Rc<KeyBindingContextPredicate>]| {
        let places: Vec<_> = places
            .iter()
            .filter(|(_, stack)| is_active(used, stack))
            .map(|(name, _)| *name)
            .collect();
        (!places.is_empty()).then_some(Conflict {
            operation,
            name,
            places,
        })
    };

    let mut conflicts = Vec::new();
    for other in operations::operations() {
        if other.id == operation.id {
            continue;
        }
        let used: Vec<_> = super::assigned(&other, keymap)
            .into_iter()
            .filter(|assigned| assigned.keys.overlaps(keys))
            .flat_map(|assigned| assigned.contexts)
            .map(|context| predicate(&context))
            .collect();
        conflicts.extend(clash(Some(other.id), other.name, &used));
    }
    for (fixed, used) in fixed_bindings() {
        if used.overlaps(keys) {
            conflicts.extend(clash(None, fixed.name, &[predicate(fixed.context)]));
        }
    }
    let used: Vec<_> = keymap
        .components
        .iter()
        .filter(|binding| !is_no_action(binding.action()) && keys_of(binding).overlaps(keys))
        // 文脈のないものは、どこでも効く。
        .map(|binding| binding.predicate().unwrap_or_else(|| predicate(ROOT)))
        .collect();
    conflicts.extend(clash(None, "文字の編集などの基本の操作", &used));
    conflicts
}

fn is_active(predicates: &[Rc<KeyBindingContextPredicate>], stack: &[KeyContext]) -> bool {
    predicates
        .iter()
        .any(|predicate| predicate.depth_of(stack).is_some())
}
