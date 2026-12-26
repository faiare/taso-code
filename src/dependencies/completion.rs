//! 版の文字列の中の補完。

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::input::{Rope, RopeExt as _};
use gpui_kit::{App, Task, WeakEntity};
use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionTextEdit, CompletionTriggerKind, Range, TextEdit,
};

use super::DependencyVersions;
use super::ecosystem::Ecosystem;
use super::manifest::Manifest;
use super::registry::Versions;

/// 並べる候補の上限。
const MAX_ITEMS: usize = 200;

/// 1 つのファイルの、版の候補。
pub struct VersionCompletions {
    pub versions: WeakEntity<DependencyVersions>,
    pub path: Rc<std::path::Path>,
    pub ecosystem: Ecosystem,
}

/// カーソルの前後の、打ちかけの版（`^1.0 || ^2` なら、カーソルのあるほう）。
struct Typed {
    /// 置き換える範囲。
    range: std::ops::Range<usize>,
    /// カーソルより前。
    before: String,
}

impl VersionCompletions {
    /// `typed` を打ったら、候補を尋ねるか。版の文字列の中かどうかは、[`Self::completions`] が見る。
    pub fn starts_completion(typed: &str) -> bool {
        typed
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || "\"^~<>=.-| ".contains(ch))
    }

    /// `offset` に入りうる版。版の文字列の中でなければ空。
    pub fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionTriggerKind,
        cx: &mut App,
    ) -> Task<Vec<CompletionItem>> {
        let source = text.to_string();
        let manifest = Manifest::parse(self.ecosystem, &source);
        let Some(entry) = manifest.entry_at(offset).cloned() else {
            return Task::ready(Vec::new());
        };
        let typed = typed_at(&source, entry.value.clone(), offset);
        let range = Range::new(
            text.offset_to_position(typed.range.start),
            text.offset_to_position(typed.range.end),
        );
        let ecosystem = self.ecosystem;
        let Ok(versions) = self.versions.update(cx, |this, cx| {
            this.versions_for(&self.path, manifest, &entry.dependency, source, cx)
        }) else {
            return Task::ready(Vec::new());
        };
        cx.spawn(async move |_| {
            let Some(versions) = versions.await else {
                return Vec::new();
            };
            candidates(ecosystem, &versions, &typed.before, trigger)
                .into_iter()
                .map(|version| CompletionItem {
                    label: version.clone(),
                    kind: Some(CompletionItemKind::VALUE),
                    text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(range, version))),
                    ..CompletionItem::default()
                })
                .collect()
        })
    }
}

fn typed_at(source: &str, value: std::ops::Range<usize>, offset: usize) -> Typed {
    let is_separator = |ch: char| ch == '|' || ch == ',' || ch.is_whitespace();
    let before = &source[value.start..offset];
    let start = before
        .rfind(is_separator)
        // 区切りはどれも 1 バイト。ほかの空白でも、次の文字の始まりに揃える。
        .map_or(0, |at| at + before[at..].chars().next().map_or(0, char::len_utf8));
    let after = &source[offset..value.end];
    let end = after.find(is_separator).unwrap_or(after.len());
    Typed {
        range: value.start + start..offset + end,
        before: before[start..].to_owned(),
    }
}

/// `typed` に続く版。よく使う形（`^最新`・`~最新`・最新）を先に、残りを新しい順に並べる。
fn candidates(
    ecosystem: Ecosystem,
    versions: &Arc<Versions>,
    typed: &str,
    trigger: CompletionTriggerKind,
) -> Vec<String> {
    let number = typed.trim_start_matches(['^', '~', '<', '>', '=', '!']);
    let operator = &typed[..typed.len() - number.len()];
    let mut all: Vec<String> = Vec::new();
    if let Some(latest) = &versions.latest {
        all.extend([format!("^{latest}"), format!("~{latest}"), latest.clone()]);
    }
    // 打ってある記号は残す（`^1` なら `^1.4.0`）。
    let (stable, early): (Vec<&String>, Vec<_>) = versions
        .releases
        .iter()
        .partition(|version| ecosystem.is_stable(version));
    let listed = if number.contains('-') {
        early.into_iter().chain(stable)
    } else {
        stable.into_iter().chain(early)
    };
    all.extend(listed.map(|version| format!("{operator}{version}")));
    let mut found: Vec<String> = Vec::new();
    for version in &all {
        let fits = version.starts_with(typed)
            || operator.is_empty() && version.trim_start_matches(['^', '~']).starts_with(number);
        if fits && found.len() < MAX_ITEMS && !found.contains(version) {
            found.push(version.clone());
        }
    }
    // すでに書いてある版の上で求められたら、選び直せるようにすべてを出す。
    let is_written = found.iter().all(|version| version == typed);
    if is_written && trigger == CompletionTriggerKind::INVOKED {
        all.truncate(MAX_ITEMS);
        let mut seen = std::collections::HashSet::new();
        all.retain(|version| seen.insert(version.clone()));
        return all;
    }
    found
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lsp_types::CompletionTriggerKind;

    use super::{candidates, typed_at};
    use crate::dependencies::ecosystem::Ecosystem::Npm;
    use crate::dependencies::registry::parse_versions;

    fn found(typed: &str, trigger: CompletionTriggerKind) -> Vec<String> {
        let response = br#"{"dist-tags": {"latest": "2.1.0"},
            "versions": {"1.0.0": {}, "1.2.0": {}, "2.1.0": {}, "3.0.0-rc.1": {}}}"#;
        let versions = Arc::new(parse_versions(Npm, "a", response).unwrap());
        candidates(Npm, &versions, typed, trigger)
    }

    #[test]
    fn common_forms_come_first_and_then_the_versions_from_the_newest() {
        let typing = CompletionTriggerKind::TRIGGER_CHARACTER;
        assert_eq!(
            found("", typing),
            ["^2.1.0", "~2.1.0", "2.1.0", "1.2.0", "1.0.0", "3.0.0-rc.1"]
        );
        assert_eq!(
            found("^", typing),
            ["^2.1.0", "^1.2.0", "^1.0.0", "^3.0.0-rc.1"]
        );
        assert_eq!(found("^1.", typing), ["^1.2.0", "^1.0.0"]);
        assert_eq!(found("2", typing), ["^2.1.0", "~2.1.0", "2.1.0"]);
        assert_eq!(found(">=1.2", typing), [">=1.2.0"]);
        assert_eq!(found("9", typing), [""; 0]);
    }

    #[test]
    fn asking_on_a_written_version_offers_all() {
        assert_eq!(found("^1.1.0", CompletionTriggerKind::INVOKED).len(), 6);
        assert_eq!(found("^1.2.0", CompletionTriggerKind::INVOKED).len(), 6);
        assert_eq!(found("^1", CompletionTriggerKind::INVOKED).len(), 2);
    }

    #[test]
    fn only_the_part_under_the_cursor_is_replaced() {
        let source = "\"^1.0 || ^2.0\"";
        let typed = typed_at(source, 1..13, 11);
        assert_eq!(
            (&source[typed.range], typed.before.as_str()),
            ("^2.0", "^2")
        );
        let typed = typed_at(source, 1..13, 1);
        assert_eq!((&source[typed.range], typed.before.as_str()), ("^1.0", ""));
        let typed = typed_at("\"\"", 1..1, 1);
        assert_eq!((typed.range, typed.before.as_str()), (1..1, ""));
    }
}
