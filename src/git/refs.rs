//! HEAD とブランチ・タグ。

/// `for-each-ref` の書式。項目を NUL で区切る。
pub(super) const FORMAT: &str = "--format=%(refname)%00%(objectname)%00%(*objectname)%00%(symref)%00%(upstream:short)%00%(upstream:track,nobracket)";

/// HEAD の指す先。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Head {
    /// ブランチにいる。`oid` はまだコミットのないブランチなら `None`。
    Branch { name: String, oid: Option<String> },
    /// ブランチを離れて、コミットを直接指している。
    Detached { oid: String },
}

impl Default for Head {
    fn default() -> Self {
        Self::Branch {
            name: String::new(),
            oid: None,
        }
    }
}

impl Head {
    pub fn oid(&self) -> Option<&str> {
        match self {
            Self::Branch { oid, .. } => oid.as_deref(),
            Self::Detached { oid } => Some(oid),
        }
    }

    /// いるブランチの名前。
    pub fn branch(&self) -> Option<&str> {
        match self {
            Self::Branch { name, .. } => Some(name),
            Self::Detached { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RefKind {
    LocalBranch,
    RemoteBranch,
    Tag,
}

/// ブランチかタグ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ref {
    kind: RefKind,
    /// `main`・`origin/main`・`v1` のような短い名前。
    name: String,
    /// 指しているコミット（注釈付きタグはタグの先のコミット）。
    oid: String,
    upstream: Option<String>,
    /// 上流より進んでいるコミットの数と、遅れている数。
    ahead: usize,
    behind: usize,
}

impl Ref {
    pub fn kind(&self) -> RefKind {
        self.kind
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn oid(&self) -> &str {
        &self.oid
    }

    pub fn upstream(&self) -> Option<&str> {
        self.upstream.as_deref()
    }

    pub fn ahead(&self) -> usize {
        self.ahead
    }

    pub fn behind(&self) -> usize {
        self.behind
    }

    /// リモートブランチのリモートの名前と、リモートでのブランチの名前（`origin/a/b` なら `origin` と `a/b`）。
    ///
    /// リモートの名前に `/` を含むことはまれなので、最初の `/` で分ける。
    pub fn split_remote(&self) -> Option<(&str, &str)> {
        match self.kind {
            RefKind::RemoteBranch => self.name.split_once('/'),
            RefKind::LocalBranch | RefKind::Tag => None,
        }
    }
}

/// `for-each-ref` の出力を読む。リモートの `HEAD` のような別名は除く。
pub(super) fn parse_refs(output: &str) -> Vec<Ref> {
    output.lines().filter_map(parse_ref).collect()
}

fn parse_ref(line: &str) -> Option<Ref> {
    let mut fields = line.split('\0');
    let refname = fields.next()?;
    let oid = fields.next()?;
    let peeled = fields.next()?;
    let symref = fields.next()?;
    let upstream = fields.next()?;
    let track = fields.next()?;
    if !symref.is_empty() {
        return None;
    }
    let (kind, name) = if let Some(name) = refname.strip_prefix("refs/heads/") {
        (RefKind::LocalBranch, name)
    } else if let Some(name) = refname.strip_prefix("refs/remotes/") {
        (RefKind::RemoteBranch, name)
    } else if let Some(name) = refname.strip_prefix("refs/tags/") {
        (RefKind::Tag, name)
    } else {
        return None;
    };
    let (ahead, behind) = parse_track(track);
    Some(Ref {
        kind,
        name: name.to_owned(),
        oid: if peeled.is_empty() { oid } else { peeled }.to_owned(),
        upstream: (!upstream.is_empty()).then(|| upstream.to_owned()),
        ahead,
        behind,
    })
}

/// `ahead 2, behind 1` のような上流との差を読む。
fn parse_track(track: &str) -> (usize, usize) {
    let mut ahead = 0;
    let mut behind = 0;
    for part in track.split(", ") {
        if let Some(count) = part.strip_prefix("ahead ") {
            ahead = count.parse().unwrap_or(0);
        } else if let Some(count) = part.strip_prefix("behind ") {
            behind = count.parse().unwrap_or(0);
        }
    }
    (ahead, behind)
}

#[cfg(test)]
mod tests {
    use super::{RefKind, parse_refs, parse_track};

    #[test]
    fn parses_branches_tags_and_upstreams() {
        let output = "refs/heads/main\0aaa\0\0\0origin/main\0ahead 2, behind 1\n\
                      refs/remotes/origin/HEAD\0aaa\0\0refs/remotes/origin/main\0\0\n\
                      refs/remotes/origin/feature/x\0bbb\0\0\0\0\n\
                      refs/tags/v1\0ttt\0ccc\0\0\0\n";
        let refs = parse_refs(output);
        assert_eq!(refs.len(), 3);

        assert_eq!(refs[0].kind(), RefKind::LocalBranch);
        assert_eq!(refs[0].name(), "main");
        assert_eq!(refs[0].upstream(), Some("origin/main"));
        assert_eq!((refs[0].ahead(), refs[0].behind()), (2, 1));

        assert_eq!(refs[1].kind(), RefKind::RemoteBranch);
        assert_eq!(refs[1].split_remote(), Some(("origin", "feature/x")));
        assert_eq!(refs[1].upstream(), None);

        // 注釈付きタグは、タグの先のコミットを指す。
        assert_eq!(refs[2].kind(), RefKind::Tag);
        assert_eq!(refs[2].oid(), "ccc");
    }

    #[test]
    fn track_handles_gone_and_empty() {
        assert_eq!(parse_track(""), (0, 0));
        assert_eq!(parse_track("gone"), (0, 0));
        assert_eq!(parse_track("behind 3"), (0, 3));
    }
}
