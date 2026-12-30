//! テストを見つけて実行し、結果を一覧で見せる。

pub mod containers;
pub mod frameworks;
pub mod panel;
pub mod places;
pub mod runs;
#[cfg(test)]
pub mod tool_tests;
mod tree;

/// 端末に出した `bytes` から、色や位置の指定を除いた文。`\r` で書き直した行は、最後のものを残す。
pub fn plain_text(bytes: &[u8]) -> String {
    let mut text = String::new();
    let source = String::from_utf8_lossy(bytes);
    let mut chars = source.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' => match chars.next() {
                Some('[') => while chars.next().is_some_and(|ch| !('@'..='~').contains(&ch)) {},
                Some(']') => {
                    // 題名やリンク。BEL か ST で終わる。
                    while let Some(ch) = chars.next() {
                        if ch == '\x07' || ch == '\x1b' && chars.next_if_eq(&'\\').is_some() {
                            break;
                        }
                    }
                }
                Some(' '..='/') => {
                    while chars.next().is_some_and(|ch| (' '..='/').contains(&ch)) {}
                }
                _ => {}
            },
            '\r' if chars
                .peek()
                .is_some_and(|next| !matches!(next, '\r' | '\n')) =>
            {
                text.truncate(text.rfind('\n').map_or(0, |at| at + 1));
            }
            '\n' | '\t' => text.push(ch),
            _ if ch.is_control() => {}
            _ => text.push(ch),
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::plain_text;

    #[test]
    fn only_the_text_is_left_of_what_a_terminal_shows() {
        for (raw, plain) in [
            ("\x1b[1m\x1b[92m Running\x1b[0m a\r\n", " Running a\n"),
            ("test a ... \x1b[32mok\x1b(B\x1b[m\r\n", "test a ... ok\n"),
            ("one\n  Building 1\r  Built\r\ntwo", "one\n  Built\ntwo"),
            ("\x1b]8;;file:///a\x1b\\link\x1b]8;;\x07!", "link!"),
            ("a\x08\x1b", "a"),
        ] {
            assert_eq!(plain_text(raw.as_bytes()), plain, "{raw:?}");
        }
    }
}
