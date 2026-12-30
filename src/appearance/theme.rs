//! 配色（`palette`）と利用者が重ねた色から、部品のテーマを組み立てる。
//!
//! 配色の色は、文字なら 4.5:1、境目なら 3:1 に足りなければ明暗を動かして使う。利用者が選んだ色は、
//! そのまま使う。

use gpui_kit::component::ThemeConfig;
use gpui_kit::{Hsla, black, rgb, white};
use serde_json::{Map, Value, json};

use super::contrast::{EDGE, TEXT, black_or_white, blend, mix, readable};
use super::palette::{Palette, palette};
use super::to_u32;
use crate::settings::colors::{ColorRole, ColorScheme, Overrides};

type Colors = Map<String, Value>;

/// 部品のテーマ。既定の配色は、部品の既定 `base` のうち、重ねた色に関わるところだけを直す。
pub fn config(
    scheme: ColorScheme,
    dark: bool,
    overrides: &Overrides,
    base: &ThemeConfig,
) -> serde_json::Result<ThemeConfig> {
    let mut config = if scheme == ColorScheme::Default {
        serde_json::to_value(base)?
    } else {
        json!({
            "name": format!("{scheme:?} {}", if dark { "Dark" } else { "Light" }),
            "mode": if dark { "dark" } else { "light" },
            "colors": {},
            "highlight": {"syntax": {}},
        })
    };
    let source = Source {
        palette: palette(scheme, dark),
        is_whole: scheme != ColorScheme::Default,
        overrides,
    };
    source.write(&mut config);
    serde_json::from_value(config)
}

/// 部品の既定のテーマに、本文の文字と見分けられない色の代わりを入れたもの。起動のたびに使うので、
/// 色の全体は組み立てない。
pub fn default_config(dark: bool, base: &ThemeConfig) -> serde_json::Result<ThemeConfig> {
    let palette = palette(ColorScheme::Default, dark);
    let style = |value| serde_json::from_value(json!({"color": hex(color(value))}));
    let mut config = base.clone();
    let highlight = config.highlight.get_or_insert_default();
    highlight.syntax.property = style(palette.property)?;
    highlight.syntax.variable = style(palette.variable)?;
    // 部品の既定は不透明で、行に付けた色を隠す。地に重ねて同じ色になる、透ける色にする。
    let active_line = if dark {
        white().opacity(0.053)
    } else {
        black().opacity(0.04)
    };
    highlight.editor_active_line = serde_json::from_value(hex(active_line))?;
    Ok(config)
}

fn color(value: u32) -> Hsla {
    rgb(value).into()
}

/// 透ける色も書けるよう、`#RRGGBBAA` にする。
fn hex(color: Hsla) -> Value {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "0〜255 に収まる"
    )]
    let alpha = (color.a.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:06x}{alpha:02x}", to_u32(color)).into()
}

fn put(colors: &mut Colors, names: &[&str], color: Hsla) {
    for name in names {
        colors.insert((*name).to_owned(), hex(color));
    }
}

/// 組み立てのもと。
struct Source<'a> {
    palette: &'a Palette,
    /// 重ねた色に関わらないところも、すべて `palette` から作るか。
    is_whole: bool,
    overrides: &'a Overrides,
}

impl Source<'_> {
    fn chosen(&self, role: ColorRole) -> Option<Hsla> {
        self.overrides
            .iter()
            .find(|(chosen, _)| *chosen == role)
            .map(|(_, value)| color(*value))
    }

    fn write(&self, config: &mut Value) {
        let background = self.chosen(ColorRole::Background);
        let surfaces = Surfaces::new(self, background);
        let changes_surfaces = background.is_some() || self.chosen(ColorRole::Foreground).is_some();
        let mut colors = Colors::new();
        let mut highlight = Colors::new();
        let mut syntax = Colors::new();
        if self.is_whole || changes_surfaces {
            surfaces.write(&mut colors);
            surfaces.write_editor(&mut highlight);
        }
        if self.is_whole || background.is_some() {
            self.write_hues(&surfaces, &mut colors, &mut highlight);
        }
        if self.is_whole || self.chosen(ColorRole::Accent).is_some() {
            Self::write_accent(&surfaces, &mut colors);
        }
        if self.is_whole || self.chosen(ColorRole::Selection).is_some() {
            let selection = self.chosen(ColorRole::Selection);
            let selection = selection.unwrap_or_else(|| color(self.palette.selection));
            put(&mut colors, &["selection.background"], selection);
        }
        for (role, value, names) in self.syntax() {
            let color = match self.chosen(role) {
                Some(color) => color,
                None if self.is_whole || background.is_some() => {
                    readable(color(value), &surfaces.behind_code, TEXT)
                }
                None => continue,
            };
            for name in names {
                syntax.insert((*name).to_owned(), json!({"color": hex(color)}));
            }
        }
        if self.is_whole || changes_surfaces {
            // 文字列の中に埋め込んだ式の地の色。
            syntax.insert(
                "embedded".to_owned(),
                json!({"color": hex(surfaces.foreground)}),
            );
        }
        if self.is_whole {
            write_styles(&mut syntax);
        }
        extend(&mut config["colors"], colors);
        extend(&mut config["highlight"]["syntax"], syntax);
        extend(&mut config["highlight"], highlight);
    }

    /// 構文の色と、それを使う部分の名前。
    fn syntax(&self) -> [(ColorRole, u32, &'static [&'static str]); 10] {
        let palette = self.palette;
        [
            (ColorRole::Keyword, palette.keyword, &["keyword", "title"]),
            (
                ColorRole::String,
                palette.string,
                &[
                    "string",
                    "string.escape",
                    "string.regex",
                    "string.special",
                    "string.special.symbol",
                    "text.literal",
                    "text.code.span",
                    "link_uri",
                ],
            ),
            (
                ColorRole::Number,
                palette.number,
                &["number", "boolean", "constant", "variable.special"],
            ),
            (ColorRole::Comment, palette.comment, &["comment"]),
            (
                ColorRole::Function,
                palette.function,
                &["function", "link_text"],
            ),
            (ColorRole::Type, palette.type_, &["type", "constructor"]),
            (ColorRole::Property, palette.property, &["property"]),
            (ColorRole::Variable, palette.variable, &["variable"]),
            (ColorRole::Tag, palette.tag, &["tag"]),
            (ColorRole::Attribute, palette.attribute, &["attribute"]),
        ]
    }

    fn write_accent(surfaces: &Surfaces, colors: &mut Colors) {
        let accent = surfaces.accent;
        put(
            colors,
            &[
                "primary.background",
                "ring",
                "drag.border",
                "list.active.border",
                "table.active.border",
            ],
            accent,
        );
        // 指しているときと押しているときの色は、部品が `primary.background` から作る。
        for name in ["primary.hover.background", "primary.active.background"] {
            colors.insert(name.to_owned(), Value::Null);
        }
        put(colors, &["primary.foreground"], black_or_white(accent));
        put(
            colors,
            &["list.active.background", "table.active.background"],
            accent.opacity(0.2),
        );
        put(colors, &["drop_target.background"], accent.opacity(0.25));
        put(
            colors,
            &[
                "link",
                "link.hover",
                "link.active",
                "list.highlight.foreground",
            ],
            readable(accent, &surfaces.behind_text, TEXT),
        );
    }

    fn write_hues(&self, surfaces: &Surfaces, colors: &mut Colors, highlight: &mut Colors) {
        let palette = self.palette;
        let uses: [(&str, u32, &[&str], &[&str]); 6] = [
            (
                "red",
                palette.red,
                &["danger", "chart.bearish"],
                &["error", "deleted", "conflict"],
            ),
            (
                "green",
                palette.green,
                &["success", "chart.bullish"],
                &["success", "created"],
            ),
            (
                "yellow",
                palette.yellow,
                &["warning"],
                &["warning", "modified"],
            ),
            ("blue", palette.blue, &[], &["info"]),
            ("magenta", palette.magenta, &[], &[]),
            ("cyan", palette.cyan, &["info"], &["hint"]),
        ];
        for (name, value, tokens, statuses) in uses {
            let hue = readable(color(value), &surfaces.behind_text, TEXT);
            let light = mix(hue, surfaces.foreground, 0.25);
            put(colors, &[&format!("base.{name}")], hue);
            put(colors, &[&format!("base.{name}.light")], light);
            for token in tokens {
                if token.contains('.') {
                    put(colors, &[token], hue);
                } else {
                    put(colors, &[&format!("{token}.background")], hue);
                    put(
                        colors,
                        &[&format!("{token}.foreground")],
                        black_or_white(hue),
                    );
                }
            }
            put(highlight, statuses, hue);
            // 残りは部品が、背景に薄く重ねて作る。
            for status in statuses {
                for part in ["background", "border"] {
                    highlight.insert(format!("{status}.{part}"), Value::Null);
                }
            }
        }
    }
}

/// 背景と文字と、その間の段階の色。
struct Surfaces {
    background: Hsla,
    panel: Hsla,
    border: Hsla,
    foreground: Hsla,
    muted: Hsla,
    accent: Hsla,
    /// 指している行の、透ける背景。
    hover: Hsla,
    /// カーソルの行の、透ける背景。行に付けた色（デバッグで止まっている行など）を隠さない。
    active_line: Hsla,
    /// 画面の文字の後ろに来る色。先頭は地の色。
    behind_text: Vec<Hsla>,
    /// コードの後ろに来る色。差分の行も含む。
    behind_code: Vec<Hsla>,
}

impl Surfaces {
    fn new(source: &Source, chosen_background: Option<Hsla>) -> Self {
        let palette = source.palette;
        let background = chosen_background.unwrap_or_else(|| color(palette.background));
        // 文字の色が決まる前に行の背景を決めるため、文字の色でなく黒か白を重ねる。
        let end = black_or_white(background);
        let hover = end.opacity(0.08);
        // 背景を選んだら、周りの色もそれに合わせて作る。
        let (panel, border) = if chosen_background.is_some() {
            (mix(background, end, 0.05), mix(background, end, 0.2))
        } else {
            (color(palette.panel), color(palette.border))
        };
        let mut behind_text = vec![
            background,
            panel,
            blend(background, hover),
            blend(panel, hover),
        ];
        let accent = source
            .chosen(ColorRole::Accent)
            .unwrap_or_else(|| readable(color(palette.accent), &behind_text, EDGE));
        behind_text.push(blend(background, accent.opacity(0.2)));
        let foreground = source
            .chosen(ColorRole::Foreground)
            .unwrap_or_else(|| readable(color(palette.foreground), &behind_text, TEXT));
        let active_line = foreground.opacity(0.05);
        // 差分の部品は、増えた行と減った行に、この濃さで色を重ねる。
        let tint = |hue: u32| {
            let hue = readable(color(hue), &behind_text, TEXT);
            blend(background, hue.opacity(0.12))
        };
        let behind_code = vec![
            background,
            blend(background, active_line),
            tint(palette.green),
            tint(palette.red),
        ];
        Self {
            background,
            panel,
            border,
            foreground,
            muted: readable(color(palette.muted), &behind_text, TEXT),
            accent,
            hover,
            active_line,
            behind_text,
            behind_code,
        }
    }

    fn write(&self, colors: &mut Colors) {
        let step = |amount| mix(self.background, self.foreground, amount);
        put(
            colors,
            &[
                "background",
                "accordion.background",
                "list.background",
                "list.even.background",
                "table.background",
                "table.even.background",
                "popover.background",
                "tab.active.background",
                "group_box.background",
                "slider.thumb.background",
                "switch.thumb.background",
            ],
            self.background,
        );
        put(
            colors,
            &[
                "sidebar.background",
                "title_bar.background",
                "status_bar.background",
                "tab_bar.background",
                "tab_bar.segmented.background",
                "list.head.background",
                "table.head.background",
                "muted.background",
                "skeleton.background",
                "description_list.label.background",
            ],
            self.panel,
        );
        put(
            colors,
            &[
                "foreground",
                "caret",
                "accent.foreground",
                "secondary.foreground",
                "popover.foreground",
                "tab.foreground",
                "tab.active.foreground",
                "sidebar.foreground",
                "sidebar.accent.foreground",
                "group_box.foreground",
                "description_list.label.foreground",
            ],
            self.foreground,
        );
        put(
            colors,
            &["muted.foreground", "table.head.foreground"],
            self.muted,
        );
        put(
            colors,
            &[
                "border",
                "sidebar.border",
                "title_bar.border",
                "status_bar.border",
                "table.row.border",
                "window.border",
            ],
            self.border,
        );
        put(colors, &["input.border"], step(0.3));
        put(
            colors,
            &[
                "accent.background",
                "secondary.background",
                "sidebar.accent.background",
            ],
            step(0.12),
        );
        put(colors, &["secondary.hover.background"], step(0.16));
        put(colors, &["secondary.active.background"], step(0.2));
        put(colors, &["switch.background"], step(0.3));
        put(
            colors,
            &["list.hover.background", "table.hover.background"],
            self.hover,
        );
        put(colors, &["tab.background"], self.background.opacity(0.));
        put(colors, &["scrollbar.background"], self.panel.opacity(0.));
        put(
            colors,
            &["scrollbar.thumb.background"],
            step(0.35).opacity(0.9),
        );
        put(colors, &["scrollbar.thumb.hover.background"], step(0.45));
    }

    /// エディタの、構文のほかの色。
    fn write_editor(&self, highlight: &mut Colors) {
        put(highlight, &["editor.background"], self.background);
        put(
            highlight,
            &["editor.foreground", "editor.active_line_number"],
            self.foreground,
        );
        put(
            highlight,
            &["editor.active_line.background"],
            self.active_line,
        );
        put(highlight, &["editor.line_number"], self.muted);
        put(highlight, &["editor.invisible"], self.muted.opacity(0.4));
    }
}

/// 色のほかの、部分ごとの見せ方。
fn write_styles(syntax: &mut Colors) {
    for (name, style, value) in [
        ("emphasis", "font_style", json!("italic")),
        ("emphasis.strong", "font_weight", json!(700)),
        ("title", "font_weight", json!(600)),
        ("link_uri", "font_style", json!("italic")),
    ] {
        syntax
            .entry(name)
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .expect("styles are objects")
            .insert(style.to_owned(), value);
    }
}

/// `target`（なければ空）に `values` を足す。
fn extend(target: &mut Value, values: Colors) {
    if !target.is_object() {
        *target = json!({});
    }
    if let Some(target) = target.as_object_mut() {
        target.extend(values);
    }
}
