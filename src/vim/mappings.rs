//! `settings.json` の `vimKeys` に書く、モードの中のキー。
//!
//! `{"insert": {"jj": "<Esc>"}, "normal": {"<Space>w": ":w<CR>"}}` のように、モードごとに、打つキーと、
//! 代わりに打ったことにするキーを書く。代わりのキーは、もう一度置き換えない。

use serde_json::Value;

use super::Key;

/// 1 つの割り当て。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub typed: Vec<Key>,
    pub keys: Vec<Key>,
}

/// モードごとの割り当て。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mappings {
    pub insert: Vec<Mapping>,
    pub normal: Vec<Mapping>,
    pub visual: Vec<Mapping>,
}

/// 打ったキーの並びと、割り当ての関係。
#[derive(Debug, PartialEq, Eq)]
pub enum Match<'a> {
    None,
    /// 続きを打てば、割り当てになりうる。
    Partial,
    Full(&'a [Key]),
}

/// `typed` に当てはまる割り当て。短いものが先に当てはまれば、長いものは待たない。
pub fn lookup<'a>(mappings: &'a [Mapping], typed: &[Key]) -> Match<'a> {
    if let Some(mapping) = mappings.iter().find(|mapping| mapping.typed == typed) {
        return Match::Full(&mapping.keys);
    }
    if mappings
        .iter()
        .any(|mapping| mapping.typed.starts_with(typed))
    {
        return Match::Partial;
    }
    Match::None
}

impl Mappings {
    /// 読めたものと、読めなかった割り当て（画面に出す書き方）。
    pub fn read(value: Option<&Value>) -> (Self, Vec<String>) {
        let mut mappings = Self::default();
        let mut problems = Vec::new();
        let Some(value) = value else {
            return (mappings, problems);
        };
        let Some(modes) = value.as_object() else {
            return (mappings, vec![value.to_string()]);
        };
        for (mode, entries) in modes {
            let list = match mode.as_str() {
                "insert" => &mut mappings.insert,
                "normal" => &mut mappings.normal,
                "visual" => &mut mappings.visual,
                _ => {
                    problems.push(mode.clone());
                    continue;
                }
            };
            let Some(entries) = entries.as_object() else {
                problems.push(mode.clone());
                continue;
            };
            for (typed, keys) in entries {
                let mapping = parse(typed).and_then(|typed| {
                    Some(Mapping {
                        typed,
                        keys: parse(keys.as_str()?)?,
                    })
                });
                // 挿入モードでは文字を先に入れてから取り消すので、文字だけにする。
                let is_usable = |mapping: &Mapping| {
                    mode != "insert" || mapping.typed.iter().all(|key| matches!(key, Key::Char(_)))
                };
                match mapping.filter(is_usable) {
                    Some(mapping) => list.push(mapping),
                    None => problems.push(format!("{mode}: {typed}")),
                }
            }
        }
        (mappings, problems)
    }
}

/// `<Esc>` や `<C-d>` を含むキーの並び。空か、知らない名前があれば `None`。
fn parse(text: &str) -> Option<Vec<Key>> {
    let mut keys = Vec::new();
    let mut rest = text;
    while let Some(char) = rest.chars().next() {
        let named = rest
            .strip_prefix('<')
            .and_then(|inside| inside.split_once('>'))
            .filter(|(name, _)| {
                !name.is_empty()
                    && name
                        .chars()
                        .all(|char| !char.is_whitespace() && char != '<')
            });
        if let Some((name, after)) = named {
            keys.push(key_named(name)?);
            rest = after;
        } else {
            keys.push(Key::Char(char));
            rest = &rest[char.len_utf8()..];
        }
    }
    (!keys.is_empty()).then_some(keys)
}

fn key_named(name: &str) -> Option<Key> {
    let name = name.to_ascii_lowercase();
    if let Some(char) = name.strip_prefix("c-") {
        let mut chars = char.chars();
        return match (chars.next(), chars.next()) {
            (Some(char), None) => Some(Key::Ctrl(char)),
            _ => None,
        };
    }
    Some(match name.as_str() {
        "esc" => Key::Escape,
        "cr" | "enter" | "return" => Key::Enter,
        "space" => Key::Char(' '),
        "tab" => Key::Char('\t'),
        "lt" => Key::Char('<'),
        "bar" => Key::Char('|'),
        "bslash" => Key::Char('\\'),
        "bs" => Key::Backspace,
        "del" => Key::Delete,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Key, Mappings, Match, lookup};

    #[test]
    fn keys_are_read_by_mode_and_problems_are_told() {
        let value = json!({
            "insert": {"jj": "<Esc>", "<C-j>": "x"},
            "normal": {"<Space>w": ":w<CR>", "a<b": "<lt>", "x": "<nothing>", "y": 1, "": "z"},
            "select": {},
        });
        let (mappings, mut problems) = Mappings::read(Some(&value));
        problems.sort_unstable();
        assert_eq!(
            problems,
            [
                "insert: <C-j>",
                "normal: ",
                "normal: x",
                "normal: y",
                "select"
            ]
        );
        assert_eq!(mappings.insert.len(), 1);
        let typed = [Key::Char(' '), Key::Char('w')];
        assert_eq!(lookup(&mappings.normal, &typed[..1]), Match::Partial);
        assert_eq!(
            lookup(&mappings.normal, &typed),
            Match::Full(&[Key::Char(':'), Key::Char('w'), Key::Enter])
        );
        assert_eq!(lookup(&mappings.normal, &typed[1..]), Match::None);
        assert_eq!(Mappings::read(None), (Mappings::default(), Vec::new()));
        assert_eq!(Mappings::read(Some(&json!([1]))).1, ["[1]"]);
    }
}
