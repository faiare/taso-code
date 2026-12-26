//! ロックファイルと設定に使う範囲の YAML（入れ子のマップと、1 行の値だけ）の読み取り。

/// `text` のマップの項目を、上から順に `visit` に渡す。渡すのは、根からの名前の並びと値（入れ子の
/// マップなら空）。`visit` が `false` を返したら、そこでやめる。並びと複数行の値は読み飛ばす。
pub fn walk<'a>(text: &'a str, mut visit: impl FnMut(&[&'a str], &'a str) -> bool) {
    let mut indents: Vec<usize> = Vec::new();
    let mut path: Vec<&str> = Vec::new();
    for line in text.lines() {
        let content = line.trim_start_matches(' ');
        if content.is_empty() || content.starts_with(['#', '-']) {
            continue;
        }
        let Some((key, value)) = entry(content.trim_end()) else {
            continue;
        };
        let indent = line.len() - content.len();
        while indents.last().is_some_and(|last| *last >= indent) {
            indents.pop();
            path.pop();
        }
        indents.push(indent);
        path.push(key);
        if !visit(&path, value) {
            return;
        }
    }
}

/// `名前: 値` を分ける。
fn entry(line: &str) -> Option<(&str, &str)> {
    let quote = line.chars().next().filter(|ch| matches!(ch, '"' | '\''));
    let (key, rest) = if let Some(quote) = quote {
        let (key, rest) = line[1..].split_once(quote)?;
        (key, rest.trim_start().strip_prefix(':')?)
    } else if let Some((key, value)) = line.split_once(": ") {
        (key, value)
    } else {
        (line.strip_suffix(':')?, "")
    };
    Some((key, unquoted(rest.trim())))
}

/// 値の引用符か、後ろのコメントを除く。
fn unquoted(value: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = value.strip_prefix(quote) {
            return inner.split_once(quote).map_or(inner, |(inner, _)| inner);
        }
    }
    value
        .split_once(" #")
        .map_or(value, |(value, _)| value.trim_end())
}

#[cfg(test)]
mod tests {
    use super::walk;

    #[test]
    fn nested_entries_are_visited_with_their_path() {
        let text = "# x\na: 1 # y\n'b c':\n  \"d:e\": 'f #g'\n  h:\n    - i: 1\n    j: k\nl:\n";
        let mut seen = Vec::new();
        walk(text, |path, value| {
            seen.push(format!("{}={value}", path.join("/")));
            path != ["l"]
        });
        assert_eq!(
            seen,
            ["a=1", "b c=", "b c/d:e=f #g", "b c/h=", "b c/h/j=k", "l="]
        );
    }
}
