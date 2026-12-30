//! 同じキーを使う割り当てのうち、同じ場所にフォーカスがあるときに実際にぶつかるものを探す。

use std::rc::Rc;

use gpui_kit::{App, KeyBinding, KeyBindingContextPredicate, KeyContext, is_no_action};

use super::keys::Keys;
use super::operations::{self, Operation, ROOT};
use super::{Keymap, contexts, fixed_bindings, predicate};
use crate::localization::tr;

/// フォーカスを置ける場所の名前と、そこでの文脈（外側から順）。ビューの `key_context` を足したり
/// 入れ子を変えたりしたら、ここも直す。
#[expect(clippy::too_many_lines, reason = "場所を並べた表")]
pub(super) fn places() -> [(&'static str, &'static [&'static str]); 33] {
    [
        (
            tr!("ウェルカム画面", "Welcome screen", "시작 화면"),
            &["Root", "Welcome"],
        ),
        (tr!("設定", "Settings", "설정"), &["Root", "Settings"]),
        (
            tr!("設定の分類", "Settings categories", "설정 분류"),
            &["Root", "Settings", "SettingsCategories"],
        ),
        (
            tr!("プロジェクトの画面", "Project window", "프로젝트 창"),
            &["Root", "Workbench"],
        ),
        (
            tr!("入力欄", "Text fields", "입력란"),
            &["Root", "Workbench", "Input"],
        ),
        (
            tr!(
                "プレビューや画像",
                "Previews and images",
                "미리보기와 이미지"
            ),
            &["Root", "Workbench", "EditorTabs"],
        ),
        (
            tr!("エディタ", "Editor", "편집기"),
            &["Root", "Workbench", "EditorTabs", "Input mode=editor"],
        ),
        (
            tr!("ファイルの比較", "Diff viewer", "파일 비교"),
            &["Root", "Workbench", "EditorTabs", "Diff"],
        ),
        (
            tr!(
                "ローカル履歴の版の一覧",
                "Local history versions",
                "로컬 기록의 버전 목록"
            ),
            &["Root", "Workbench", "EditorTabs", "LocalHistory"],
        ),
        (
            tr!("ファイルツリー", "Project tree", "프로젝트 트리"),
            &["Root", "Workbench", "FileTree"],
        ),
        (
            tr!("Git のログ", "Git log", "Git 로그"),
            &["Root", "Workbench", "GitLog"],
        ),
        (
            tr!("Git の検索欄", "Git search field", "Git 검색란"),
            &["Root", "Workbench", "GitLog", "Input"],
        ),
        (
            tr!("変更の一覧", "Changes list", "변경 사항 목록"),
            &["Root", "Workbench", "GitLog", "GitChanges"],
        ),
        (
            tr!("GitHub の一覧", "GitHub list", "GitHub 목록"),
            &["Root", "Workbench", "GitHub GitHubList"],
        ),
        (
            tr!(
                "GitHub の一覧の検索欄",
                "GitHub search field",
                "GitHub 검색란"
            ),
            &["Root", "Workbench", "GitHub GitHubList", "Input"],
        ),
        (
            tr!("GitHub のタブ", "GitHub tab", "GitHub 탭"),
            &["Root", "Workbench", "EditorTabs", "GitHub"],
        ),
        (
            tr!(
                "GitHub のタブの入力欄",
                "GitHub tab text field",
                "GitHub 탭 입력란"
            ),
            &["Root", "Workbench", "EditorTabs", "GitHub", "Input"],
        ),
        (
            tr!(
                "プルリクエストの変更の一覧",
                "Pull request changes",
                "풀 리퀘스트 변경 사항"
            ),
            &["Root", "Workbench", "EditorTabs", "GitHub", "GitHubChanges"],
        ),
        (
            tr!(
                "プルリクエストに含まれる変更",
                "Changes in a new pull request",
                "풀 리퀘스트에 포함된 변경 사항"
            ),
            &[
                "Root",
                "Workbench",
                "EditorTabs",
                "GitHub",
                "GitLog",
                "GitChanges",
            ],
        ),
        (
            tr!("コミットの画面", "Commit panel", "커밋 패널"),
            &["Root", "Workbench", "CommitPanel"],
        ),
        (
            tr!("コミットメッセージ", "Commit message", "커밋 메시지"),
            &["Root", "Workbench", "CommitPanel", "Input"],
        ),
        (
            tr!("スタッシュの一覧", "Stash list", "스태시 목록"),
            &["Root", "Workbench", "CommitPanel", "CommitList"],
        ),
        (
            tr!(
                "コミットする変更の一覧",
                "Changes to commit",
                "커밋할 변경 사항 목록"
            ),
            &[
                "Root",
                "Workbench",
                "CommitPanel",
                "CommitList",
                "GitChanges",
            ],
        ),
        (
            tr!("ターミナル", "Terminal", "터미널"),
            &["Root", "Workbench", "TerminalTabs", "Terminal"],
        ),
        (
            tr!("実行の画面", "Run panel", "실행 패널"),
            &["Root", "Workbench", "RunTabs"],
        ),
        (
            tr!(
                "実行中の出力",
                "Output of a running command",
                "실행 중인 명령의 출력"
            ),
            &["Root", "Workbench", "RunTabs", "Terminal"],
        ),
        (
            tr!(
                "終わった実行の出力",
                "Output of a finished command",
                "끝난 명령의 출력"
            ),
            &["Root", "Workbench", "RunTabs", "Terminal exited"],
        ),
        (
            tr!("デバッグの画面", "Debug panel", "디버그 패널"),
            &["Root", "Workbench", "DebugPanel"],
        ),
        (
            tr!("評価する式", "Debug expression", "평가할 식"),
            &["Root", "Workbench", "DebugPanel", "Input"],
        ),
        (
            tr!(
                "リベースするコミットの一覧",
                "Commits to rebase",
                "리베이스할 커밋 목록"
            ),
            &["Root", "Dialog", "DialogContent", "RebaseCommits"],
        ),
        (
            tr!("ファイルのウィンドウ", "File window", "파일 창"),
            &["Root", "FileWindow"],
        ),
        (
            tr!(
                "ファイルのウィンドウのプレビューや画像",
                "Previews and images in the file window",
                "파일 창의 미리보기와 이미지"
            ),
            &["Root", "FileWindow", "EditorTabs"],
        ),
        (
            tr!(
                "ファイルのウィンドウのエディタ",
                "Editor in the file window",
                "파일 창의 편집기"
            ),
            &["Root", "FileWindow", "EditorTabs", "Input mode=editor"],
        ),
    ]
}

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
    let places: Vec<_> = places()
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
    conflicts.extend(clash(
        None,
        tr!(
            "文字の編集などの基本の操作",
            "Basic actions such as text editing",
            "텍스트 편집 등의 기본 작업"
        ),
        &used,
    ));
    conflicts
}

fn is_active(predicates: &[Rc<KeyBindingContextPredicate>], stack: &[KeyContext]) -> bool {
    predicates
        .iter()
        .any(|predicate| predicate.depth_of(stack).is_some())
}
