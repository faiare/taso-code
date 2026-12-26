//! Dockerfile から、ビルドに使うファイルを指す所（`COPY` と `ADD`）を読む。

use std::path::{Component, PathBuf};

use tree_sitter::Node;

use super::written::fixed_part;
use super::{Reference, Target, is_remote, parse};

/// Dockerfile の中身 `source` を読む。
pub fn read(source: &str) -> Vec<Reference> {
    let Some(tree) = parse(source, &tree_sitter_containerfile::LANGUAGE.into()) else {
        return Vec::new();
    };
    let root = tree.root_node();
    // `ONBUILD` の中のものは、ほかのイメージを作るときの起点から探すので、読まない。
    root.named_children(&mut root.walk())
        .filter(|node| matches!(node.kind(), "copy_instruction" | "add_instruction"))
        .flat_map(|instruction| sources(source, instruction))
        .collect()
}

/// `COPY` か `ADD` の、写す元。
fn sources(source: &str, instruction: Node) -> Vec<Reference> {
    let mut paths = Vec::new();
    for child in instruction.named_children(&mut instruction.walk()) {
        let range = child.byte_range();
        match child.kind() {
            // ほかのイメージの中のパス。
            "param" if source[range.clone()].starts_with("--from") => return Vec::new(),
            "path" => paths.push(range),
            "json_string_array" => paths.extend(
                child
                    .named_children(&mut child.walk())
                    .filter(|item| item.kind() == "json_string")
                    .map(|item| item.start_byte() + 1..item.end_byte() - 1),
            ),
            _ => {}
        }
    }
    // 最後は、写す先。
    paths.pop();
    paths
        .into_iter()
        .filter_map(|range| {
            let written = source.get(range.clone())?;
            if is_remote(written) || written.starts_with("<<") || written.contains('\\') {
                return None;
            }
            Some(Reference {
                range,
                target: Target::InContext(in_context(&fixed_part(written, true)?.path)),
            })
        })
        .collect()
}

/// `path` の、コンテキストからの相対パス。先頭の `/` はコンテキストを指し、`..` でもその外には
/// 出ない。
fn in_context(path: &str) -> PathBuf {
    let mut inside = PathBuf::new();
    for component in PathBuf::from(path).components() {
        match component {
            Component::Normal(name) => inside.push(name),
            Component::ParentDir => {
                inside.pop();
            }
            _ => {}
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(source: &str) -> Vec<(&str, String)> {
        read(source)
            .into_iter()
            .map(|reference| {
                let Target::InContext(path) = reference.target else {
                    panic!("{:?}", reference.target);
                };
                (&source[reference.range], path.display().to_string())
            })
            .collect()
    }

    #[test]
    fn reads_the_sources_of_copy_and_add() {
        let source = "\
FROM alpine AS base
COPY package.json yarn.lock ./
copy --chown=a:b /conf/app.ini \\
  ../up /etc/
COPY . .
COPY src/*.json ${DIR:-assets}/a data/${ENV}/x $UNKNOWN /x
COPY [\"with space.txt\", \"/dst/\"]
ADD https://example.com/a.tar.gz local.tar /x
ADD git@github.com:a/b.git /x
COPY --from=base /etc/passwd /etc/passwd
COPY <<EOF /hello
COPY not/a/file /x
EOF
ONBUILD COPY child /x
RUN cp a b
";
        let expected = [
            ("package.json", "package.json"),
            ("yarn.lock", "yarn.lock"),
            ("/conf/app.ini", "conf/app.ini"),
            ("../up", "up"),
            (".", ""),
            ("src/*.json", "src"),
            ("${DIR:-assets}/a", "assets/a"),
            ("data/${ENV}/x", "data"),
            ("with space.txt", "with space.txt"),
            ("local.tar", "local.tar"),
        ];
        assert_eq!(
            found(source),
            expected.map(|(written, path)| (written, path.to_owned()))
        );
    }

    #[test]
    fn broken_files_are_read_as_far_as_possible() {
        for source in ["", "COPY", "COPY a", "COPY [\"a\"", "COPY [\"", "\u{0}COPY"] {
            found(source);
        }
    }
}
