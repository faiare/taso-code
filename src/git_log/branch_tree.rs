//! Git のツールウィンドウの左に出す、ブランチとタグのツリー。
//!
//! 名前を `/` で区切って入れ子にする（`feature/a` は `feature` の下の `a`）。

use std::collections::HashSet;

use gpui_kit::component::tree::TreeItem;

use crate::git::{Ref, RefKind, Snapshot};

/// HEAD の行の id。
pub const HEAD_ID: &str = "head";

/// 行の id から分かる、行が表すもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Head,
    Ref { kind: RefKind, name: String },
    Folder,
}

/// ブランチかタグの行の id。
fn ref_id(kind: RefKind, name: &str) -> String {
    let prefix = match kind {
        RefKind::LocalBranch => "local",
        RefKind::RemoteBranch => "remote",
        RefKind::Tag => "tag",
    };
    format!("ref:{prefix}:{name}")
}

/// 行の id を読む。
pub fn node(id: &str) -> Node {
    if id == HEAD_ID {
        return Node::Head;
    }
    let Some(rest) = id.strip_prefix("ref:") else {
        return Node::Folder;
    };
    let Some((prefix, name)) = rest.split_once(':') else {
        return Node::Folder;
    };
    let kind = match prefix {
        "local" => RefKind::LocalBranch,
        "remote" => RefKind::RemoteBranch,
        "tag" => RefKind::Tag,
        _ => return Node::Folder,
    };
    Node::Ref {
        kind,
        name: name.to_owned(),
    }
}

/// 既定でフォルダーを開いておくか。タグは数が多くなりがちなので閉じておく。
fn expanded_by_default(id: &str) -> bool {
    !id.starts_with("dir:tag")
}

/// ツリーの行を作る。
///
/// `toggled` は利用者が既定から開閉を切り替えたフォルダーの id。`filter` が空でなければ、
/// 名前にそれを含む（大文字・小文字を区別しない）ものだけを、フォルダーを開いて出す。
pub fn build(snapshot: &Snapshot, filter: &str, toggled: &HashSet<String>) -> Vec<TreeItem> {
    let filter = filter.trim().to_lowercase();
    let matches = |r: &&Ref| filter.is_empty() || r.name().to_lowercase().contains(&filter);
    let expanded =
        |id: &str| !filter.is_empty() || (expanded_by_default(id) != toggled.contains(id));

    let head_label = match snapshot.head().branch() {
        Some(name) => format!("HEAD（{name}）"),
        None => "HEAD（ブランチなし）".to_owned(),
    };
    let mut items = vec![TreeItem::new(HEAD_ID, head_label)];
    for (kind, id, label) in [
        (RefKind::LocalBranch, "dir:local", "ローカル"),
        (RefKind::RemoteBranch, "dir:remote", "リモート"),
        (RefKind::Tag, "dir:tag", "タグ"),
    ] {
        let refs: Vec<&Ref> = snapshot
            .refs()
            .iter()
            .filter(|r| r.kind() == kind)
            .filter(matches)
            .collect();
        if refs.is_empty() {
            continue;
        }
        let children = nest(&refs, kind, id, "", &expanded);
        items.push(
            TreeItem::new(id, label)
                .folder(true)
                .expanded(expanded(id))
                .children(children),
        );
    }
    items
}

/// `refs`（名前が `prefix` で始まるもの）を、`prefix` の次の `/` までで束ねる。
fn nest(
    refs: &[&Ref],
    kind: RefKind,
    parent_id: &str,
    prefix: &str,
    expanded: &dyn Fn(&str) -> bool,
) -> Vec<TreeItem> {
    let mut folders: Vec<&str> = Vec::new();
    let mut leaves = Vec::new();
    for r in refs {
        let rest = &r.name()[prefix.len()..];
        match rest.split_once('/') {
            Some((folder, _)) => {
                if !folders.contains(&folder) {
                    folders.push(folder);
                }
            }
            None => leaves.push(TreeItem::new(ref_id(kind, r.name()), rest.to_owned())),
        }
    }
    let mut items: Vec<TreeItem> = folders
        .into_iter()
        .map(|folder| {
            let id = format!("{parent_id}/{folder}");
            let inner_prefix = format!("{prefix}{folder}/");
            let inner: Vec<&Ref> = refs
                .iter()
                .copied()
                .filter(|r| r.name().starts_with(&inner_prefix))
                .collect();
            let children = nest(&inner, kind, &id, &inner_prefix, expanded);
            TreeItem::new(id.clone(), folder.to_owned())
                .folder(true)
                .expanded(expanded(&id))
                .children(children)
        })
        .collect();
    items.extend(leaves);
    items
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use gpui_kit::component::tree::TreeItem;

    use super::{HEAD_ID, Node, build, node};
    use crate::git::test_repo::{git, init};
    use crate::git::{RefKind, Repository};

    /// `[ラベル, 子…]` の形に書き出す。
    fn outline(items: &[TreeItem]) -> Vec<String> {
        fn walk(items: &[TreeItem], depth: usize, lines: &mut Vec<String>) {
            for item in items {
                let mark = if item.is_folder() {
                    if item.is_expanded() { "v " } else { "> " }
                } else {
                    ""
                };
                lines.push(format!("{}{mark}{}", "  ".repeat(depth), item.label));
                walk(&item.children, depth + 1, lines);
            }
        }
        let mut lines = Vec::new();
        walk(items, 0, &mut lines);
        lines
    }

    fn snapshot() -> (tempfile::TempDir, crate::git::Snapshot) {
        let dir = init();
        git(dir.path(), &["branch", "feature/a"]);
        git(dir.path(), &["branch", "feature/deep/b"]);
        git(dir.path(), &["tag", "v1"]);
        let snapshot = Repository::discover(dir.path())
            .unwrap()
            .snapshot(10)
            .unwrap();
        (dir, snapshot)
    }

    #[test]
    fn nests_branches_by_slash() {
        let (_dir, snapshot) = snapshot();
        let items = build(&snapshot, "", &HashSet::new());
        assert_eq!(
            outline(&items),
            [
                "HEAD（main）",
                "v ローカル",
                "  v feature",
                "    v deep",
                "      b",
                "    a",
                "  main",
                "> タグ",
                "  v1",
            ]
        );
    }

    #[test]
    fn toggled_folders_flip_their_default() {
        let (_dir, snapshot) = snapshot();
        let toggled = HashSet::from(["dir:local/feature".to_owned(), "dir:tag".to_owned()]);
        let lines = outline(&build(&snapshot, "", &toggled));
        assert!(lines.contains(&"  > feature".to_owned()));
        assert!(lines.contains(&"v タグ".to_owned()));
    }

    #[test]
    fn filter_keeps_matching_names_and_opens_folders() {
        let (_dir, snapshot) = snapshot();
        let items = build(&snapshot, "B", &HashSet::from(["dir:local".to_owned()]));
        assert_eq!(
            outline(&items),
            [
                "HEAD（main）",
                "v ローカル",
                "  v feature",
                "    v deep",
                "      b",
            ]
        );
    }

    #[test]
    fn ids_round_trip_to_nodes() {
        let (_dir, snapshot) = snapshot();
        let items = build(&snapshot, "", &HashSet::new());
        assert_eq!(node(HEAD_ID), Node::Head);
        assert_eq!(node(&items[1].id), Node::Folder);
        let main = items[1].children.last().unwrap();
        assert_eq!(
            node(&main.id),
            Node::Ref {
                kind: RefKind::LocalBranch,
                name: "main".into()
            }
        );
    }
}
