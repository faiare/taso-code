//! 書かれたパスのうち、値が決まる部分を取り出す。

/// `${A:-${B:-…}}` をたどる深さの上限。
const MAX_DEPTH: usize = 8;

/// 書かれたパスの、値が決まる部分。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fixed {
    pub path: String,
    /// 途中に決まらない変数や `*` がなく、書かれたパスの全体を表すか。
    pub complete: bool,
}

/// `written` の値が決まる部分。変数は `${名前:-既定}` の既定だけを使い、環境変数の中身は見ない。
/// 決まらない所があれば、その手前のディレクトリにする。何も決まらなければ `None`。
///
/// `globs` なら、`*` などの入った名前も、決まらないものとして扱う。
pub fn fixed_part(written: &str, globs: bool) -> Option<Fixed> {
    let (mut path, mut complete) = expand(written, 0);
    let glob = path.find(['*', '?', '[']).filter(|_| globs);
    if let Some(at) = glob {
        path.truncate(at);
        complete = false;
    }
    if !complete {
        match path.rfind('/') {
            Some(slash) => path.truncate(slash + 1),
            // `*.json` は、起点のディレクトリの中を指す。
            None if glob.is_some() => ".".clone_into(&mut path),
            None => return None,
        }
    }
    (!path.is_empty()).then_some(Fixed { path, complete })
}

/// 変数を展開したものと、最後まで決まったか。決まらなければ、その手前まで。
fn expand(written: &str, depth: usize) -> (String, bool) {
    let mut expanded = String::new();
    let mut rest = written;
    while let Some(at) = rest.find('$') {
        expanded.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        if let Some(after) = rest.strip_prefix('$') {
            expanded.push('$');
            rest = after;
        } else if let Some(body) = rest.strip_prefix('{') {
            let Some(end) = closing_brace(body) else {
                return (expanded, false);
            };
            let Some(default) = default_value(&body[..end]).filter(|_| depth < MAX_DEPTH) else {
                return (expanded, false);
            };
            let (value, complete) = expand(default, depth + 1);
            expanded.push_str(&value);
            if !complete {
                return (expanded, false);
            }
            rest = &body[end + 1..];
        } else if rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            return (expanded, false);
        } else {
            expanded.push('$');
        }
    }
    expanded.push_str(rest);
    (expanded, true)
}

/// `${` の後の `body` で、対になる `}` の位置。
fn closing_brace(body: &str) -> Option<usize> {
    let mut depth = 0_usize;
    let mut previous = '\0';
    for (at, c) in body.char_indices() {
        match c {
            '{' if previous == '$' => depth += 1,
            '}' if depth == 0 => return Some(at),
            '}' => depth -= 1,
            _ => {}
        }
        previous = c;
    }
    None
}

/// `名前:-既定` か `名前-既定` の既定。
fn default_value(variable: &str) -> Option<&str> {
    let end = variable.find(|c: char| !c.is_ascii_alphanumeric() && c != '_')?;
    let operator = &variable[end..];
    operator
        .strip_prefix(":-")
        .or_else(|| operator.strip_prefix('-'))
}

/// 変数の外にある最初の `:` の位置。
pub fn first_colon(written: &str) -> Option<usize> {
    let mut at = 0;
    while let Some(found) = written[at..].find([':', '$']) {
        at += found;
        if written[at..].starts_with(':') {
            return Some(at);
        }
        at += 1;
        if let Some(body) = written[at..].strip_prefix('{') {
            at += 1 + closing_brace(body)? + 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(written: &str, globs: bool) -> Option<(String, bool)> {
        fixed_part(written, globs).map(|fixed| (fixed.path, fixed.complete))
    }

    #[test]
    fn variables_are_replaced_only_by_their_defaults() {
        let whole = |path: &str| Some((path.to_owned(), true));
        let part = |path: &str| Some((path.to_owned(), false));
        assert_eq!(fixed("./app", false), whole("./app"));
        assert_eq!(fixed("${DIR:-./app}/x", false), whole("./app/x"));
        assert_eq!(fixed("${DIR-app}", false), whole("app"));
        assert_eq!(fixed("${A:-${B:-b}}/c", false), whole("b/c"));
        assert_eq!(fixed("a$$b/$1", false), whole("a$b/$1"));
        assert_eq!(fixed("./data/${ENV}/x", false), part("./data/"));
        assert_eq!(fixed("./data/$ENV", false), part("./data/"));
        assert_eq!(fixed("./a/${A:-b/${B}}", false), part("./a/b/"));
        for unknown in ["$DIR/x", "${DIR}", "${DIR:?no}", "${DIR:+x}", "${DIR", ""] {
            assert_eq!(fixed(unknown, false), None, "{unknown}");
        }
    }

    #[test]
    fn globs_lead_to_the_directory_before_them() {
        let part = |path: &str| Some((path.to_owned(), false));
        assert_eq!(fixed("src/*.json", true), part("src/"));
        assert_eq!(fixed("a/b?/c", true), part("a/"));
        assert_eq!(fixed("*.json", true), part("."));
        assert_eq!(
            fixed("pages/[id]", false),
            Some(("pages/[id]".into(), true))
        );
    }

    #[test]
    fn deeply_nested_variables_are_given_up() {
        let nested = "${A:-".repeat(100_000) + "x" + &"}".repeat(100_000);
        assert_eq!(fixed(&nested, false), None);
    }

    #[test]
    fn colons_inside_variables_do_not_separate() {
        assert_eq!(first_colon("./a:/b"), Some(3));
        assert_eq!(first_colon("${A:-./a}:/b"), Some(9));
        assert_eq!(first_colon("$A:/b"), Some(2));
        assert_eq!(first_colon("/var/lib"), None);
        assert_eq!(first_colon("${A:-b"), None);
    }
}
