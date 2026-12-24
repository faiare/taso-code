//! コマンドを見つけるのに要る範囲だけの、`Cargo.toml` と `Makefile` の読み取りと、シェルの引用。

use std::collections::HashSet;

/// `[name]` か `[[name]]` の 1 つ分の、文字列か真偽値などの項目。
pub struct TomlTable {
    pub name: String,
    values: Vec<(String, String)>,
}

impl TomlTable {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| &**value)
    }
}

/// TOML の表を、書いてある順に読む。1 行に収まらない値は読み飛ばす。
pub fn toml_tables(text: &str) -> Vec<TomlTable> {
    let mut tables: Vec<TomlTable> = Vec::new();
    // 複数行の文字列の中なら、その閉じる引用符。
    let mut closing: Option<&str> = None;
    for line in text.lines() {
        if let Some(quotes) = closing {
            if line.contains(quotes) {
                closing = None;
            }
            continue;
        }
        let line = line.trim();
        if line.starts_with('[') {
            let header = line.split('#').next().unwrap_or_default().trim();
            if header.ends_with(']') {
                tables.push(TomlTable {
                    name: header.trim_matches(['[', ']', ' ', '\t']).to_owned(),
                    values: Vec::new(),
                });
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if let Some(quotes) = ["\"\"\"", "'''"]
            .into_iter()
            .find(|quotes| value.starts_with(quotes))
        {
            if !value[quotes.len()..].contains(quotes) {
                closing = Some(quotes);
            }
            continue;
        }
        if let (Some(table), Some(value)) = (tables.last_mut(), toml_scalar(value)) {
            table.values.push((key.trim().to_owned(), value.to_owned()));
        }
    }
    tables
}

/// 1 行の値。文字列なら引用符の中。エスケープを含む文字列は読まない。
fn toml_scalar(value: &str) -> Option<&str> {
    if let Some(rest) = value.strip_prefix('"') {
        let (text, _) = rest.split_once('"')?;
        return (!text.contains('\\')).then_some(text);
    }
    if let Some(rest) = value.strip_prefix('\'') {
        return Some(rest.split_once('\'')?.0);
    }
    Some(value.split('#').next()?.trim())
}

/// `Makefile` の、名前を付けて呼べるターゲット。書いてある順。
///
/// パターン・変数を含むものと、`.PHONY` などの特別なものは除く。`/` か `.` を含むものはファイルの
/// ことが多いので、`.PHONY` に書いてあるときだけ入れる。
pub fn make_targets(text: &str) -> Vec<String> {
    let mut targets: Vec<String> = Vec::new();
    let mut phony: HashSet<String> = HashSet::new();
    let mut in_define = false;
    for line in joined_lines(text) {
        // タブで始まるのは、ターゲットを作る手順。
        if line.starts_with('\t') {
            continue;
        }
        let line = line.split('#').next().unwrap_or_default().trim();
        match line.split_whitespace().next() {
            Some("define") => in_define = true,
            Some("endef") => in_define = false,
            _ => {}
        }
        if in_define {
            continue;
        }
        let Some(colon) = line.find([':', '=']) else {
            continue;
        };
        let (names, rest) = line.split_at(colon);
        let rest = rest.trim_start_matches(':');
        let dependencies = rest.split(';').next().unwrap_or_default();
        // 変数への代入（`A = b`・`A := b`・`target: A = b`）。
        if dependencies.contains('=') {
            continue;
        }
        if names.trim() == ".PHONY" {
            phony.extend(dependencies.split_whitespace().map(str::to_owned));
            continue;
        }
        let names = names.trim_end_matches('&').split_whitespace();
        // 関数の呼び出しなどの途中を、名前と取り違えない。
        if names
            .clone()
            .any(|name| name.contains(['$', '(', ')', ',']))
        {
            continue;
        }
        targets.extend(
            names
                .filter(|name| !name.starts_with('.') && !name.contains(['%', '*', '?', '\\']))
                .map(str::to_owned),
        );
    }
    let mut seen = HashSet::new();
    targets.retain(|name| {
        (phony.contains(name) || !name.contains(['/', '.'])) && seen.insert(name.clone())
    });
    targets
}

/// `\` で終わる行を、次の行とつなぐ。
fn joined_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for line in text.lines() {
        if let Some(line) = line.strip_suffix('\\') {
            current.push_str(line);
            current.push(' ');
        } else {
            current.push_str(line);
            lines.push(std::mem::take(&mut current));
        }
    }
    lines.push(current);
    lines
}

/// `word` を、シェルが 1 つの語としてそのまま読む形にする。1 行に書けないものは `None`。
///
/// fish は単一引用符の中の `\` を特別に読むので、`'` と `\` は引用符の外に出して `\` を付ける。
/// これは sh・bash・zsh・fish のどれでも同じに読まれる。
pub fn shell_word(word: &str) -> Option<String> {
    // 読めなかった文字のあるものは、正しい名前が分からない。
    if word.is_empty() || word.contains(|ch: char| ch.is_control() || ch == '\u{fffd}') {
        return None;
    }
    let is_safe = |ch: char| ch.is_alphanumeric() || "_-./:@+,".contains(ch);
    if word.chars().all(is_safe) {
        return Some(word.to_owned());
    }
    let mut quoted = String::new();
    for part in word.split_inclusive(['\'', '\\']) {
        let plain = part.trim_end_matches(['\'', '\\']);
        if !plain.is_empty() {
            quoted.extend(["'", plain, "'"]);
        }
        for special in part[plain.len()..].chars() {
            quoted.extend(['\\', special]);
        }
    }
    Some(quoted)
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::{make_targets, shell_word, toml_tables};

    #[test]
    fn toml_tables_keep_the_values_of_each_header() {
        let tables = toml_tables(
            "top = 1\n[package] # c\nname = \"app\" # c\ndescription = \"\"\"\n[bin]\nname = 'x'\n\"\"\"\n\
             include = [\n  \"a=b\",\n]\nautobins = false # c\n\n[ target.'cfg(unix)'.dependencies ]\n\
             name = \"other\"\n[[bin]]\nname = 'one'\n[[bin]]\nname = \"t\\\"wo\"\n[broken",
        );
        let names: Vec<_> = tables
            .iter()
            .map(|table| (&*table.name, table.get("name")))
            .collect();
        assert_eq!(
            names,
            [
                ("package", Some("app")),
                ("target.'cfg(unix)'.dependencies", Some("other")),
                ("bin", Some("one")),
                ("bin", None),
            ]
        );
        assert_eq!(tables[0].get("autobins"), Some("false"));
    }

    #[test]
    fn make_targets_leave_out_variables_patterns_and_files() {
        let text = "\
CC := gcc
URL = http://x
A ::= b
export B ?= c:d
.PHONY: build docker/push \\
  v1.0
.DEFAULT_GOAL := build
build: main.o ## Build: all
\techo no: target
main.o: main.c
\tcc
docker/push v1.0:
%.o: %.c
$(OUT): x
$(info a: b)
debug: CFLAGS = -g
test lint:: build; echo a=b
gen1 gen2 &: x
define HELP
usage: me
endef
  build: more
ifeq ($(A),b:c)
endif
last:";
        assert_eq!(
            make_targets(text),
            [
                "build",
                "docker/push",
                "v1.0",
                "test",
                "lint",
                "gen1",
                "gen2",
                "last"
            ]
        );
    }

    #[test]
    fn shell_words_are_read_back_as_they_were() {
        for word in ["build:prod", "./a_b-c.sh", "@scope/x", "日本語"] {
            assert_eq!(shell_word(word).as_deref(), Some(word));
        }
        for word in ["", "a\nb", "a\0b", "a\tb", "a\u{fffd}"] {
            assert_eq!(shell_word(word), None, "{word:?}");
        }
        let words = [
            "a b",
            "it's",
            "'",
            "a\\'b\\",
            "\\\\n",
            "$(touch x)`y`$HOME",
            "a;b&c|d>e",
            "~",
            "=ls",
            "*?[a]{b,c}",
            "!!",
            "#x",
            "%self",
            "\"q\"",
        ];
        let line: Vec<String> = words.iter().filter_map(|word| shell_word(word)).collect();
        assert_eq!(line.len(), words.len());
        let mut tried = 0;
        // sh はどの環境にもある。ほかは、入っていれば確かめる。
        for shell in ["sh", "bash", "zsh", "fish"] {
            let Ok(output) = Command::new(shell)
                .args(["-c", &format!("printf '%s\\n' {}", line.join(" "))])
                .output()
            else {
                continue;
            };
            tried += 1;
            let output = String::from_utf8(output.stdout).unwrap();
            assert_eq!(output.lines().collect::<Vec<_>>(), words, "{shell}");
        }
        assert!(tried > 0);
    }
}
