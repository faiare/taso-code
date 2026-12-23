//! 打った文字を順に含むパスを探し、もっともらしい順に並べる。

/// `query` に合う `paths` の番号を、合い方のよい順に返す。同じなら短いパスを先にする。
pub fn rank<'a>(query: &str, paths: impl Iterator<Item = &'a str>) -> Vec<usize> {
    let query: Vec<char> = normalize(query);
    let mut found: Vec<(i32, usize, usize)> = paths
        .enumerate()
        .filter_map(|(ix, path)| Some((-score(&query, path)?, path.len(), ix)))
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, _, ix)| ix).collect()
}

/// 大文字と小文字、空白の有無は区別しない。
fn normalize(query: &str) -> Vec<char> {
    query
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .map(lower)
        .collect()
}

fn lower(ch: char) -> char {
    ch.to_lowercase().next().unwrap_or(ch)
}

/// `path` が `query` の文字を順に含めば、その合い方の点。ファイルの名前だけで合うものを優先する。
fn score(query: &[char], path: &str) -> Option<i32> {
    /// 名前だけで合ったときに足す点。パス全体で合ったものより、必ず上に来る。
    const NAME: i32 = 1_000_000;
    let name = path.rsplit('/').next().unwrap_or(path);
    match subsequence(query, name) {
        Some(score) => Some(NAME + score),
        None => subsequence(query, path),
    }
}

fn subsequence(query: &[char], text: &str) -> Option<i32> {
    let chars: Vec<char> = text.chars().collect();
    let lowered: Vec<char> = chars.iter().copied().map(lower).collect();
    if query.len() > chars.len() {
        return None;
    }
    // 続けて含むなら、語の始まりにあるものを選ぶ。
    let whole = (0..=chars.len() - query.len())
        .filter(|start| lowered[*start..].starts_with(query))
        .map(|start| {
            let mut score = 100 + 10 * i32::try_from(query.len()).unwrap_or(i32::MAX / 100);
            if starts_word(&chars, start) {
                score += 50;
            }
            if start == 0 {
                score += 50;
            }
            if query.len() == chars.len() {
                score += 50;
            }
            score
        })
        .max();
    if whole.is_some() {
        return whole;
    }
    let mut score = 0;
    let mut at = 0;
    for wanted in query {
        let rest = &lowered[at..];
        let next = rest.iter().position(|ch| ch == wanted)?;
        at += next;
        score += if next == 0 && at > 0 {
            8
        } else if starts_word(&chars, at) {
            6
        } else {
            0
        };
        at += 1;
    }
    Some(score)
}

/// `ix` の文字が、区切りの後か、`fooBar` の `B` のような語の始まりか。
fn starts_word(chars: &[char], ix: usize) -> bool {
    ix == 0
        || !chars[ix - 1].is_alphanumeric()
        || (chars[ix].is_uppercase() && chars[ix - 1].is_lowercase())
}

#[cfg(test)]
mod tests;
