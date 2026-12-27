//! 設定の文字列の中の、環境変数（`${名前}` と `${名前:既定の値}`）。GraphQL Config と
//! GraphQL Code Generator で同じ書き方。

/// 環境変数の値を返す。空の値は、ないものとして渡す。
pub type Lookup<'a> = &'a dyn Fn(&str) -> Option<String>;

enum Piece<'a> {
    Text(&'a str),
    Variable {
        name: &'a str,
        default: Option<&'a str>,
    },
}

/// 閉じていない `${` と、名前でないものは、ただの文字とみなす。
fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let (mut rest, mut from) = (text, 0);
    while let Some(found) = rest[from..].find("${") {
        let start = from + found;
        let Some(length) = rest[start..].find('}') else {
            break;
        };
        let inner = &rest[start + 2..start + length];
        let (name, default) = match inner.split_once(':') {
            Some((name, default)) => (name.trim(), Some(default.trim_matches(['"', '\'']))),
            None => (inner.trim(), None),
        };
        let is_name = |ch: char| ch.is_ascii_alphanumeric() || ch == '_';
        if name.is_empty() || !name.chars().all(is_name) {
            from = start + 2;
            continue;
        }
        pieces.push(Piece::Text(&rest[..start]));
        pieces.push(Piece::Variable { name, default });
        rest = &rest[start + length + 1..];
        from = 0;
    }
    pieces.push(Piece::Text(rest));
    pieces
}

/// `text` の環境変数を値にしたもの。値も既定の値もないものがあれば、その名前を返す。
pub fn expand(text: &str, lookup: Lookup) -> Result<String, String> {
    let mut expanded = String::new();
    for piece in pieces(text) {
        match piece {
            Piece::Text(text) => expanded.push_str(text),
            Piece::Variable { name, default } => match (lookup(name), default) {
                (Some(value), _) => expanded.push_str(&value),
                (None, Some(default)) => expanded.push_str(default),
                (None, None) => return Err(name.to_owned()),
            },
        }
    }
    Ok(expanded)
}

/// `text` の中の環境変数の名前と、既定の値があるか。
pub fn variables(text: &str) -> impl Iterator<Item = (&str, bool)> {
    pieces(text).into_iter().filter_map(|piece| match piece {
        Piece::Text(_) => None,
        Piece::Variable { name, default } => Some((name, default.is_some())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expanded(text: &str) -> Result<String, String> {
        expand(text, &|name| (name == "HOST").then(|| "example.com".into()))
    }

    #[test]
    fn variables_become_their_values_or_defaults() {
        assert_eq!(
            expanded("https://${HOST}/a").unwrap(),
            "https://example.com/a"
        );
        assert_eq!(expanded("${HOST:other}").unwrap(), "example.com");
        assert_eq!(expanded("${X:\"http://a:1\"}/b").unwrap(), "http://a:1/b");
        assert_eq!(expanded("Bearer ${TOKEN}"), Err("TOKEN".into()));
        assert_eq!(expanded("a ${ b ${} ${a b}").unwrap(), "a ${ b ${} ${a b}");
        assert_eq!(expanded("${あ}${HOST}").unwrap(), "${あ}example.com");
    }

    #[test]
    fn names_are_listed_with_whether_they_have_a_default() {
        let found: Vec<_> = variables("${A}/${B:b}/${C").collect();
        assert_eq!(found, [("A", false), ("B", true)]);
    }
}
