//! 並びを変える文字と、見えない文字を、見えるようにする。
//!
//! GitHub から届く題や名前には誰でも好きな文字を入れられ、双方向の制御文字を使うと、実際とは違う並びに
//! 見せられる。GitHub に送る値や、比べる値は変えず、描くときにだけ通す。

use std::fmt::Write as _;

use gpui_kit::SharedString;

/// 文字の種類。ほかは、いつでもそのまま見せる。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hidden {
    /// 並びを上書きする文字や、使い道のない見えない文字。いつでも見えるようにする。
    Always,
    /// 右から左に書く文字と一緒に使う印。
    Mark,
    /// 絵文字や、ペルシャ語・タイ語などの文字をつなぐ・切る。
    Joiner,
    /// 前の文字の字形を選ぶ。
    Variation,
    /// 組み合わせて 1 文字にするハングルの、空の部分。
    Filler,
    /// 旗の絵文字の地域を表す。
    Tag,
}

/// `U+1F3F4` に続けられるタグの数。地域の符号と、終わりの印。
const FLAG_TAGS: u8 = 7;

fn kind(character: char) -> Option<Hidden> {
    Some(match character {
        '\u{200e}' | '\u{200f}' | '\u{61c}' => Hidden::Mark,
        '\u{200b}'..='\u{200d}' => Hidden::Joiner,
        '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}' | '\u{180b}'..='\u{180d}' => {
            Hidden::Variation
        }
        '\u{115f}' | '\u{1160}' => Hidden::Filler,
        '\u{e0020}'..='\u{e007f}' => Hidden::Tag,
        '\u{ad}'
        | '\u{34f}'
        | '\u{17b4}'
        | '\u{17b5}'
        | '\u{180e}'
        // 行を分ける文字。
        | '\u{2028}'
        | '\u{2029}'
        // 埋め込み・上書き・隔離。
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{3164}'
        | '\u{feff}'
        | '\u{ffa0}'
        | '\u{fff0}'..='\u{fffb}'
        | '\u{e0000}'..='\u{e0fff}' => Hidden::Always,
        _ => return None,
    })
}

/// 右から左に書く文字か。
fn is_right_to_left(character: char) -> bool {
    kind(character).is_none()
        && matches!(
            character,
            '\u{590}'..='\u{8ff}'
                | '\u{fb1d}'..='\u{fdff}'
                | '\u{fe70}'..='\u{fefc}'
                | '\u{10800}'..='\u{10fff}'
                | '\u{1e800}'..='\u{1efff}'
        )
}

/// つなぐ文字を使わない、ラテン文字・ギリシャ文字・キリル文字などより後の文字か。
fn takes_joiner(character: char) -> bool {
    character >= '\u{590}' && kind(character).is_none_or(|kind| kind == Hidden::Variation)
}

fn is_jamo(character: char) -> bool {
    matches!(character, '\u{1100}'..='\u{11ff}' | '\u{a960}'..='\u{a97f}' | '\u{d7b0}'..='\u{d7ff}')
}

/// 見えるようにする文字の、バイトの位置。
fn hidden(text: &str) -> Vec<usize> {
    if text.is_ascii() || !text.chars().any(|character| kind(character).is_some()) {
        return Vec::new();
    }
    let is_right_to_left = text.chars().any(is_right_to_left);
    let mut found = Vec::new();
    let mut previous = None;
    let mut flag_tags = 0;
    let mut characters = text.char_indices().peekable();
    while let Some((at, character)) = characters.next() {
        let next = characters.peek().map(|(_, next)| *next);
        let is_fine = match kind(character) {
            None => true,
            Some(Hidden::Always) => false,
            Some(Hidden::Mark) => is_right_to_left,
            Some(Hidden::Joiner) => {
                previous.is_some_and(takes_joiner)
                    && next.is_some_and(|next| takes_joiner(next) && kind(next).is_none())
            }
            Some(Hidden::Variation) => {
                let is_keycap = |previous| {
                    matches!(previous, '0'..='9' | '#' | '*') && next == Some('\u{20e3}')
                };
                previous.is_some_and(|previous: char| {
                    kind(previous).is_none() && !previous.is_ascii() || is_keycap(previous)
                })
            }
            Some(Hidden::Filler) => previous.is_some_and(is_jamo) || next.is_some_and(is_jamo),
            Some(Hidden::Tag) => flag_tags > 0,
        };
        flag_tags = match character {
            '\u{1f3f4}' => FLAG_TAGS,
            _ if kind(character) == Some(Hidden::Tag) => u8::saturating_sub(flag_tags, 1),
            _ => 0,
        };
        if !is_fine {
            found.push(at);
        }
        previous = Some(character);
    }
    found
}

/// 並びを変える文字か、見えない文字を、おかしな所に含むか。
pub fn has_hidden(text: &str) -> bool {
    !hidden(text).is_empty()
}

/// 描くための `text`。並びを変える文字と見えない文字を、`‹U+202E›` のように書く。正しいアラビア語・
/// ヘブライ語や、つないだ絵文字は変えない。
pub fn visible(text: impl Into<SharedString>) -> SharedString {
    let text = text.into();
    let found = hidden(&text);
    if found.is_empty() {
        return text;
    }
    let mut shown = String::with_capacity(text.len() + found.len() * 12);
    let mut from = 0;
    for at in found {
        shown.push_str(&text[from..at]);
        let character = text[at..].chars().next().unwrap_or_default();
        let _ = write!(shown, "‹U+{:04X}›", u32::from(character));
        from = at + character.len_utf8();
    }
    shown.push_str(&text[from..]);
    shown.into()
}

#[cfg(test)]
mod tests {
    use super::{has_hidden, visible};

    #[test]
    fn characters_that_reorder_or_hide_are_written_out() {
        for (text, shown) in [
            ("a\u{202e}b", "a‹U+202E›b"),
            ("\u{2066}a\u{2069}", "‹U+2066›a‹U+2069›"),
            // 正しいヘブライ語の中でも、並びの上書きは見せる。
            ("שלום\u{202d}1", "שלום‹U+202D›1"),
            ("1\u{200f}2", "1‹U+200F›2"),
            ("ad\u{200b}min", "ad‹U+200B›min"),
            ("ad\u{200d}min", "ad‹U+200D›min"),
            ("а\u{200d}б", "а‹U+200D›б"),
            ("👩\u{200d}\u{200d}👧", "👩‹U+200D›‹U+200D›👧"),
            ("a\u{fe0f}", "a‹U+FE0F›"),
            ("字\u{e0100}\u{e0101}", "字\u{e0100}‹U+E0101›"),
            ("a\u{3164}", "a‹U+3164›"),
            ("a\u{1160}b", "a‹U+1160›b"),
            ("a\u{e0041}", "a‹U+E0041›"),
            ("a\u{2028}b", "a‹U+2028›b"),
            ("\u{feff}a", "‹U+FEFF›a"),
        ] {
            assert!(has_hidden(text), "{shown}");
            assert_eq!(visible(text), shown);
            // 見えるようにしたものは、もう変わらない。
            assert_eq!(visible(visible(text)), shown);
        }
    }

    #[test]
    fn text_that_needs_them_is_kept() {
        for text in [
            "",
            "plain (text) ‹U+202E›",
            "日本語・한국어・Ünïcode",
            "שלום עולם (1)",
            "גרסה \u{200f}(1.2)\u{200f} - C++\u{200e}",
            "مرحبا\u{61c} 123",
            // ペルシャ語・ヒンディー語・タイ語。
            "می\u{200c}خواهم",
            "क्\u{200d}ष",
            "ภาษา\u{200b}ไทย",
            // つないだ絵文字・字形の選択・キーの絵文字・旗。
            "👨\u{200d}👩\u{200d}👧 👩🏽\u{200d}💻 🏳\u{fe0f}\u{200d}🌈 ❤\u{fe0f}\u{200d}🔥",
            "©\u{fe0f} 1\u{fe0f}\u{20e3} ⚠\u{fe0f}",
            "🏴\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}",
            "葛\u{e0100}城",
        ] {
            assert!(!has_hidden(text), "{text}");
            assert_eq!(visible(text), text);
        }
    }
}
