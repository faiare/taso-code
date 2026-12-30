//! 名前の種類（セマンティックトークン）を、開いているファイルの行の範囲だけ尋ねる。
//!
//! キーワード・文字列・コメントなど、字句で決まるものは、構文木のハイライトに任せて捨てる。

use std::ops::Range;
use std::sync::Arc;

use anyhow::Result;
use gpui_kit::component::input::{EditorState, Rope};
use gpui_kit::{AppContext as _, Context, Entity, Task};
use lsp_types::request::{SemanticTokensFullRequest, SemanticTokensRangeRequest};
use lsp_types::{
    PartialResultParams, Position, SemanticToken, SemanticTokenModifier, SemanticTokenType,
    SemanticTokensClientCapabilities, SemanticTokensClientCapabilitiesRequests,
    SemanticTokensFullOptions, SemanticTokensParams, SemanticTokensRangeParams,
    SemanticTokensRangeResult, SemanticTokensResult, SemanticTokensServerCapabilities, TokenFormat,
    WorkDoneProgressParams,
};

use super::file_requests::{Answer, Asking, FileFeatures, ask_file};
use super::inlay_hints::rows_range;
use super::position::{Encoding, from_lsp_all};
use super::{LanguageServers, Running};

/// 名前の種類。配色の名前（`function` など）に対応する。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameKind {
    Function,
    Type,
    Property,
    Constant,
    Variable,
    Attribute,
}

impl NameKind {
    /// 配色での名前。
    pub fn syntax_name(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Type => "type",
            Self::Property => "property",
            Self::Constant => "constant",
            Self::Variable => "variable",
            Self::Attribute => "attribute",
        }
    }

    /// サーバーの種類の名前から。字句で決まるものと、知らないものは `None`。
    fn of(token_type: &str) -> Option<Self> {
        Some(match token_type {
            "function" | "method" | "macro" => Self::Function,
            "type" | "class" | "enum" | "interface" | "struct" | "typeParameter"
            // ここからは、rust-analyzer と clangd の独自の種類。
            | "typeAlias" | "union" | "builtinType" | "concept" => Self::Type,
            "property" | "event" => Self::Property,
            "enumMember" | "const" | "constParameter" => Self::Constant,
            "variable" | "parameter" => Self::Variable,
            "decorator" | "derive" | "attribute" => Self::Attribute,
            _ => return None,
        })
    }
}

/// 種類の分かった、1 つの名前。
#[derive(Clone, Debug, PartialEq)]
pub struct NameToken {
    pub range: Range<usize>,
    pub kind: NameKind,
}

/// サーバーが宣言した、尋ね方と種類の番号。
#[derive(Clone, Debug)]
pub(super) struct Declared {
    /// 行の範囲だけを尋ねられるか。できなければ、ファイル全体を尋ねる。
    by_range: bool,
    /// 種類の番号が指すもの。
    kinds: Arc<[Option<NameKind>]>,
}

impl Declared {
    pub(super) fn from_server(provider: Option<&SemanticTokensServerCapabilities>) -> Option<Self> {
        let options = match provider? {
            SemanticTokensServerCapabilities::SemanticTokensOptions(options) => options,
            SemanticTokensServerCapabilities::SemanticTokensRegistrationOptions(options) => {
                &options.semantic_tokens_options
            }
        };
        let by_range = options.range == Some(true);
        let whole = !matches!(
            options.full,
            None | Some(SemanticTokensFullOptions::Bool(false))
        );
        (by_range || whole).then(|| Self {
            by_range,
            kinds: options
                .legend
                .token_types
                .iter()
                .map(|token_type| NameKind::of(token_type.as_str()))
                .collect(),
        })
    }
}

/// `initialize` で伝える、扱える形。
pub(super) fn client_capabilities() -> SemanticTokensClientCapabilities {
    SemanticTokensClientCapabilities {
        requests: SemanticTokensClientCapabilitiesRequests {
            range: Some(true),
            full: Some(SemanticTokensFullOptions::Bool(true)),
        },
        // サーバーは、ここにない種類を、近いものに替えるか、送らない。
        token_types: vec![
            SemanticTokenType::NAMESPACE,
            SemanticTokenType::TYPE,
            SemanticTokenType::CLASS,
            SemanticTokenType::ENUM,
            SemanticTokenType::INTERFACE,
            SemanticTokenType::STRUCT,
            SemanticTokenType::TYPE_PARAMETER,
            SemanticTokenType::PARAMETER,
            SemanticTokenType::VARIABLE,
            SemanticTokenType::PROPERTY,
            SemanticTokenType::ENUM_MEMBER,
            SemanticTokenType::EVENT,
            SemanticTokenType::FUNCTION,
            SemanticTokenType::METHOD,
            SemanticTokenType::MACRO,
            SemanticTokenType::DECORATOR,
        ],
        token_modifiers: Vec::<SemanticTokenModifier>::new(),
        formats: vec![TokenFormat::RELATIVE],
        // 構文木のハイライトの上に重ねる。
        augments_syntax_tokens: Some(true),
        ..Default::default()
    }
}

/// 位置を直す前の答え。
struct Raw {
    text: Rope,
    encoding: Encoding,
    kinds: Arc<[Option<NameKind>]>,
    tokens: Vec<SemanticToken>,
}

impl Raw {
    fn new<T>(answer: Answer<Option<T>>, tokens: fn(T) -> Vec<SemanticToken>) -> Option<Self> {
        Some(Self {
            text: answer.text,
            encoding: answer.encoding,
            kinds: answer.features.semantic_tokens?.kinds,
            tokens: tokens(answer.result?),
        })
    }

    /// `rows` の行にある、種類の分かった名前。
    fn names(&self, rows: &Range<usize>) -> Vec<NameToken> {
        let (mut line, mut start) = (0_u32, 0_u32);
        let mut kinds = Vec::new();
        let mut positions = Vec::new();
        for token in &self.tokens {
            // 位置は、前のものからの差で並んでいる。
            if token.delta_line > 0 {
                start = 0;
            }
            line = line.saturating_add(token.delta_line);
            start = start.saturating_add(token.delta_start);
            if line as usize >= rows.end {
                break;
            }
            if (line as usize) < rows.start {
                continue;
            }
            let kind = self.kinds.get(token.token_type as usize).copied().flatten();
            if let Some(kind) = kind {
                kinds.push(kind);
                positions.push(Position::new(line, start));
                positions.push(Position::new(line, start.saturating_add(token.length)));
            }
        }
        let offsets = from_lsp_all(&self.text, &positions, self.encoding);
        kinds
            .into_iter()
            .zip(offsets.as_chunks::<2>().0)
            .filter(|(_, [start, end])| start < end)
            .map(|(kind, [start, end])| NameToken {
                range: *start..*end,
                kind,
            })
            .collect()
    }
}

fn asking(supports: fn(&FileFeatures) -> bool) -> Asking {
    Asking {
        supports,
        is_ready: Running::is_ready,
    }
}

impl LanguageServers {
    /// `editor` の `rows` の行にある、種類の分かった名前。対応するサーバーがなければ空を返す。
    pub fn name_tokens(
        editor: Entity<EditorState>,
        rows: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<NameToken>>> {
        cx.spawn(async move |this, cx| {
            let by_range = ask_file::<SemanticTokensRangeRequest>(
                &this,
                &editor,
                asking(|features| {
                    features
                        .semantic_tokens
                        .as_ref()
                        .is_some_and(|it| it.by_range)
                }),
                |text_document, text, encoding| SemanticTokensRangeParams {
                    text_document,
                    range: rows_range(text, &rows, encoding),
                    work_done_progress_params: WorkDoneProgressParams::default(),
                    partial_result_params: PartialResultParams::default(),
                },
                cx,
            )
            .await?;
            let whole = ask_file::<SemanticTokensFullRequest>(
                &this,
                &editor,
                asking(|features| {
                    features
                        .semantic_tokens
                        .as_ref()
                        .is_some_and(|it| !it.by_range)
                }),
                |text_document, _, _| SemanticTokensParams {
                    text_document,
                    work_done_progress_params: WorkDoneProgressParams::default(),
                    partial_result_params: PartialResultParams::default(),
                },
                cx,
            )
            .await?;
            let by_range = by_range.into_iter().filter_map(|answer| {
                Raw::new(answer, |result| match result {
                    SemanticTokensRangeResult::Tokens(tokens) => tokens.data,
                    SemanticTokensRangeResult::Partial(tokens) => tokens.data,
                })
            });
            let whole = whole.into_iter().filter_map(|answer| {
                Raw::new(answer, |result| match result {
                    SemanticTokensResult::Tokens(tokens) => tokens.data,
                    SemanticTokensResult::Partial(tokens) => tokens.data,
                })
            });
            let answers: Vec<Raw> = by_range.chain(whole).collect();
            Ok(cx
                .background_spawn(async move {
                    answers.iter().flat_map(|raw| raw.names(&rows)).collect()
                })
                .await)
        })
    }
}

#[cfg(test)]
mod tests {
    use lsp_types::SemanticTokensOptions;
    use serde_json::json;

    use super::*;

    fn raw(encoding: Encoding, data: &[[u32; 4]]) -> Raw {
        Raw {
            text: Rope::from("fn a(b: C) {}\n/*😀*/ a(D);\n\nlast\n"),
            encoding,
            kinds: ["function", "keyword", "parameter", "class"]
                .map(NameKind::of)
                .into(),
            tokens: data
                .iter()
                .map(
                    |[delta_line, delta_start, length, token_type]| SemanticToken {
                        delta_line: *delta_line,
                        delta_start: *delta_start,
                        length: *length,
                        token_type: *token_type,
                        token_modifiers_bitset: 0,
                    },
                )
                .collect(),
        }
    }

    fn listed(raw: &Raw, rows: Range<usize>) -> Vec<(String, NameKind)> {
        let text = raw.text.to_string();
        raw.names(&rows)
            .into_iter()
            .map(|name| (text[name.range].to_owned(), name.kind))
            .collect()
    }

    #[test]
    fn names_in_the_rows_are_read_and_keywords_are_left_to_the_syntax() {
        let raw = raw(
            Encoding::Utf16,
            &[
                [0, 0, 2, 1],
                [0, 3, 1, 0],
                [0, 2, 1, 2],
                [0, 3, 1, 3],
                [1, 7, 1, 0],
                [0, 2, 1, 3],
                [2, 0, 4, 0],
            ],
        );
        let (function, class) = (NameKind::Function, NameKind::Type);
        assert_eq!(
            listed(&raw, 0..1),
            [
                ("a".into(), function),
                ("b".into(), NameKind::Variable),
                ("C".into(), class)
            ]
        );
        assert_eq!(
            listed(&raw, 1..3),
            [("a".into(), function), ("D".into(), class)]
        );
    }

    #[test]
    fn numbers_outside_the_text_or_the_legend_do_not_break_the_rest() {
        let raw = raw(
            Encoding::Utf8,
            &[
                [0, 3, 1, 0],
                [0, 1, 1, 99],
                [0, 200, 5, 0],
                [3, 0, u32::MAX, 0],
                [u32::MAX, u32::MAX, u32::MAX, 0],
                [u32::MAX, 0, 1, 0],
            ],
        );
        assert_eq!(
            listed(&raw, 0..usize::MAX),
            [
                ("a".into(), NameKind::Function),
                ("last".into(), NameKind::Function)
            ]
        );
    }

    #[test]
    fn the_way_to_ask_follows_what_the_server_declares() {
        let by_range = |options: serde_json::Value| {
            let options: SemanticTokensOptions = serde_json::from_value(options).unwrap();
            Declared::from_server(Some(&options.into())).map(|declared| declared.by_range)
        };
        let legend = json!({"tokenTypes": ["class"], "tokenModifiers": []});
        assert_eq!(
            by_range(json!({"legend": legend, "range": true, "full": true})),
            Some(true)
        );
        assert_eq!(
            by_range(json!({"legend": legend, "full": {"delta": true}})),
            Some(false)
        );
        assert_eq!(by_range(json!({"legend": legend, "full": false})), None);
        assert_eq!(by_range(json!({"legend": legend})), None);
        assert!(Declared::from_server(None).is_none());
    }
}
