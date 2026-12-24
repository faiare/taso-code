//! キーの書き方。`cmd-shift-f` のように書き、続けて押すキーは `cmd-k cmd-i` のように空白で区切る。

use gpui_kit::component::kbd::Kbd;
use gpui_kit::{Keystroke, Modifiers, OperatingSystem};

const OS: OperatingSystem = if cfg!(target_os = "macos") {
    OperatingSystem::Mac
} else {
    OperatingSystem::Linux
};

/// 1 文字でないキーの名前。
const NAMED: [&str; 15] = [
    "enter",
    "tab",
    "space",
    "backspace",
    "delete",
    "escape",
    "insert",
    "home",
    "end",
    "pageup",
    "pagedown",
    "up",
    "down",
    "left",
    "right",
];

/// US 配列で、Shift を押さずに入る記号と、押して入る記号。
const SHIFTED: [(char, char); 21] = [
    ('`', '~'),
    ('1', '!'),
    ('2', '@'),
    ('3', '#'),
    ('4', '$'),
    ('5', '%'),
    ('6', '^'),
    ('7', '&'),
    ('8', '*'),
    ('9', '('),
    ('0', ')'),
    ('-', '_'),
    ('=', '+'),
    ('[', '{'),
    (']', '}'),
    ('\\', '|'),
    (';', ':'),
    ('\'', '"'),
    (',', '<'),
    ('.', '>'),
    ('/', '?'),
];

/// 続けて押すキー。多くは 1 つ。
#[derive(Clone, Debug, PartialEq)]
pub struct Keys(Vec<Keystroke>);

impl Keys {
    /// 読めなければ `None`。
    pub fn parse(text: &str) -> Option<Self> {
        let strokes: Vec<_> = text
            .split_whitespace()
            .map(|stroke| {
                // GPUI は `cmd-x-` を `cmd--` と読む。
                if stroke.ends_with('-') && stroke != "-" && !stroke.ends_with("--") {
                    return None;
                }
                Keystroke::parse_with_os(stroke, OS)
                    .ok()
                    .filter(|stroke| stroke.key_char.is_none() && is_key(&stroke.key))
            })
            .collect::<Option<_>>()?;
        (!strokes.is_empty()).then_some(Self(strokes))
    }

    /// 割り当てから取り出したキー。
    pub fn of_strokes(strokes: impl IntoIterator<Item = Keystroke>) -> Self {
        Self(strokes.into_iter().collect())
    }

    /// 押されたキー。文字を打つときに入る文字は捨てる。
    pub fn pressed(stroke: &Keystroke) -> Self {
        Self(vec![Keystroke {
            key_char: None,
            ..stroke.clone()
        }])
    }

    /// 修飾キーのない Esc か。
    pub fn is_escape(&self) -> bool {
        matches!(&self.0[..], [stroke] if stroke.key == "escape" && !stroke.modifiers.modified())
    }

    /// 書いたものを、同じキーとして読めるか。
    pub fn is_readable(&self) -> bool {
        Self::parse(&self.text()).as_ref() == Some(self)
    }

    /// [`parse`](Self::parse) で読める書き方。
    pub fn text(&self) -> String {
        let strokes: Vec<_> = self.0.iter().map(|stroke| stroke.unparse(OS)).collect();
        strokes.join(" ")
    }

    /// 画面に出す書き方（`⇧⌘F` など）。
    pub fn label(&self) -> String {
        let strokes: Vec<_> = self.0.iter().map(Kbd::format).collect();
        strokes.join(" ")
    }

    /// 同じキーを、GPUI が macOS で届ける形にしたもの。同じなら `None`。
    ///
    /// Shift と記号のキーは、Shift を外して、Shift で入る記号として届く（⇧⌘] は `cmd-}`）。
    pub fn as_delivered(&self) -> Option<Self> {
        let delivered = Self(
            self.0
                .iter()
                .map(|stroke| {
                    let mut stroke = stroke.clone();
                    if stroke.modifiers.shift
                        && let Some(symbol) = single(&stroke.key)
                        && let Some((_, shifted)) = SHIFTED.iter().find(|(key, _)| *key == symbol)
                    {
                        stroke.modifiers.shift = false;
                        stroke.key = shifted.to_string();
                    }
                    stroke
                })
                .collect(),
        );
        (delivered != *self).then_some(delivered)
    }

    /// `other` と同時には使えないか。同じか、片方がもう片方の続きのとき。
    pub fn overlaps(&self, other: &Self) -> bool {
        self.0
            .iter()
            .zip(&other.0)
            .all(|(a, b)| canonical(a) == canonical(b))
    }

    /// 同じキーか。記号の書き方の違いは区別しない。
    pub fn is_same(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && self.overlaps(other)
    }

    /// ターミナルのプログラムが受け取るキーか。⌘ の組み合わせと、⌥ だけの組み合わせは使わない
    /// （macOS の ⌥ は文字を入れるためのもので、Meta として送らない）。
    pub fn belongs_to_shell(&self) -> bool {
        self.0.first().is_some_and(|stroke| {
            let Modifiers {
                control,
                alt,
                platform,
                ..
            } = stroke.modifiers;
            !platform && (control || !alt || stroke.key == "escape")
        })
    }

    /// 文字の入力やカーソルの移動に使うキーか。操作に割り当てると、入力ができなくなる。
    pub fn is_typing(&self) -> bool {
        self.0.first().is_some_and(|stroke| {
            let Modifiers {
                control,
                alt,
                shift,
                platform,
                ..
            } = stroke.modifiers;
            !control
                && !alt
                && !platform
                && (single(&stroke.key).is_some()
                    || stroke.key == "space"
                    || (!shift && !is_function_key(&stroke.key)))
        })
    }
}

fn is_key(key: &str) -> bool {
    single(key).is_some_and(|c| !c.is_control()) || NAMED.contains(&key) || is_function_key(key)
}

fn is_function_key(key: &str) -> bool {
    key.strip_prefix('f')
        .and_then(|number| number.parse::<u8>().ok())
        .is_some_and(|number| (1..=35).contains(&number))
}

/// 1 文字だけなら、その文字。
fn single(key: &str) -> Option<char> {
    let mut chars = key.chars();
    chars.next().filter(|_| chars.next().is_none())
}

/// Shift で入る記号を、Shift と元のキーに直したもの。
fn canonical(stroke: &Keystroke) -> (Modifiers, String) {
    let mut modifiers = stroke.modifiers;
    if let Some(symbol) = single(&stroke.key)
        && let Some((key, _)) = SHIFTED.iter().find(|(_, shifted)| *shifted == symbol)
    {
        modifiers.shift = true;
        return (modifiers, key.to_string());
    }
    (modifiers, stroke.key.clone())
}

#[cfg(test)]
mod tests {
    use super::Keys;

    fn keys(text: &str) -> Keys {
        Keys::parse(text).unwrap_or_else(|| panic!("{text}"))
    }

    #[test]
    fn only_known_keys_are_read() {
        for text in [
            "cmd-shift-f",
            "ctrl--",
            "f12",
            "cmd-k cmd-i",
            "alt-right",
            "cmd-あ",
        ] {
            assert_eq!(keys(&keys(text).text()), keys(text), "{text}");
        }
        for text in [
            "", " ", "cmd", "cmd-", "cmd-foo", "f0", "f99", "hoge-a", "a->b", "cmd-a x-",
        ] {
            assert_eq!(Keys::parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_shifted_symbol_is_the_same_key_either_way() {
        assert_eq!(keys("cmd-shift-]").as_delivered(), Some(keys("cmd-}")));
        assert_eq!(keys("ctrl-shift--").as_delivered(), Some(keys("ctrl-_")));
        assert_eq!(keys("cmd-shift-f").as_delivered(), None);
        assert!(keys("cmd-shift-]").is_same(&keys("cmd-}")));
        assert!(!keys("cmd-]").is_same(&keys("cmd-}")));
    }

    #[test]
    fn a_key_overlaps_what_starts_with_it() {
        assert!(keys("cmd-k").overlaps(&keys("cmd-k f")));
        assert!(keys("cmd-k f").overlaps(&keys("cmd-k")));
        assert!(!keys("cmd-k f").overlaps(&keys("cmd-k cmd-i")));
        assert!(!keys("cmd-k f").is_same(&keys("cmd-k")));
    }

    #[test]
    fn keys_for_the_shell_and_for_typing_are_told_apart() {
        for text in [
            "ctrl-r",
            "ctrl-shift-g",
            "escape",
            "alt-escape",
            "f5",
            "ctrl-alt-l",
        ] {
            assert!(keys(text).belongs_to_shell(), "{text}");
        }
        for text in ["cmd-e", "cmd-ctrl-f", "alt-f12", "cmd-k f"] {
            assert!(!keys(text).belongs_to_shell(), "{text}");
        }
        for text in [
            "a",
            "shift-a",
            "space",
            "shift-space",
            "enter",
            "escape",
            "up",
            "tab",
        ] {
            assert!(keys(text).is_typing(), "{text}");
        }
        for text in [
            "cmd-a",
            "f1",
            "shift-f6",
            "shift-enter",
            "alt-up",
            "ctrl-space",
        ] {
            assert!(!keys(text).is_typing(), "{text}");
        }
    }
}
