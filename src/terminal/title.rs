//! ターミナルのタブに出す、短くした題。

/// 「ユーザー名@PC 名: ディレクトリ」の形の題を、ディレクトリの名前だけにする。ほかの題はそのまま返す。
pub fn short(title: &str) -> &str {
    directory(title).map_or(title, last_name)
}

/// 「ユーザー名@PC 名: ディレクトリ」の形なら、ディレクトリ。
fn directory(title: &str) -> Option<&str> {
    let (login, directory) = title.trim().split_once(':')?;
    let (user, host) = login.split_once('@')?;
    let is_name = |name: &str| {
        !name.is_empty() && !name.contains(|c: char| c.is_whitespace() || matches!(c, '@' | '/'))
    };
    let directory = directory.trim();
    (is_name(user) && is_name(host) && !directory.is_empty()).then_some(directory)
}

/// パスの最後の名前。ルート（`/`）は、そのまま返す。
fn last_name(directory: &str) -> &str {
    directory
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(directory)
}

#[cfg(test)]
mod tests {
    use super::short;

    #[test]
    fn titles_with_user_and_host_become_the_directory_name() {
        for (title, expected) in [
            ("toda@mac.local: ~/work/taso-code", "taso-code"),
            ("toda@mac:~/work/taso-code/", "taso-code"),
            ("root@web-1: /var/www/日本語 の名前", "日本語 の名前"),
            ("toda@mac: ~", "~"),
            ("toda@mac: /", "/"),
            ("toda@mac: src", "src"),
        ] {
            assert_eq!(short(title), expected, "{title}");
        }
    }

    #[test]
    fn other_titles_are_kept() {
        for title in [
            "zsh",
            "~/work/taso-code",
            "vim src/main.rs",
            "npm run dev: watching",
            "git clone git@github.com:faiare/taso-code.git",
            "toda@mac:",
            "@mac: ~/work",
            "",
        ] {
            assert_eq!(short(title), title);
        }
    }
}
