//! コードの整形の設定。使う手段と試す順番、言語ごとの上書きと、使うフォーマッタ。
//!
//! `formattingOrder` にすべての言語の順番を、`languageFormatting` に言語ごとの上書き
//! （`{"php": {"order": […], "formatter": "pint"}}`）を書く。

use gpui_kit::App;
use serde_json::{Map, Value};

use super::{Item, Settings};
use crate::formatter::Tool;

/// 整形の手段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// プロジェクトのフォーマッタ。
    Formatter,
    LanguageServer,
    /// 構文を読まずに、空白だけを整える。いつでもできるので、これより後の手段は試されない。
    Whitespace,
}

impl Method {
    /// 既定の順番。
    pub const ALL: [Self; 3] = [Self::Formatter, Self::LanguageServer, Self::Whitespace];

    /// ファイルでの値。保存に使うので変えない。
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Formatter => "formatter",
            Self::LanguageServer => "languageServer",
            Self::Whitespace => "whitespace",
        }
    }
}

/// 言語ごとに変えられる言語の、ファイルでの名前と画面での名前。フォーマッタか言語サーバーを
/// 使えるものだけを並べる。
pub const LANGUAGES: [(&str, &str); 27] = [
    ("astro", "Astro"),
    ("blade", "Blade"),
    ("c", "C"),
    ("cpp", "C++"),
    ("css", "CSS / SCSS / Less"),
    ("dart", "Dart"),
    ("containerfile", "Dockerfile"),
    ("go", "Go"),
    ("graphql", "GraphQL"),
    ("html", "HTML"),
    ("javascript", "JavaScript"),
    ("json", "JSON"),
    ("lua", "Lua"),
    ("markdown", "Markdown"),
    ("php", "PHP"),
    ("proto", "Protocol Buffers"),
    ("python", "Python"),
    ("ruby", "Ruby"),
    ("rust", "Rust"),
    ("bash", "Shell"),
    ("svelte", "Svelte"),
    ("swift", "Swift"),
    ("hcl", "Terraform / HCL"),
    ("toml", "TOML"),
    ("typescript", "TypeScript"),
    ("vue", "Vue"),
    ("yaml", "YAML"),
];

const ORDER: &str = "order";
const FORMATTER: &str = "formatter";

/// `language`（`languages::language_for`）の設定の、ファイルでの名前。
fn language_key(language: &str) -> &str {
    match language {
        "tsx" => "typescript",
        _ => language,
    }
}

/// ファイルでのフォーマッタの名前。保存に使うので変えない。
fn tool_key(tool: Tool) -> &'static str {
    match tool {
        Tool::Rustfmt => "rustfmt",
        Tool::Gofmt => "gofmt",
        Tool::Ruff => "ruff",
        Tool::Black => "black",
        Tool::Pint => "pint",
        Tool::PhpCsFixer => "phpCsFixer",
        Tool::Oxfmt => "oxfmt",
        Tool::Biome => "biome",
        Tool::Prettier => "prettier",
    }
}

/// 順番として読む。知らない手段があれば、全体をおかしな値とみなす。
fn read_order(value: &Value) -> Option<Vec<Method>> {
    let mut order = Vec::new();
    for value in value.as_array()? {
        let method = Method::ALL
            .into_iter()
            .find(|method| value.as_str() == Some(method.key()))?;
        if !order.contains(&method) && !order.contains(&Method::Whitespace) {
            order.push(method);
        }
    }
    Some(order)
}

fn write_order(order: &[Method]) -> Value {
    order.iter().map(|method| method.key()).collect()
}

impl Settings {
    /// 整形に使う手段を、試す順に並べたもの。`language` が `None` なら、すべての言語の既定。
    pub fn formatting_order(language: Option<&str>, cx: &App) -> Vec<Method> {
        language
            .and_then(|language| Self::language_value(language, cx)?.get(ORDER))
            .and_then(read_order)
            .or_else(|| read_order(Self::value(Item::FormattingOrder, cx)?))
            .unwrap_or_else(|| Method::ALL.to_vec())
    }

    /// `language` に使うと選んだフォーマッタ。`None` なら、プロジェクトの設定から選ぶ。
    pub fn chosen_formatter(language: &str, cx: &App) -> Option<Tool> {
        let key = Self::language_value(language, cx)?.get(FORMATTER)?;
        Tool::for_language(language)
            .into_iter()
            .find(|tool| key.as_str() == Some(tool_key(*tool)))
    }

    /// `language`（`None` なら、すべての言語の既定）の整形を変えているか。
    pub fn is_formatting_changed(language: Option<&str>, cx: &App) -> bool {
        match language {
            None => Self::is_changed(Item::FormattingOrder, cx),
            Some(language) => Self::language_value(language, cx).is_some_and(|value| match value {
                Value::Object(values) => {
                    values.contains_key(ORDER) || values.contains_key(FORMATTER)
                }
                _ => true,
            }),
        }
    }

    pub fn set_formatting_order(language: Option<&str>, order: &[Method], cx: &mut App) {
        let Some(language) = language else {
            let value = (order != Method::ALL).then(|| write_order(order));
            return Self::set(Item::FormattingOrder, value, cx);
        };
        // すべての言語の既定と同じなら、上書きしない。
        let value = (order != Self::formatting_order(None, cx)).then(|| write_order(order));
        Self::set_language_values(language, vec![(ORDER, value)], cx);
    }

    /// `None` なら、プロジェクトの設定から選ぶ。
    pub fn set_chosen_formatter(language: &str, tool: Option<Tool>, cx: &mut App) {
        let value = tool.map(|tool| tool_key(tool).into());
        Self::set_language_values(language, vec![(FORMATTER, value)], cx);
    }

    /// `language`（`None` なら、すべての言語の既定）の整形を既定に戻す。
    pub fn reset_formatting(language: Option<&str>, cx: &mut App) {
        match language {
            None => Self::reset(Item::FormattingOrder, cx),
            Some(language) => {
                Self::set_language_values(language, vec![(ORDER, None), (FORMATTER, None)], cx);
            }
        }
    }

    fn language_value<'a>(language: &str, cx: &'a App) -> Option<&'a Value> {
        Self::value(Item::LanguageFormatting, cx)?.get(language_key(language))
    }

    /// `language` の上書きの `changes` だけを変える。ほかの言語と、知らない項目は残す。
    fn set_language_values(
        language: &str,
        changes: Vec<(&'static str, Option<Value>)>,
        cx: &mut App,
    ) {
        let object = |value| match value {
            Some(Value::Object(values)) => values,
            _ => Map::new(),
        };
        Self::update(
            Item::LanguageFormatting,
            |languages| {
                let mut languages = object(languages);
                let mut values = object(languages.remove(language_key(language)));
                for (key, value) in changes {
                    match value {
                        Some(value) => values.insert(key.to_owned(), value),
                        None => values.remove(key),
                    };
                }
                if !values.is_empty() {
                    languages.insert(language_key(language).to_owned(), Value::Object(values));
                }
                (!languages.is_empty()).then_some(Value::Object(languages))
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui_kit::TestAppContext;
    use serde_json::{Value, json};

    use super::{LANGUAGES, Method, Settings};
    use crate::formatter::Tool;
    use crate::lsp::ServerKind;

    /// `contents` の設定ファイルで始めて `change` を行い、保存された中身を返す。
    fn saved_after(
        contents: &Value,
        cx: &mut TestAppContext,
        change: impl FnOnce(&mut gpui_kit::App),
    ) -> Value {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, contents.to_string()).unwrap();
        cx.update(|cx| {
            Settings::init_with_file(Some(file.clone()), cx);
            change(cx);
        });
        cx.run_until_parked();
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap()
    }

    #[gpui_kit::test]
    fn a_language_follows_the_common_order_until_it_is_overridden(cx: &mut TestAppContext) {
        use Method::{Formatter, LanguageServer, Whitespace};
        let saved = saved_after(&json!({}), cx, |cx| {
            assert_eq!(Settings::formatting_order(Some("php"), cx), Method::ALL);
            Settings::set_formatting_order(None, &[LanguageServer, Whitespace], cx);
            Settings::set_formatting_order(Some("php"), &[Formatter], cx);
            Settings::set_formatting_order(Some("rust"), &[], cx);
            assert_eq!(Settings::formatting_order(Some("php"), cx), [Formatter]);
            assert_eq!(Settings::formatting_order(Some("rust"), cx), []);
            assert_eq!(
                Settings::formatting_order(Some("go"), cx),
                [LanguageServer, Whitespace]
            );
            assert!(!Settings::is_formatting_changed(Some("go"), cx));
        });
        assert_eq!(
            saved,
            json!({
                "formattingOrder": ["languageServer", "whitespace"],
                "languageFormatting": {"php": {"order": ["formatter"]}, "rust": {"order": []}},
            })
        );

        // 既定と同じにしても、既定に戻しても、ファイルから消える。
        let saved = saved_after(&saved, cx, |cx| {
            Settings::set_formatting_order(Some("php"), &[LanguageServer, Whitespace], cx);
            Settings::reset_formatting(Some("rust"), cx);
            Settings::set_formatting_order(None, &Method::ALL, cx);
        });
        assert_eq!(saved, json!({}));
    }

    #[gpui_kit::test]
    fn the_formatter_is_chosen_for_each_language(cx: &mut TestAppContext) {
        let saved = saved_after(&json!({}), cx, |cx| {
            Settings::set_chosen_formatter("php", Some(Tool::PhpCsFixer), cx);
            Settings::set_chosen_formatter("typescript", Some(Tool::Biome), cx);
            assert_eq!(
                Settings::chosen_formatter("php", cx),
                Some(Tool::PhpCsFixer)
            );
            // TSX は、TypeScript と同じ設定に従う。
            assert_eq!(Settings::chosen_formatter("tsx", cx), Some(Tool::Biome));
            assert_eq!(Settings::chosen_formatter("javascript", cx), None);
            Settings::set_chosen_formatter("typescript", None, cx);
        });
        assert_eq!(
            saved,
            json!({"languageFormatting": {"php": {"formatter": "phpCsFixer"}}})
        );
    }

    #[gpui_kit::test]
    fn unknown_values_are_kept_and_not_used(cx: &mut TestAppContext) {
        let contents = json!({
            "formattingOrder": ["formatter", "future"],
            "languageFormatting": {
                "php": {"formatter": "black", "future": 1},
                "cobol": {"order": ["formatter"]},
                "go": 3,
            },
        });
        let saved = saved_after(&contents, cx, |cx| {
            assert_eq!(Settings::formatting_order(None, cx), Method::ALL);
            assert_eq!(Settings::formatting_order(Some("go"), cx), Method::ALL);
            assert_eq!(Settings::chosen_formatter("php", cx), None);
            assert!(Settings::is_formatting_changed(Some("go"), cx));
            Settings::reset_formatting(Some("php"), cx);
        });
        assert_eq!(
            saved,
            json!({
                "formattingOrder": ["formatter", "future"],
                "languageFormatting": {
                    "php": {"future": 1},
                    "cobol": {"order": ["formatter"]},
                    "go": 3,
                },
            })
        );
    }

    #[gpui_kit::test]
    fn nothing_is_tried_after_tidying_whitespace(cx: &mut TestAppContext) {
        let contents = json!({"formattingOrder": [
            "languageServer", "languageServer", "whitespace", "formatter"
        ]});
        saved_after(&contents, cx, |cx| {
            assert_eq!(
                Settings::formatting_order(None, cx),
                [Method::LanguageServer, Method::Whitespace]
            );
        });
    }

    #[gpui_kit::test]
    fn an_override_written_while_running_is_not_lost(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        cx.update(|cx| Settings::init_with_file(Some(file.clone()), cx));
        fs::write(&file, r#"{"languageFormatting": {"go": {"order": []}}}"#).unwrap();
        cx.update(|cx| Settings::set_chosen_formatter("php", Some(Tool::Pint), cx));
        cx.run_until_parked();
        let saved: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(
            saved,
            json!({"languageFormatting": {
                "go": {"order": []},
                "php": {"formatter": "pint"},
            }})
        );
    }

    #[test]
    fn every_language_has_a_formatter_or_a_language_server() {
        for (language, _) in LANGUAGES {
            assert!(
                !Tool::for_language(language).is_empty()
                    || ServerKind::for_language(language).is_some_and(ServerKind::is_formatter),
                "{language}"
            );
        }
    }
}
