//! LSP と DAP のメッセージの枠（`Content-Length` のヘッダーと JSON の本文）の読み書き。

use std::io::{self, BufRead, Write};

use crate::localization::tr;

/// 1 つのメッセージの本文の上限。これを超えるヘッダーは壊れたものとして扱う。
const MAX_BODY: usize = 64 * 1024 * 1024;

/// 次のメッセージの本文を読む。相手が閉じていれば `None`。
pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut length = None;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return if length.is_none() {
                Ok(None)
            } else {
                Err(io::ErrorKind::UnexpectedEof.into())
            };
        }
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            if length.is_some() {
                break;
            }
            // ヘッダーの前の空行は読み飛ばす。
            continue;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            let value: usize = value.trim().parse().map_err(|_| {
                invalid(tr!(
                    "Content-Length が数ではありません",
                    "Content-Length is not a number",
                    "Content-Length가 숫자가 아닙니다"
                ))
            })?;
            if value > MAX_BODY {
                return Err(invalid(tr!(
                    "メッセージが大きすぎます",
                    "The message is too large",
                    "메시지가 너무 큽니다"
                )));
            }
            length = Some(value);
        }
    }
    let mut body = vec![0; length.unwrap_or_default()];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

/// `body` を 1 つのメッセージとして書く。
pub fn write_message(writer: &mut impl Write, body: &[u8]) -> io::Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(body)?;
    writer.flush()
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{read_message, write_message};

    #[test]
    fn reads_back_what_was_written() {
        let mut buffer = Vec::new();
        write_message(&mut buffer, br#"{"a":1}"#).unwrap();
        write_message(&mut buffer, "{\"b\":\"あ\"}".as_bytes()).unwrap();
        let mut reader = Cursor::new(buffer);
        assert_eq!(read_message(&mut reader).unwrap().unwrap(), br#"{"a":1}"#);
        assert_eq!(
            read_message(&mut reader).unwrap().unwrap(),
            "{\"b\":\"あ\"}".as_bytes()
        );
        assert_eq!(read_message(&mut reader).unwrap(), None);
    }

    #[test]
    fn ignores_other_headers_and_case() {
        let mut reader = Cursor::new(
            b"content-type: application/vscode-jsonrpc\r\nCONTENT-LENGTH: 2\r\n\r\n{}".to_vec(),
        );
        assert_eq!(read_message(&mut reader).unwrap().unwrap(), b"{}");
    }

    #[test]
    fn a_truncated_body_is_an_error() {
        let mut reader = Cursor::new(b"Content-Length: 10\r\n\r\n{}".to_vec());
        assert!(read_message(&mut reader).is_err());
    }

    #[test]
    fn an_oversized_length_is_rejected() {
        let mut reader = Cursor::new(b"Content-Length: 999999999999\r\n\r\n".to_vec());
        assert!(read_message(&mut reader).is_err());
    }
}
