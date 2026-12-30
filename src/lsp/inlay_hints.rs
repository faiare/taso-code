//! 推論した型や引数の名前（インレイヒント）を、開いているファイルの行の範囲だけ尋ねる。

use std::collections::HashSet;
use std::ops::Range;

use anyhow::Result;
use gpui_kit::component::input::{EditorState, Rope, RopeExt as _};
use gpui_kit::{Context, Entity, Task};
use lsp_types::request::InlayHintRequest;
use lsp_types::{InlayHint, InlayHintLabel, InlayHintParams, WorkDoneProgressParams};

use super::file_requests::{Answer, Asking, ask_file};
use super::position::{Encoding, to_editor, to_lsp};
use super::{LanguageServers, Running};

/// これより長いヒントは、後ろを省く（文字の数）。
const MAX_LABEL: usize = 40;

/// `rows` の行を囲む範囲。本文の終わりは越えない。
pub(super) fn rows_range(text: &Rope, rows: &Range<usize>, encoding: Encoding) -> lsp_types::Range {
    let last = text.lines_len();
    let offset = |row: usize| {
        if row >= last {
            text.len()
        } else {
            text.line_start_offset(row)
        }
    };
    lsp_types::Range::new(
        to_lsp(text, offset(rows.start), encoding),
        to_lsp(text, offset(rows.end), encoding),
    )
}

impl LanguageServers {
    /// `editor` の `rows` の行のヒントを尋ねる。位置はエディタの単位にする。
    /// 対応するサーバーがなければ空を返す。
    pub fn inlay_hints(
        editor: Entity<EditorState>,
        rows: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<InlayHint>>> {
        cx.spawn(async move |this, cx| {
            let asking = Asking {
                supports: |features| features.inlay_hints,
                is_ready: Running::is_ready,
            };
            let answers = ask_file::<InlayHintRequest>(
                &this,
                &editor,
                asking,
                |text_document, text, encoding| InlayHintParams {
                    text_document,
                    range: rows_range(text, &rows, encoding),
                    work_done_progress_params: WorkDoneProgressParams::default(),
                },
                cx,
            )
            .await?;
            Ok(merge(answers))
        })
    }
}

/// すべてのサーバーの答えを合わせる。同じ所の同じヒントは 1 つにする。
fn merge(answers: Vec<Answer<Option<Vec<InlayHint>>>>) -> Vec<InlayHint> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for Answer {
        text,
        encoding,
        result,
        ..
    } in answers
    {
        let rows = text.lines_len();
        for hint in result.unwrap_or_default() {
            let Some(label) = shown_label(&hint.label) else {
                continue;
            };
            if hint.position.line as usize >= rows {
                continue;
            }
            let position = to_editor(&text, hint.position, encoding);
            if seen.insert((position.line, position.character, label.clone())) {
                found.push(InlayHint {
                    position,
                    label: InlayHintLabel::String(label),
                    ..hint
                });
            }
        }
    }
    found
}

/// 1 行にした、出す文字。出すものがなければ `None`。
fn shown_label(label: &InlayHintLabel) -> Option<String> {
    let whole = match label {
        InlayHintLabel::String(label) => label.clone(),
        InlayHintLabel::LabelParts(parts) => parts.iter().map(|part| part.value.as_str()).collect(),
    };
    if whole.trim().is_empty() {
        return None;
    }
    let mut shown: String = whole.chars().take(MAX_LABEL).collect();
    if shown.len() < whole.len() {
        shown.push('…');
    }
    Some(shown.replace(char::is_control, " "))
}

#[cfg(test)]
mod tests {
    use lsp_types::{InlayHintLabelPart, Position};
    use serde_json::json;

    use super::super::file_requests::FileFeatures;
    use super::*;

    fn hint(line: u32, character: u32, label: &str) -> InlayHint {
        serde_json::from_value(json!({
            "position": {"line": line, "character": character}, "label": label
        }))
        .unwrap()
    }

    fn listed(found: &[InlayHint]) -> Vec<(u32, u32, String)> {
        found
            .iter()
            .map(|hint| {
                let InlayHintLabel::String(label) = &hint.label else {
                    panic!("1 つの文字列になっていない");
                };
                (hint.position.line, hint.position.character, label.clone())
            })
            .collect()
    }

    #[test]
    fn answers_are_merged_in_the_units_of_the_editor() {
        let answer = |encoding, result| Answer {
            text: Rope::from("😀 let a = 1;\nb\n"),
            encoding,
            kind: super::super::ServerKind::Php,
            features: FileFeatures::declared(&lsp_types::ServerCapabilities::default()),
            result,
        };
        let found = merge(vec![
            answer(Encoding::Utf16, Some(vec![hint(0, 8, ": i32")])),
            answer(
                Encoding::Utf32,
                Some(vec![hint(0, 7, ": i32"), hint(0, 7, "x:"), hint(9, 0, "y")]),
            ),
            answer(Encoding::Utf8, None),
        ]);
        assert_eq!(
            listed(&found),
            [(0, 7, ": i32".into()), (0, 7, "x:".into())]
        );
    }

    #[test]
    fn labels_are_joined_and_shortened_and_blank_ones_are_dropped() {
        let parts = ["Vec<", "a\nb", ">"].map(|value| InlayHintLabelPart {
            value: value.into(),
            ..Default::default()
        });
        assert_eq!(
            shown_label(&InlayHintLabel::LabelParts(parts.into())).as_deref(),
            Some("Vec<a b>")
        );
        let long = shown_label(&InlayHintLabel::String("あ".repeat(41))).unwrap();
        assert_eq!(long.chars().count(), MAX_LABEL + 1);
        assert!(long.ends_with('…'));
        assert_eq!(shown_label(&InlayHintLabel::String(" ".into())), None);
        assert_eq!(shown_label(&InlayHintLabel::LabelParts(Vec::new())), None);
    }

    #[test]
    fn the_asked_range_stays_inside_the_text() {
        let text = Rope::from("a\n😀b\nlast");
        let range = |rows| rows_range(&text, &rows, Encoding::Utf16);
        let at = Position::new;
        assert_eq!(range(1..2), lsp_types::Range::new(at(1, 0), at(2, 0)));
        assert_eq!(range(0..90), lsp_types::Range::new(at(0, 0), at(2, 4)));
        assert_eq!(range(80..90), lsp_types::Range::new(at(2, 4), at(2, 4)));
    }
}
