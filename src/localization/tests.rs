use std::fs;
use std::path::{Path, PathBuf};

use super::{Language, current, plural, set_current};

#[test]
fn the_language_is_the_first_supported_one_of_the_system() {
    let preferred = |tags: &[&str]| Language::preferred(tags.iter().map(ToString::to_string));
    assert_eq!(preferred(&["ja-JP", "en-US"]), Language::Japanese);
    assert_eq!(preferred(&["fr-FR", "ko_KR.UTF-8", "ja"]), Language::Korean);
    assert_eq!(preferred(&["fr-FR"]), Language::English);
    assert_eq!(preferred(&[]), Language::English);
}

#[test]
fn text_is_shown_in_the_current_language() {
    let name = "a.txt";
    assert_eq!(current(), Language::Japanese);
    assert_eq!(tr!("保存", "Save", "저장"), "保存");
    set_current(Language::English);
    assert_eq!(tr!("保存", "Save", "저장"), "Save");
    let text = tr_format!("{name} を削除", "Delete {name}", "{name} 삭제");
    assert_eq!(text, "Delete a.txt");
    set_current(Language::Korean);
    assert_eq!(tr!("保存", "Save", "저장"), "저장");
    assert_eq!(plural(1, "file", "files"), "file");
    assert_eq!(plural(0, "file", "files"), "files");
}

/// `src` の画面の文が、すべて訳してあるか。
#[test]
#[ignore = "訳し終わるまで"]
fn every_text_on_the_screen_is_translated() {
    let mut found = Vec::new();
    for file in sources(Path::new(env!("CARGO_MANIFEST_DIR")).join("src")) {
        let text = fs::read_to_string(&file).unwrap();
        for (line, literal) in untranslated(&text) {
            found.push(format!("{}:{line}: {literal}", file.display()));
        }
    }
    found.sort();
    assert!(
        found.is_empty(),
        "tr! か tr_format! で訳してください（{} 件）:\n{}",
        found.len(),
        found.join("\n")
    );
}

#[test]
fn untranslated_text_is_found() {
    let lines = |text: &str| -> Vec<usize> {
        untranslated(text)
            .into_iter()
            .map(|(line, _)| line)
            .collect()
    };
    assert_eq!(
        lines("f(\"保存\");\ng(\"save\");\nh(r#\"「\"保存\"」\"#);"),
        [1, 3]
    );
    assert_eq!(
        lines("// \"保存\"\n/* \"保存\" */ tr!(\"保存\", \"Save\", \"저장\")"),
        [0; 0]
    );
    // 訳の順番の間違い。
    assert_eq!(lines("tr!(\"Save\", \"保存\", \"저장\")"), [1]);
    assert_eq!(lines("tr!(\"保存\", \"Save\", \"保存する\")"), [1]);
    assert_eq!(lines("eprintln!(\"{what}を保存できません\");"), [0; 0]);
    assert_eq!(
        lines("#[expect(x, reason = \"表\")]\nconst WHAT: &str = \"設定\";"),
        [0; 0]
    );
    assert_eq!(
        lines("#[cfg(test)]\nmod tests { f(\"保存 }\"); }\nf('\"', \"保存\");"),
        [3]
    );
    assert_eq!(lines("#[cfg(test)]\nmod tests;\nf::<'a>(\"保存\");"), [3]);
}

/// テストのためのファイルを除いた、`dir` の下のソース。
fn sources(dir: PathBuf) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap();
        if name == "e2e" || name == "tests" || name.ends_with("_tests") || name == "test_wait" {
            continue;
        }
        // 言語の名前は、どの言語でも同じに出す。
        if name == "localization" {
            continue;
        }
        if path.is_dir() {
            files.extend(sources(path));
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    files
}

/// ソースの部品。文字列と、括弧などの 1 文字、名前だけを区別する。
#[derive(Debug, PartialEq)]
enum Token<'a> {
    Text(&'a str),
    Word(&'a str),
    Symbol(char),
}

/// コメントを除いて、行の番号の付いた部品に分ける。
fn tokens(source: &str) -> Vec<(usize, Token<'_>)> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(first) = source[at..].chars().next() {
        let rest = &source[at..];
        let line = 1 + source[..at].matches('\n').count();
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let raw = rest
            .strip_prefix('r')
            .map(|rest| rest.len() - rest.trim_start_matches('#').len())
            .filter(|hashes| rest[1 + hashes..].starts_with('"'));
        let length = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/").unwrap() + 2
        } else if let Some(hashes) = raw {
            let start = hashes + 2;
            let end = start
                + rest[start..]
                    .find(&format!("\"{}", "#".repeat(hashes)))
                    .unwrap();
            tokens.push((line, Token::Text(&rest[start..end])));
            end + 1 + hashes
        } else if first == '"' {
            let end = end_of_text(rest);
            tokens.push((line, Token::Text(&rest[1..end])));
            end + 1
        } else if first == '\'' {
            // 文字か、ライフタイム。
            let mut chars = rest[1..].char_indices();
            let (_, inner) = chars.next().unwrap();
            if inner == '\\' {
                // `'\''` の 2 つ目の `'` は、終わりではない。
                4 + rest[3..].find('\'').unwrap()
            } else if chars.next().is_some_and(|(_, c)| c == '\'') {
                2 + inner.len_utf8()
            } else {
                1
            }
        } else if is_word(first) {
            let end = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
            tokens.push((line, Token::Word(&rest[..end])));
            end
        } else {
            if !first.is_whitespace() {
                tokens.push((line, Token::Symbol(first)));
            }
            first.len_utf8()
        };
        at += length;
    }
    tokens
}

/// `"` で始まる `text` の、終わりの `"` の位置。
fn end_of_text(text: &str) -> usize {
    let mut is_escaped = false;
    for (ix, c) in text.char_indices().skip(1) {
        match c {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => return ix,
            _ => {}
        }
    }
    panic!("the text is not closed: {text}");
}

fn has_kana(text: &str) -> bool {
    text.chars().any(|c| matches!(c, 'ぁ'..='ん' | 'ァ'..='ヶ'))
}

fn is_japanese(text: &str) -> bool {
    has_kana(text) || text.chars().any(|c| matches!(c, '一'..='龠'))
}

/// 訳していないか、訳す順番の違う文と、その行。
fn untranslated(source: &str) -> Vec<(usize, &str)> {
    let tokens = tokens(source);
    let kinds: Vec<&Token> = tokens.iter().map(|(_, token)| token).collect();
    let mut found = Vec::new();
    let mut ix = 0;
    while ix < kinds.len() {
        match &kinds[ix..] {
            // 開発者だけが見る、標準エラーへの記録。
            [
                Token::Word("eprintln"),
                Token::Symbol('!'),
                Token::Symbol('('),
                ..,
            ] => {
                ix = end_of_group(&kinds, ix + 2);
                continue;
            }
            [
                Token::Word("tr" | "tr_format"),
                Token::Symbol('!'),
                Token::Symbol('('),
                ..,
            ] => {
                let end = end_of_group(&kinds, ix + 2);
                let texts: Vec<_> = tokens[ix..end]
                    .iter()
                    .filter_map(|(line, token)| match token {
                        Token::Text(text) => Some((*line, *text)),
                        _ => None,
                    })
                    .collect();
                if let [_, (line, en), (_, ko)] = texts[..]
                    && (is_japanese(en) || has_kana(ko))
                {
                    found.push((line, en));
                }
                ix = end;
                continue;
            }
            [
                Token::Symbol('#'),
                Token::Symbol('['),
                Token::Word("cfg"),
                Token::Symbol('('),
                Token::Word("test"),
                ..,
            ] => {
                // 続く 1 つの項目を読み飛ばす。
                ix = end_of_group(&kinds, ix + 1);
                while !matches!(kinds[ix], Token::Symbol('{' | ';')) {
                    ix = match kinds[ix] {
                        Token::Symbol('(' | '[') => end_of_group(&kinds, ix),
                        _ => ix + 1,
                    };
                }
                ix = match kinds[ix] {
                    Token::Symbol('{') => end_of_group(&kinds, ix),
                    _ => ix + 1,
                };
                continue;
            }
            // lint を外した理由。
            [
                Token::Word("reason"),
                Token::Symbol('='),
                Token::Text(_),
                ..,
            ] => ix += 2,
            // 標準エラーへの記録に使う、ファイルの説明。
            [Token::Word("WHAT"), Token::Symbol(':'), ..] => {
                while kinds[ix] != &Token::Symbol(';') {
                    ix += 1;
                }
            }
            [Token::Text(text), ..] if is_japanese(text) => found.push((tokens[ix].0, text)),
            _ => {}
        }
        ix += 1;
    }
    found
}

/// `start` の括弧に対応する、閉じる括弧の次。
fn end_of_group(tokens: &[&Token], start: usize) -> usize {
    let mut depth = 0;
    for (ix, token) in tokens.iter().enumerate().skip(start) {
        match token {
            Token::Symbol('(' | '[' | '{') => depth += 1,
            Token::Symbol(')' | ']' | '}') => {
                depth -= 1;
                if depth == 0 {
                    return ix + 1;
                }
            }
            _ => {}
        }
    }
    panic!("the group is not closed");
}
