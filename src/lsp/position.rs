//! 位置の変換。
//!
//! エディタはテキスト中の位置をバイトで、行の中の列を文字（コードポイント）で数える。
//! LSP は列を、サーバーと決めた単位（既定は UTF-16、ほかに UTF-8・UTF-32）で数える。

use gpui_kit::component::input::{Rope, RopeExt as _};
use lsp_types::{Position, PositionEncodingKind};

/// サーバーと決めた、列の数え方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16,
    Utf32,
}

impl Encoding {
    /// サーバーが選んだ数え方。書いていなければ `unstated`。
    pub fn from_server(kind: Option<&PositionEncodingKind>, unstated: Self) -> Self {
        match kind.map(PositionEncodingKind::as_str) {
            Some("utf-8") => Self::Utf8,
            Some("utf-32") => Self::Utf32,
            Some(_) => Self::Utf16,
            None => unstated,
        }
    }

    fn units(self, ch: char) -> usize {
        match self {
            Self::Utf8 => ch.len_utf8(),
            Self::Utf16 => ch.len_utf16(),
            Self::Utf32 => 1,
        }
    }
}

/// 行 `line` の先頭から `byte` バイト目までの長さを、`encoding` の単位で数える。
pub fn column_from_byte(line: &str, byte: usize, encoding: Encoding) -> u32 {
    let units: usize = line
        .char_indices()
        .take_while(|(ix, _)| *ix < byte)
        .map(|(_, ch)| encoding.units(ch))
        .sum();
    u32::try_from(units).unwrap_or(u32::MAX)
}

/// 行 `line` の、`encoding` の単位で `column` の位置を、バイトで返す。
/// 行の長さを超えたら行末に、文字の途中を指していたらその文字の先頭に丸める。
pub fn byte_from_column(line: &str, column: u32, encoding: Encoding) -> usize {
    let column = column as usize;
    let mut units = 0;
    for (ix, ch) in line.char_indices() {
        let next = units + encoding.units(ch);
        if next > column {
            return ix;
        }
        units = next;
    }
    line.len()
}

/// 行の中身。改行（`\n`、`\r\n` の `\r` も）は含めない。
fn line_text(text: &Rope, row: usize) -> String {
    let mut line = text.slice_line(row).to_string();
    while line.ends_with(['\n', '\r']) {
        line.pop();
    }
    line
}

/// バイトの位置を、LSP の位置にする。
pub fn to_lsp(text: &Rope, offset: usize, encoding: Encoding) -> Position {
    let point = text.offset_to_point(offset);
    let line = line_text(text, point.row);
    Position::new(
        u32::try_from(point.row).unwrap_or(u32::MAX),
        column_from_byte(&line, point.column, encoding),
    )
}

/// LSP の位置を、バイトの位置にする。テキストの外を指していたら末尾に丸める。
pub fn from_lsp(text: &Rope, position: Position, encoding: Encoding) -> usize {
    let row = position.line as usize;
    if row >= text.lines_len() {
        return text.len();
    }
    let line = line_text(text, row);
    text.line_start_offset(row) + byte_from_column(&line, position.character, encoding)
}

/// [`from_lsp`] を、すべての `positions` に行う。同じ行を 1 度だけなめるので、長い行に多くの位置が
/// あっても遅くならない。
pub fn from_lsp_all(text: &Rope, positions: &[Position], encoding: Encoding) -> Vec<usize> {
    let mut order: Vec<usize> = (0..positions.len()).collect();
    order.sort_unstable_by_key(|ix| (positions[*ix].line, positions[*ix].character));
    let mut offsets = vec![text.len(); positions.len()];
    let mut positions = order
        .into_iter()
        .map(|ix| (ix, positions[ix]))
        .take_while(|(_, position)| (position.line as usize) < text.lines_len())
        .peekable();
    while let Some((_, Position { line: row, .. })) = positions.peek().copied() {
        let start = text.line_start_offset(row as usize);
        let line = line_text(text, row as usize);
        let (mut byte, mut units) = (0, 0);
        while let Some((ix, position)) = positions.next_if(|(_, position)| position.line == row) {
            for ch in line[byte..].chars() {
                let next = units + encoding.units(ch);
                if next > position.character as usize {
                    break;
                }
                units = next;
                byte += ch.len_utf8();
            }
            offsets[ix] = start + byte;
        }
    }
    offsets
}

/// LSP の位置を、エディタの位置（列は文字で数える）にする。
pub fn to_editor(text: &Rope, position: Position, encoding: Encoding) -> Position {
    if encoding == Encoding::Utf32 {
        return position;
    }
    let offset = from_lsp(text, position, encoding);
    let point = text.offset_to_point(offset);
    let line = line_text(text, point.row);
    Position::new(
        u32::try_from(point.row).unwrap_or(u32::MAX),
        column_from_byte(&line, point.column, Encoding::Utf32),
    )
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::Rope;
    use lsp_types::{Position, PositionEncodingKind};

    use super::{
        Encoding, byte_from_column, column_from_byte, from_lsp, from_lsp_all, to_editor, to_lsp,
    };

    // 「a」1 バイト、「あ」3 バイト・UTF-16 で 1、「😀」4 バイト・UTF-16 で 2。
    const LINE: &str = "aあ😀b";

    #[test]
    fn counts_columns_in_each_encoding() {
        let before_b = "aあ😀".len();
        assert_eq!(column_from_byte(LINE, before_b, Encoding::Utf8), 8);
        assert_eq!(column_from_byte(LINE, before_b, Encoding::Utf16), 4);
        assert_eq!(column_from_byte(LINE, before_b, Encoding::Utf32), 3);
    }

    #[test]
    fn finds_bytes_from_columns_and_clamps() {
        assert_eq!(byte_from_column(LINE, 4, Encoding::Utf16), "aあ😀".len());
        // サロゲートペアの途中は、その文字の先頭。
        assert_eq!(byte_from_column(LINE, 3, Encoding::Utf16), "aあ".len());
        assert_eq!(byte_from_column(LINE, 100, Encoding::Utf32), LINE.len());
    }

    #[test]
    fn converts_between_offsets_and_positions() {
        let text = Rope::from("fn a() {}\r\nlet x = \"😀\";\n");
        let offset = "fn a() {}\r\nlet x = \"😀".len();
        let position = to_lsp(&text, offset, Encoding::Utf16);
        assert_eq!(position, Position::new(1, 11));
        assert_eq!(from_lsp(&text, position, Encoding::Utf16), offset);
        assert_eq!(
            to_editor(&text, position, Encoding::Utf16),
            Position::new(1, 10)
        );
    }

    #[test]
    fn the_declared_encoding_wins_over_the_unstated_one() {
        for (declared, expected) in [
            (PositionEncodingKind::UTF8, Encoding::Utf8),
            (PositionEncodingKind::UTF16, Encoding::Utf16),
            (PositionEncodingKind::UTF32, Encoding::Utf32),
        ] {
            for unstated in [Encoding::Utf8, Encoding::Utf16, Encoding::Utf32] {
                assert_eq!(Encoding::from_server(Some(&declared), unstated), expected);
            }
        }
        for unstated in [Encoding::Utf8, Encoding::Utf16, Encoding::Utf32] {
            assert_eq!(Encoding::from_server(None, unstated), unstated);
        }
    }

    #[test]
    fn many_positions_are_converted_like_each_of_them() {
        let text = Rope::from("aあ😀b\r\n\n😀c");
        let positions: Vec<_> = (0..5)
            .rev()
            .flat_map(|line| (0..12).map(move |column| Position::new(line, column)))
            .collect();
        for encoding in [Encoding::Utf8, Encoding::Utf16, Encoding::Utf32] {
            let each: Vec<_> = positions
                .iter()
                .map(|position| from_lsp(&text, *position, encoding))
                .collect();
            assert_eq!(from_lsp_all(&text, &positions, encoding), each);
        }
    }

    #[test]
    fn positions_outside_the_text_clamp_to_the_end() {
        let text = Rope::from("ab\ncd");
        assert_eq!(from_lsp(&text, Position::new(9, 0), Encoding::Utf16), 5);
        assert_eq!(from_lsp(&text, Position::new(0, 9), Encoding::Utf16), 2);
    }
}
