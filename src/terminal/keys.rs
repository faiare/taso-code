//! GPUI のキー入力を、ターミナルへ送るキーに変える。
//!
//! 文字を打つキー（Shift だけを押したものを含む）は IME を通すので、ここでは扱わない。日本語の
//! 変換や、macOS の Option で入れる文字（JIS 配列の `\` など）は IME が確定してから届く。
//! ここで扱うのは、特殊キー（Enter・矢印など）と、Ctrl（macOS 以外では Alt も）を押した文字。

use gpui_kit::Keystroke;
use libghostty_vt::key::{Key, Mods};

use super::emulator::KeyPress;

/// `keystroke` をエンコードして送るキー。IME やほかのキーの割り当てに任せるものは `None`。
pub fn key_press(keystroke: &Keystroke) -> Option<KeyPress> {
    let modifiers = &keystroke.modifiers;
    // ⌘ はアプリのショートカットに使う。
    if modifiers.platform {
        return None;
    }
    let mut mods = Mods::empty();
    if modifiers.shift {
        mods |= Mods::SHIFT;
    }
    if modifiers.control {
        mods |= Mods::CTRL;
    }
    if modifiers.alt {
        mods |= Mods::ALT;
    }
    if let Some(key) = special_key(&keystroke.key) {
        return Some(KeyPress {
            key,
            mods,
            text: None,
            unshifted: '\0',
        });
    }
    let (key, unshifted) = text_key(&keystroke.key)?;
    // macOS の Option は文字を入れるのに使う（Alt として扱わない）。
    let alt_is_meta = modifiers.alt && !cfg!(target_os = "macos");
    if !modifiers.control && !alt_is_meta {
        return None;
    }
    Some(KeyPress {
        key,
        mods,
        text: Some(unshifted.to_string()),
        unshifted,
    })
}

fn special_key(name: &str) -> Option<Key> {
    Some(match name {
        "enter" => Key::Enter,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "escape" => Key::Escape,
        "delete" => Key::Delete,
        "insert" => Key::Insert,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "up" => Key::ArrowUp,
        "down" => Key::ArrowDown,
        "left" => Key::ArrowLeft,
        "right" => Key::ArrowRight,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        _ => return None,
    })
}

/// 文字を打つキーと、Shift なしで入る文字。
fn text_key(name: &str) -> Option<(Key, char)> {
    if name == "space" {
        return Some((Key::Space, ' '));
    }
    let mut chars = name.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    let key = match c {
        'a' => Key::A,
        'b' => Key::B,
        'c' => Key::C,
        'd' => Key::D,
        'e' => Key::E,
        'f' => Key::F,
        'g' => Key::G,
        'h' => Key::H,
        'i' => Key::I,
        'j' => Key::J,
        'k' => Key::K,
        'l' => Key::L,
        'm' => Key::M,
        'n' => Key::N,
        'o' => Key::O,
        'p' => Key::P,
        'q' => Key::Q,
        'r' => Key::R,
        's' => Key::S,
        't' => Key::T,
        'u' => Key::U,
        'v' => Key::V,
        'w' => Key::W,
        'x' => Key::X,
        'y' => Key::Y,
        'z' => Key::Z,
        '0' => Key::Digit0,
        '1' => Key::Digit1,
        '2' => Key::Digit2,
        '3' => Key::Digit3,
        '4' => Key::Digit4,
        '5' => Key::Digit5,
        '6' => Key::Digit6,
        '7' => Key::Digit7,
        '8' => Key::Digit8,
        '9' => Key::Digit9,
        '-' => Key::Minus,
        '=' => Key::Equal,
        '[' => Key::BracketLeft,
        ']' => Key::BracketRight,
        '\\' => Key::Backslash,
        ';' => Key::Semicolon,
        '\'' => Key::Quote,
        ',' => Key::Comma,
        '.' => Key::Period,
        '/' => Key::Slash,
        '`' => Key::Backquote,
        _ => return None,
    };
    Some((key, c))
}

#[cfg(test)]
mod tests {
    use gpui_kit::Keystroke;
    use libghostty_vt::key::{Key, Mods};

    use super::key_press;

    fn press(source: &'static str) -> Option<(Key, Mods, Option<String>)> {
        key_press(&Keystroke::parse(source).unwrap())
            .map(|press| (press.key, press.mods, press.text))
    }

    #[test]
    fn special_keys_are_encoded_with_their_modifiers() {
        assert_eq!(press("enter"), Some((Key::Enter, Mods::empty(), None)));
        assert_eq!(press("shift-tab"), Some((Key::Tab, Mods::SHIFT, None)));
        assert_eq!(press("alt-left"), Some((Key::ArrowLeft, Mods::ALT, None)));
        assert_eq!(press("escape"), Some((Key::Escape, Mods::empty(), None)));
    }

    #[test]
    fn control_keys_carry_the_unmodified_character() {
        assert_eq!(
            press("ctrl-c"),
            Some((Key::C, Mods::CTRL, Some("c".into())))
        );
        assert_eq!(
            press("ctrl-["),
            Some((Key::BracketLeft, Mods::CTRL, Some("[".into())))
        );
        assert_eq!(
            press("ctrl-space"),
            Some((Key::Space, Mods::CTRL, Some(" ".into())))
        );
    }

    #[test]
    fn typing_is_left_to_the_input_method() {
        assert_eq!(press("a"), None);
        assert_eq!(press("shift-a"), None);
        assert_eq!(press("space"), None);
    }

    #[test]
    fn command_shortcuts_are_left_to_the_app() {
        assert_eq!(press("cmd-c"), None);
        assert_eq!(press("cmd-left"), None);
    }

    #[test]
    fn option_types_characters_on_macos_and_is_meta_elsewhere() {
        let alt = press("alt-b");
        if cfg!(target_os = "macos") {
            assert_eq!(alt, None);
        } else {
            assert_eq!(alt, Some((Key::B, Mods::ALT, Some("b".into()))));
        }
    }
}
