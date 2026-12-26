//! 配色の設定。ライトとダークのそれぞれで、組み込みの配色と、その上に重ねる色を選ぶ。

use gpui_kit::{App, SharedString};
use serde_json::{Map, Value};

use super::{Item, Settings};
use crate::localization::{tr, tr_format};

/// 組み込みの配色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorScheme {
    #[default]
    Default,
    JetBrains,
    GitHub,
    Gruvbox,
    Everforest,
    HighContrast,
}

impl ColorScheme {
    pub const ALL: [Self; 6] = [
        Self::Default,
        Self::JetBrains,
        Self::GitHub,
        Self::Gruvbox,
        Self::Everforest,
        Self::HighContrast,
    ];

    /// ファイルでの値。保存に使うので変えない。
    fn key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::JetBrains => "jetbrains",
            Self::GitHub => "github",
            Self::Gruvbox => "gruvbox",
            Self::Everforest => "everforest",
            Self::HighContrast => "highContrast",
        }
    }

    fn read(value: &Value) -> Option<Self> {
        let key = value.as_str()?;
        Self::ALL.into_iter().find(|scheme| scheme.key() == key)
    }
}

/// 利用者が変えられる色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorRole {
    Background,
    Foreground,
    Accent,
    Selection,
    Keyword,
    String,
    Number,
    Comment,
    Function,
    Type,
    Property,
    Variable,
    Tag,
    Attribute,
}

impl ColorRole {
    /// 画面に並べる順。
    pub const ALL: [Self; 14] = [
        Self::Background,
        Self::Foreground,
        Self::Accent,
        Self::Selection,
        Self::Keyword,
        Self::String,
        Self::Number,
        Self::Comment,
        Self::Function,
        Self::Type,
        Self::Property,
        Self::Variable,
        Self::Tag,
        Self::Attribute,
    ];

    /// ファイルでの名前。保存に使うので変えない。
    pub fn key(self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Foreground => "foreground",
            Self::Accent => "accent",
            Self::Selection => "selection",
            Self::Keyword => "keyword",
            Self::String => "string",
            Self::Number => "number",
            Self::Comment => "comment",
            Self::Function => "function",
            Self::Type => "type",
            Self::Property => "property",
            Self::Variable => "variable",
            Self::Tag => "tag",
            Self::Attribute => "attribute",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Background => tr!("背景", "Background", "배경"),
            Self::Foreground => tr!("文字", "Text", "텍스트"),
            Self::Accent => tr!("強調", "Accent", "강조"),
            Self::Selection => tr!("選択した文字の背景", "Text selection", "텍스트 선택 영역"),
            Self::Keyword => tr!("キーワード", "Keywords", "키워드"),
            Self::String => tr!("文字列", "Strings", "문자열"),
            Self::Number => tr!("数値と定数", "Numbers and constants", "숫자와 상수"),
            Self::Comment => tr!("コメント", "Comments", "주석"),
            Self::Function => tr!("関数", "Functions", "함수"),
            Self::Type => tr!("型", "Types", "타입"),
            Self::Property => tr!("プロパティ", "Properties", "속성(프로퍼티)"),
            Self::Variable => tr!("変数", "Variables", "변수"),
            Self::Tag => tr!("タグ", "Tags", "태그"),
            Self::Attribute => tr!("属性", "Attributes", "속성(어트리뷰트)"),
        }
    }
}

/// 配色に重ねる色。色は `0xRRGGBB`。
pub type Overrides = Vec<(ColorRole, u32)>;

/// `#RRGGBB` を読む。透ける色は、後ろの窓やほかの文字が見えてしまうので使えない。
fn read_color(value: &Value) -> Option<u32> {
    let digits = value.as_str()?.strip_prefix('#')?;
    let is_hex = digits.len() == 6 && digits.bytes().all(|digit| digit.is_ascii_hexdigit());
    is_hex.then(|| u32::from_str_radix(digits, 16).ok())?
}

fn scheme_item(dark: bool) -> Item {
    if dark {
        Item::DarkColors
    } else {
        Item::LightColors
    }
}

/// 重ねる色のファイルでの名前。
fn mode_key(dark: bool) -> &'static str {
    if dark { "dark" } else { "light" }
}

fn object(value: Option<Value>) -> Map<String, Value> {
    match value {
        Some(Value::Object(values)) => values,
        _ => Map::new(),
    }
}

impl Settings {
    /// ライトかダークで使う配色。
    pub fn color_scheme(dark: bool, cx: &App) -> ColorScheme {
        Self::value(scheme_item(dark), cx)
            .and_then(ColorScheme::read)
            .unwrap_or_default()
    }

    pub fn set_color_scheme(dark: bool, scheme: ColorScheme, cx: &mut App) {
        let value = (scheme != ColorScheme::default()).then(|| scheme.key().into());
        Self::set(scheme_item(dark), value, cx);
    }

    /// 配色に重ねる色。読めないものは除く。
    pub fn color_overrides(dark: bool, cx: &App) -> Overrides {
        let Some(colors) =
            Self::value(Item::Colors, cx).and_then(|colors| colors.get(mode_key(dark)))
        else {
            return Vec::new();
        };
        ColorRole::ALL
            .into_iter()
            .filter_map(|role| Some((role, read_color(colors.get(role.key())?)?)))
            .collect()
    }

    /// `None` なら配色の色に戻す。
    pub fn set_color(dark: bool, role: ColorRole, color: Option<u32>, cx: &mut App) {
        Self::update_colors(
            dark,
            |colors| {
                match color {
                    Some(color) => {
                        colors.insert(role.key().to_owned(), format!("#{color:06X}").into())
                    }
                    None => colors.remove(role.key()),
                };
            },
            cx,
        );
    }

    /// 重ねた色を、読めないものも含めてすべてなくす。
    pub fn reset_colors(dark: bool, cx: &mut App) {
        Self::update_colors(dark, Map::clear, cx);
    }

    /// 重ねる色が、読めないものも含めて書いてあるか。
    pub fn has_color_overrides(dark: bool, cx: &App) -> bool {
        Self::value(Item::Colors, cx)
            .is_some_and(|colors| !colors.is_object() || colors.get(mode_key(dark)).is_some())
    }

    /// `dark` の側の色だけを変える。もう一方と、知らない項目は残す。
    fn update_colors(dark: bool, change: impl FnOnce(&mut Map<String, Value>), cx: &mut App) {
        Self::update(
            Item::Colors,
            |saved| {
                let mut saved = object(saved);
                let mut colors = object(saved.remove(mode_key(dark)));
                change(&mut colors);
                if !colors.is_empty() {
                    saved.insert(mode_key(dark).to_owned(), Value::Object(colors));
                }
                (!saved.is_empty()).then_some(Value::Object(saved))
            },
            cx,
        );
    }

    /// ファイルに書いてあるが使えない配色と色について、利用者に知らせること。
    pub fn color_problem(cx: &App) -> Option<SharedString> {
        let mut lines = Vec::new();
        for item in [Item::LightColors, Item::DarkColors] {
            if let Some(value) =
                Self::value(item, cx).filter(|value| ColorScheme::read(value).is_none())
            {
                let key = item.key();
                lines.push(tr_format!(
                    "{key} の {value} という配色はないため、既定の配色を使っています。",
                    "There is no color scheme {value} for {key}, so the default is used.",
                    "{key}에 지정한 {value} 색 구성표가 없어 기본값을 사용합니다."
                ));
            }
        }
        if let Some(colors) = Self::value(Item::Colors, cx) {
            let mut unusable = Vec::new();
            find_unusable(colors, &mut unusable);
            let key = Item::Colors.key();
            lines.extend(unusable.into_iter().map(|entry| {
                tr_format!(
                    "{key} の {entry} は読めないため、使っていません。",
                    "{entry} in {key} can't be read and is not used.",
                    "{key}의 {entry}은(는) 읽을 수 없어 사용하지 않습니다."
                )
            }));
        }
        (!lines.is_empty()).then(|| lines.join("\n").into())
    }
}

/// 重ねる色のうち、使えないものを `dark.keyword: "red"` の形で集める。
fn find_unusable(colors: &Value, unusable: &mut Vec<String>) {
    let Some(modes) = colors.as_object() else {
        unusable.push(colors.to_string());
        return;
    };
    for (mode, colors) in modes {
        let is_known = [false, true].map(mode_key).contains(&mode.as_str());
        let Some(colors) = colors.as_object().filter(|_| is_known) else {
            unusable.push(format!("{mode}: {colors}"));
            continue;
        };
        for (name, value) in colors {
            let is_known = ColorRole::ALL.iter().any(|role| role.key() == name);
            if !is_known || read_color(value).is_none() {
                unusable.push(format!("{mode}.{name}: {value}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui_kit::{App, TestAppContext};
    use serde_json::{Value, json};

    use super::{ColorRole, ColorScheme};
    use crate::settings::Settings;

    /// `contents` の設定ファイルで始めて `change` を行い、保存された中身を返す。
    fn saved_after(
        contents: &Value,
        cx: &mut TestAppContext,
        change: impl FnOnce(&mut App),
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
    fn light_and_dark_are_chosen_separately(cx: &mut TestAppContext) {
        let saved = saved_after(&json!({}), cx, |cx| {
            Settings::set_color_scheme(true, ColorScheme::Gruvbox, cx);
            Settings::set_color(true, ColorRole::Keyword, Some(0x00ff_8800), cx);
            Settings::set_color(false, ColorRole::Keyword, Some(0x0000_0aff), cx);
            assert_eq!(Settings::color_scheme(false, cx), ColorScheme::Default);
            assert_eq!(Settings::color_scheme(true, cx), ColorScheme::Gruvbox);
            assert_eq!(
                Settings::color_overrides(true, cx),
                [(ColorRole::Keyword, 0x00ff_8800)]
            );
        });
        assert_eq!(
            saved,
            json!({
                "darkColors": "gruvbox",
                "colors": {"dark": {"keyword": "#FF8800"}, "light": {"keyword": "#000AFF"}},
            })
        );

        // 既定に戻すと、ファイルから消える。もう一方の側は変えない。
        let saved = saved_after(&saved, cx, |cx| {
            Settings::set_color_scheme(true, ColorScheme::Default, cx);
            Settings::set_color(true, ColorRole::Keyword, None, cx);
            assert!(!Settings::has_color_overrides(true, cx));
        });
        assert_eq!(saved, json!({"colors": {"light": {"keyword": "#000AFF"}}}));
        let saved = saved_after(&saved, cx, |cx| Settings::reset_colors(false, cx));
        assert_eq!(saved, json!({}));
    }

    #[gpui_kit::test]
    fn values_that_cannot_be_read_are_told_and_only_they_are_ignored(cx: &mut TestAppContext) {
        let contents = json!({
            "lightColors": "solarized",
            "darkColors": "github",
            "colors": {
                "dark": {"keyword": "red", "string": "#00ff00", "number": "#12345", "future": "#000000"},
                "sepia": {"string": "#00ff00"},
            },
        });
        let saved = saved_after(&contents, cx, |cx| {
            assert_eq!(Settings::color_scheme(false, cx), ColorScheme::Default);
            assert_eq!(Settings::color_scheme(true, cx), ColorScheme::GitHub);
            assert_eq!(
                Settings::color_overrides(true, cx),
                [(ColorRole::String, 0x0000_ff00)]
            );
            let problem = Settings::color_problem(cx).unwrap();
            for told in [
                "solarized",
                "dark.keyword",
                "dark.number",
                "dark.future",
                "sepia",
            ] {
                assert!(problem.contains(told), "{told}: {problem}");
            }
            assert!(!problem.contains("dark.string"), "{problem}");
            Settings::set_color(true, ColorRole::Comment, Some(0x0088_8888), cx);
        });
        // 読めない値も、消さずに残す。
        assert_eq!(saved["colors"]["dark"]["keyword"], "red");
        assert_eq!(saved["colors"]["sepia"], contents["colors"]["sepia"]);

        // 全体がおかしな形でも、色を選べば書き直せる。
        let saved = saved_after(&json!({"colors": 3}), cx, |cx| {
            assert!(Settings::color_problem(cx).is_some());
            assert!(Settings::has_color_overrides(true, cx));
            Settings::set_color(true, ColorRole::Accent, Some(0x00ff_0000), cx);
            assert_eq!(Settings::color_problem(cx), None);
        });
        assert_eq!(saved, json!({"colors": {"dark": {"accent": "#FF0000"}}}));
    }
}
