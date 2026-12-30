//! カーソルの位置と同じシンボルを使っている所を、開いているファイルの中だけで尋ねる。

use std::ops::Range;

use anyhow::Result;
use gpui_kit::component::input::EditorState;
use gpui_kit::{Context, Entity, Task};
use lsp_types::request::DocumentHighlightRequest;
use lsp_types::{
    DocumentHighlight, DocumentHighlightKind, DocumentHighlightParams, PartialResultParams,
    TextDocumentPositionParams, WorkDoneProgressParams,
};

use super::file_requests::{Answer, Asking, ask_file};
use super::position::{from_lsp_all, to_lsp};
use super::{LanguageServers, Running};

/// 同じシンボルの 1 か所。
#[derive(Clone, Debug, PartialEq)]
pub struct Occurrence {
    pub range: Range<usize>,
    /// 値を書き換えている所か。
    pub writes: bool,
}

impl LanguageServers {
    /// `editor` のカーソルの位置と同じシンボルを尋ねる。対応するサーバーがなければ空を返す。
    ///
    /// 答えの位置は、尋ねたときの本文のもの。編集されたら、待つ側が Task を捨てる。
    pub fn occurrences(
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<Occurrence>>> {
        let offset = editor.read(cx).cursor();
        cx.spawn(async move |this, cx| {
            let asking = Asking {
                supports: |features| features.occurrences,
                is_ready: Running::is_ready,
            };
            let answers = ask_file::<DocumentHighlightRequest>(
                &this,
                &editor,
                asking,
                |text_document, text, encoding| DocumentHighlightParams {
                    text_document_position_params: TextDocumentPositionParams {
                        text_document,
                        position: to_lsp(text, offset, encoding),
                    },
                    work_done_progress_params: WorkDoneProgressParams::default(),
                    partial_result_params: PartialResultParams::default(),
                },
                cx,
            )
            .await?;
            Ok(merge(answers))
        })
    }
}

/// すべてのサーバーの答えを、位置の順に並べる。同じ範囲は 1 つにする。
fn merge(answers: Vec<Answer<Option<Vec<DocumentHighlight>>>>) -> Vec<Occurrence> {
    let mut found = Vec::new();
    for answer in answers {
        let highlights = answer.result.unwrap_or_default();
        let positions: Vec<_> = highlights
            .iter()
            .flat_map(|highlight| [highlight.range.start, highlight.range.end])
            .collect();
        let offsets = from_lsp_all(&answer.text, &positions, answer.encoding);
        found.extend(
            highlights
                .iter()
                .zip(offsets.as_chunks::<2>().0)
                .filter(|(_, [start, end])| start < end)
                .map(|(highlight, [start, end])| Occurrence {
                    range: *start..*end,
                    writes: highlight.kind == Some(DocumentHighlightKind::WRITE),
                }),
        );
    }
    found.sort_by_key(|occurrence| (occurrence.range.start, occurrence.range.end));
    found.dedup_by(|later, kept| {
        let same = later.range == kept.range;
        kept.writes |= same && later.writes;
        same
    });
    found
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::Rope;
    use lsp_types::{DocumentHighlight, DocumentHighlightKind, Position, Range};

    use super::super::Encoding;
    use super::super::file_requests::FileFeatures;
    use super::*;

    fn highlight(
        line: u32,
        (start, end): (u32, u32),
        kind: Option<DocumentHighlightKind>,
    ) -> DocumentHighlight {
        DocumentHighlight {
            range: Range::new(Position::new(line, start), Position::new(line, end)),
            kind,
        }
    }

    fn answer(
        encoding: Encoding,
        result: Option<Vec<DocumentHighlight>>,
    ) -> Answer<Option<Vec<DocumentHighlight>>> {
        Answer {
            text: Rope::from("😀 a = a;\nb\n"),
            encoding,
            kind: super::super::ServerKind::Php,
            features: FileFeatures::declared(&lsp_types::ServerCapabilities::default()),
            result,
        }
    }

    #[test]
    fn answers_are_merged_in_the_order_of_the_text() {
        let write = Some(DocumentHighlightKind::WRITE);
        let found = merge(vec![
            answer(
                Encoding::Utf16,
                Some(vec![highlight(0, (7, 8), None), highlight(0, (3, 4), None)]),
            ),
            answer(Encoding::Utf8, Some(vec![highlight(0, (5, 6), write)])),
            answer(Encoding::Utf8, None),
        ]);
        let occurrence = |range, writes| Occurrence { range, writes };
        assert_eq!(found, [occurrence(5..6, true), occurrence(9..10, false)]);
    }

    #[test]
    fn empty_reversed_and_outside_ranges_are_dropped() {
        let found = merge(vec![answer(
            Encoding::Utf32,
            Some(vec![
                highlight(0, (2, 2), None),
                highlight(0, (4, 2), None),
                highlight(90, (0, 4), None),
                highlight(1, (0, 90), None),
            ]),
        )]);
        let last = Occurrence {
            range: 12..13,
            writes: false,
        };
        assert_eq!(found, [last]);
    }
}
