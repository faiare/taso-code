//! コミットに入っているファイルの中身。

use std::io::Read as _;
use std::process::Stdio;

use super::{Repository, compose, git_command};

impl Repository {
    /// コミット `oid` のファイル `path`（最上位からの相対パス）を、作業ツリーに書き出すときの形に
    /// 変換したテキスト。コミットにないか、`limit` バイトを超えるか、UTF-8 でなければ `None`。
    pub fn text_at(&self, oid: &str, path: &str, limit: usize) -> Option<String> {
        self.exact_text_at(oid, path, limit).or_else(|| {
            // ディスクでの名前と、コミットでの名前の正規化が違うことがある。
            let composed = compose(path);
            (composed != path).then(|| self.exact_text_at(oid, &composed, limit))?
        })
    }

    fn exact_text_at(&self, oid: &str, path: &str, limit: usize) -> Option<String> {
        let mut child = git_command(&self.workdir)
            // 改行や文字コードの変換（`core.autocrlf`・`.gitattributes`）を、作業ツリーと揃える。
            .args(["cat-file", "--filters", &format!("{oid}:{path}")])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut content = Vec::new();
        let read = child
            .stdout
            .take()?
            .take(limit as u64 + 1)
            .read_to_end(&mut content);
        // 残りを読まずに閉じたので、大きすぎるファイルでは `git` が自分で終わる。
        let status = child.wait().ok()?;
        if read.is_err() || content.len() > limit || !status.success() {
            return None;
        }
        String::from_utf8(content).ok()
    }
}

#[cfg(test)]
mod tests {
    use crate::git::Repository;
    use crate::git::test_repo::{commit, git, init};

    #[test]
    fn the_text_is_read_from_the_commit_in_the_form_of_the_working_tree() {
        let dir = init();
        commit(dir.path(), "[a] b.txt", "one");
        let oid = git(dir.path(), &["rev-parse", "HEAD"]);
        std::fs::write(dir.path().join("[a] b.txt"), "changed\n").unwrap();
        let repository = Repository::discover(dir.path()).unwrap();
        let text = |path, limit| repository.text_at(oid.trim(), path, limit);

        assert_eq!(text("[a] b.txt", 4).as_deref(), Some("one\n"));
        assert_eq!(text("[a] b.txt", 3), None);
        assert_eq!(text("missing.txt", 9), None);

        std::fs::write(dir.path().join(".gitattributes"), "*.txt text eol=crlf\n").unwrap();
        assert_eq!(text("[a] b.txt", 9).as_deref(), Some("one\r\n"));
    }

    #[test]
    fn a_name_in_the_decomposed_form_is_found() {
        let dir = init();
        commit(dir.path(), "\u{304c}.txt", "one");
        let oid = git(dir.path(), &["rev-parse", "HEAD"]);
        let repository = Repository::discover(dir.path()).unwrap();
        let text = repository.text_at(oid.trim(), "\u{304b}\u{3099}.txt", 9);
        assert_eq!(text.as_deref(), Some("one\n"));
    }

    #[test]
    fn a_large_or_binary_file_is_refused_without_hanging() {
        let dir = init();
        std::fs::write(dir.path().join("large.txt"), "line\n".repeat(200_000)).unwrap();
        std::fs::write(dir.path().join("binary"), [0xff, 0xfe, 0]).unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "Add"]);
        let repository = Repository::discover(dir.path()).unwrap();
        assert_eq!(repository.text_at("HEAD", "large.txt", 100), None);
        assert_eq!(repository.text_at("HEAD", "binary", 100), None);
    }
}
