//! Compose のファイルから、ローカルのファイルやディレクトリを指す所を読む。

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use tree_sitter::Node;

use super::written::{first_colon, fixed_part};
use super::{Reference, Target, is_remote, parse};
use crate::languages::language_for;

/// たどる節の数の上限。アンカーを重ねて参照すると、短いファイルでも際限なく増やせる。
const MAX_STEPS: usize = 500_000;
/// アンカーの参照と `<<` を、続けてたどる数の上限。自分自身を指すものもある。
const MAX_ALIASES: usize = 8;

/// 慣例の名前の Compose のファイルか（`compose.yaml`・`compose.dev.yaml`・`docker-compose*.yml`）。
pub fn is_compose(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    let named = name.starts_with("docker-compose")
        || name
            .strip_prefix("compose")
            .is_some_and(|rest| rest.starts_with(['.', '-', '_']));
    named && language_for(path) == "yaml"
}

/// 1 つのファイルから読んだもの。
#[derive(Default)]
pub struct Compose {
    pub references: Vec<Reference>,
    pub builds: Vec<Build>,
    pub services: Vec<Service>,
}

/// サービスの名前と、コンテナに見せているもの。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Service {
    pub name: String,
    pub mounts: Vec<Mount>,
    /// 見せている手元のパス。コンテナの中のパスが変数で決まらず、`mounts` にないものも含む。
    pub shown: Vec<PathBuf>,
}

/// コンテナに見せている、手元のファイルかディレクトリ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub local: PathBuf,
    pub container: String,
}

/// サービスのイメージの作り方。
pub struct Build {
    pub context: PathBuf,
    pub dockerfile: PathBuf,
}

/// `directory` にある Compose のファイルの中身 `source` を読む。
pub fn read(source: &str, directory: &Path, home: Option<&Path>) -> Compose {
    let Some(tree) = parse(source, &tree_sitter_yaml::LANGUAGE.into()) else {
        return Compose::default();
    };
    let mut reader = Reader {
        source,
        directory,
        home,
        anchors: anchors(source, tree.root_node()),
        steps: 0,
        seen: HashSet::new(),
        found: Compose::default(),
    };
    for document in children(tree.root_node()) {
        if let Some(content) = children(document).last() {
            reader.read_project(*content);
        }
    }
    reader.found
}

/// アンカーの名前と、それを付けた節。
fn anchors<'a>(source: &'a str, root: Node<'a>) -> HashMap<&'a str, Node<'a>> {
    let mut anchors = HashMap::new();
    if !source.contains('&') {
        return anchors;
    }
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if node.kind() == "anchor"
            && let Some(parent) = node.parent()
        {
            anchors.insert(source[node.byte_range()].trim_start_matches('&'), parent);
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return anchors;
            }
        }
    }
}

/// 値を持つ子。注釈（アンカー・型・コメント）は除く。
fn children(node: Node<'_>) -> Vec<Node<'_>> {
    node.named_children(&mut node.walk())
        .filter(|child| !matches!(child.kind(), "anchor" | "tag" | "comment"))
        .collect()
}

struct Reader<'a> {
    source: &'a str,
    directory: &'a Path,
    home: Option<&'a Path>,
    anchors: HashMap<&'a str, Node<'a>>,
    steps: usize,
    /// もう読んだ値の位置。アンカーで何度も参照されるものは、最初の使われ方に従う。
    seen: HashSet<usize>,
    found: Compose,
}

type Pairs<'a> = Vec<(&'a str, Node<'a>)>;

fn value<'a>(pairs: &Pairs<'a>, key: &str) -> Option<Node<'a>> {
    pairs
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, value)| *value)
}

impl<'a> Reader<'a> {
    fn read_project(&mut self, project: Node<'a>) {
        let project = self.pairs(project);
        for (key, section) in project {
            match key {
                "services" => {
                    for (name, service) in self.pairs(section) {
                        self.found.services.push(Service {
                            name: name.to_owned(),
                            ..Service::default()
                        });
                        self.read_service(service);
                    }
                }
                "configs" | "secrets" => {
                    for (_, item) in self.pairs(section) {
                        self.add_key(item, "file");
                    }
                }
                "include" => {
                    for item in self.items(section) {
                        self.add(item);
                        let item = self.pairs(item);
                        for key in ["path", "env_file", "project_directory"] {
                            if let Some(paths) = value(&item, key) {
                                self.add_all(paths);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn read_service(&mut self, service: Node<'a>) {
        for (key, setting) in self.pairs(service) {
            match key {
                "build" => self.read_build(setting),
                "env_file" => {
                    self.add_all(setting);
                    for file in self.items(setting) {
                        self.add_key(file, "path");
                    }
                }
                "label_file" => self.add_all(setting),
                "extends" => self.add_key(setting, "file"),
                "volumes" => {
                    for volume in self.items(setting) {
                        self.read_volume(volume);
                    }
                }
                "develop" => {
                    let develop = self.pairs(setting);
                    if let Some(watch) = value(&develop, "watch") {
                        for rule in self.items(watch) {
                            self.add_key(rule, "path");
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn read_build(&mut self, build: Node<'a>) {
        if let Some((written, range)) = self.scalar(build) {
            let context = self.add_written(written, range, self.directory);
            self.add_build(context, Some("Dockerfile".into()));
            return;
        }
        let build = self.pairs(build);
        let context = match value(&build, "context") {
            Some(context) => self
                .scalar(context)
                .and_then(|(written, range)| self.add_written(written, range, self.directory)),
            None => Some(self.directory.to_path_buf()),
        };
        let dockerfile = match (value(&build, "dockerfile"), &context) {
            (Some(file), Some(context)) => self
                .scalar(file)
                .and_then(|(written, range)| self.add_written(written, range, context)),
            (Some(_), None) => None,
            (None, _) => Some("Dockerfile".into()),
        };
        self.add_build(context, dockerfile);
        let Some(additional) = value(&build, "additional_contexts") else {
            return;
        };
        for (_, context) in self.pairs(additional) {
            self.add(context);
        }
        for item in self.items(additional) {
            if let Some((written, range)) = self.scalar(item)
                && let Some(equal) = written.find('=')
            {
                let start = range.start + equal + 1;
                self.add_written(&written[equal + 1..], start..range.end, self.directory);
            }
        }
    }

    fn add_build(&mut self, context: Option<PathBuf>, dockerfile: Option<PathBuf>) {
        if let (Some(context), Some(dockerfile)) = (context, dockerfile) {
            self.found.builds.push(Build {
                dockerfile: context.join(dockerfile),
                context,
            });
        }
    }

    fn read_volume(&mut self, volume: Node<'a>) {
        if let Some((written, range)) = self.scalar(volume) {
            // `:` のないものは、コンテナの中のパスだけ。
            let Some(end) = first_colon(written) else {
                return;
            };
            let host = &written[..end];
            // ディレクトリを指す書き方でなければ、ボリュームの名前。
            if fixed_part(host, false).is_some_and(|host| host.path.starts_with(['.', '/', '~'])) {
                let local = self.add_written(host, range.start..range.start + end, self.directory);
                let rest = &written[end + 1..];
                let container = first_colon(rest).map_or(rest, |end| &rest[..end]);
                self.add_mount(local, container);
            }
            return;
        }
        let volume = self.pairs(volume);
        let kind = value(&volume, "type").and_then(|kind| self.scalar(kind));
        if kind.is_some_and(|(kind, _)| kind == "bind")
            && let Some(source) = value(&volume, "source").or_else(|| value(&volume, "src"))
        {
            let written = self.scalar(source);
            let local = written
                .and_then(|(written, range)| self.add_written(written, range, self.directory));
            let target = value(&volume, "target")
                .or_else(|| value(&volume, "destination"))
                .or_else(|| value(&volume, "dst"));
            if let Some((container, _)) = target.and_then(|target| self.scalar(target)) {
                self.add_mount(local, container);
            }
        }
    }

    /// 読んでいるサービスに、見せているものを加える。
    fn add_mount(&mut self, local: Option<PathBuf>, container: &str) {
        let (Some(local), Some(service)) = (local, self.found.services.last_mut()) else {
            return;
        };
        service.shown.push(local.clone());
        let container = fixed_part(container, false)
            .filter(|container| container.complete && container.path.starts_with('/'));
        if let Some(container) = container {
            service.mounts.push(Mount {
                local,
                container: container.path,
            });
        }
    }

    /// `node` の `key` の値が指すものを加える。
    fn add_key(&mut self, node: Node<'a>, key: &str) {
        let pairs = self.pairs(node);
        if let Some(path) = value(&pairs, key) {
            self.add(path);
        }
    }

    /// 1 つのパスか、パスの並び。
    fn add_all(&mut self, node: Node<'a>) {
        self.add(node);
        for item in self.items(node) {
            self.add(item);
        }
    }

    fn add(&mut self, node: Node<'a>) {
        if let Some((written, range)) = self.scalar(node) {
            self.add_written(written, range, self.directory);
        }
    }

    /// `base` からのパス `written` が指すものを加える。最後まで決まれば、そのパスを返す。
    fn add_written(&mut self, written: &str, range: Range<usize>, base: &Path) -> Option<PathBuf> {
        if is_remote(written) || written.starts_with("service:") || written.starts_with("target:") {
            return None;
        }
        let fixed = fixed_part(written, false)?;
        let path = match fixed.path.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => {
                self.home?.join(rest.trim_start_matches('/'))
            }
            _ => base.join(&fixed.path),
        };
        if self.seen.insert(range.start) {
            self.found.references.push(Reference {
                range,
                target: Target::Path(path.clone()),
            });
        }
        fixed.complete.then_some(path)
    }

    /// 上限を超えたら、何も見つからないことにして、読み終える。
    fn step(&mut self) -> Option<()> {
        self.steps += 1;
        (self.steps <= MAX_STEPS).then_some(())
    }

    /// `node` の中身。アンカーの参照なら、その先の中身。
    fn content(&mut self, mut node: Node<'a>) -> Option<Node<'a>> {
        let mut aliases = 0;
        loop {
            self.step()?;
            node = match node.kind() {
                "block_node" | "flow_node" => *children(node).last()?,
                "alias" if aliases < MAX_ALIASES => {
                    aliases += 1;
                    let name = self.source[node.byte_range()].trim_start_matches('*');
                    *self.anchors.get(name)?
                }
                "alias" => return None,
                _ => return Some(node),
            };
        }
    }

    /// 対応表の、名前と値。`<<` で取り込んだものは、自分のものの後に並べる。
    fn pairs(&mut self, node: Node<'a>) -> Pairs<'a> {
        self.pairs_within(node, MAX_ALIASES)
    }

    fn pairs_within(&mut self, node: Node<'a>, depth: usize) -> Pairs<'a> {
        let mut pairs = Vec::new();
        let mut merged = Vec::new();
        let Some(mapping) = self
            .content(node)
            .filter(|node| matches!(node.kind(), "block_mapping" | "flow_mapping"))
        else {
            return pairs;
        };
        let mut cursor = mapping.walk();
        for pair in mapping.named_children(&mut cursor) {
            if self.step().is_none() {
                break;
            }
            let (Some(key), Some(value)) = (
                pair.child_by_field_name("key"),
                pair.child_by_field_name("value"),
            ) else {
                continue;
            };
            match self.scalar(key) {
                Some(("<<", _)) if depth > 0 => {
                    let sources = self.items(value);
                    let sources = if sources.is_empty() {
                        vec![value]
                    } else {
                        sources
                    };
                    for source in sources {
                        merged.extend(self.pairs_within(source, depth - 1));
                    }
                }
                Some((key, _)) => pairs.push((key, value)),
                None => {}
            }
        }
        pairs.extend(merged);
        pairs
    }

    /// 並びの要素。並びでなければ空。
    fn items(&mut self, node: Node<'a>) -> Vec<Node<'a>> {
        let items: Vec<_> = match self.content(node) {
            Some(list) if list.kind() == "flow_sequence" => children(list),
            Some(list) if list.kind() == "block_sequence" => children(list)
                .into_iter()
                .filter_map(|item| children(item).last().copied())
                .collect(),
            _ => Vec::new(),
        };
        // 長い並びを、アンカーで何度も参照するものがある。
        self.steps += items.len();
        items
    }

    /// 1 行に書かれた文字列と、引用符を除いた範囲。エスケープのあるものは、範囲と中身が
    /// 合わないので扱わない。
    fn scalar(&mut self, node: Node<'a>) -> Option<(&'a str, Range<usize>)> {
        let node = self.content(node)?;
        let range = node.byte_range();
        let (range, escape) = match node.kind() {
            "plain_scalar" => (range, None),
            "double_quote_scalar" => (range.start + 1..range.end - 1, Some("\\")),
            "single_quote_scalar" => (range.start + 1..range.end - 1, Some("''")),
            _ => return None,
        };
        let text = self.source.get(range.clone())?;
        let simple = !text.contains('\n') && escape.is_none_or(|escape| !text.contains(escape));
        simple.then_some((text, range))
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    const DIRECTORY: &str = "/project/deploy";

    /// 見つけた所の、書かれた文字と指す先。
    fn found(source: &str) -> Vec<(&str, String)> {
        read(source, Path::new(DIRECTORY), Some(Path::new("/home/me")))
            .references
            .into_iter()
            .map(|reference| {
                let Target::Path(path) = reference.target else {
                    panic!("{:?}", reference.target);
                };
                (&source[reference.range], path.display().to_string())
            })
            .collect()
    }

    fn at(path: &str) -> String {
        format!("{DIRECTORY}/{path}")
    }

    #[test]
    fn compose_files_are_recognized_by_name() {
        for name in [
            "compose.yaml",
            "compose.yml",
            "compose.dev.yaml",
            "compose-dev.yml",
            "docker-compose.yml",
            "docker-compose.override.yml",
            "docker-compose-prod.yaml",
            "Docker-Compose.yml",
        ] {
            assert!(is_compose(Path::new(name)), "{name}");
        }
        for name in ["composer.yaml", "compose.json", "docker.yml", "compose"] {
            assert!(!is_compose(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn reads_the_build_of_services() {
        let source = "\
services:
  a:
    build: ./a
  b:
    build:
      context: ../b # コメント
      dockerfile: docker/Dockerfile
      additional_contexts:
        shared: ../shared
        image: docker-image://alpine
        other: service:a
  c:
    build:
      dockerfile: 'c.Dockerfile'
      additional_contexts: [\"lib=../lib\", \"repo=https://example.com/x.git\"]
  d:
    build: https://github.com/a/b.git
  e:
    build:
      context: ${CONTEXT}
      dockerfile: Dockerfile
";
        assert_eq!(
            found(source),
            [
                ("./a", at("./a")),
                ("../b", at("../b")),
                ("docker/Dockerfile", at("../b/docker/Dockerfile")),
                ("../shared", at("../shared")),
                ("c.Dockerfile", at("c.Dockerfile")),
                ("../lib", at("../lib")),
            ]
        );
        let builds: Vec<_> = read(source, Path::new(DIRECTORY), None)
            .builds
            .into_iter()
            .map(|build| build.dockerfile.display().to_string())
            .collect();
        assert_eq!(
            builds,
            [
                at("./a/Dockerfile"),
                at("../b/docker/Dockerfile"),
                at("c.Dockerfile")
            ]
        );
    }

    #[test]
    fn reads_the_files_of_services() {
        let source = "\
services:
  a:
    env_file: .env
    extends:
      file: common.yml
      service: base
    volumes:
      - ./src:/app:ro
      - \"${DATA:-./data}:/data\"
      - ~/.ssh:/ssh
      - named:/named
      - /only/in/container
      - ${UNKNOWN}:/x
      - ./more:${UNKNOWN}
      - type: bind
        source: ./long
        target: /long
      - type: volume
        source: named
        target: /named
    develop:
      watch:
        - path: ./web
          action: sync
  b:
    env_file:
      - one.env
      - path: /etc/two.env
        required: false
    extends: a
";
        let services = read(source, Path::new(DIRECTORY), Some(Path::new("/home/me"))).services;
        let names: Vec<_> = services.iter().map(|service| &*service.name).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(services[0].shown.len(), 5);
        assert_eq!(services[0].shown[3], Path::new(&at("./more")));
        let mounts: Vec<_> = services
            .iter()
            .flat_map(|service| &service.mounts)
            .map(|mount| (mount.local.display().to_string(), &*mount.container))
            .collect();
        assert_eq!(
            mounts,
            [
                (at("./src"), "/app"),
                (at("./data"), "/data"),
                ("/home/me/.ssh".to_owned(), "/ssh"),
                (at("./long"), "/long"),
            ]
        );
        assert_eq!(
            found(source),
            [
                (".env", at(".env")),
                ("common.yml", at("common.yml")),
                ("./src", at("./src")),
                ("${DATA:-./data}", at("./data")),
                ("~/.ssh", "/home/me/.ssh".to_owned()),
                ("./more", at("./more")),
                ("./long", at("./long")),
                ("./web", at("./web")),
                ("one.env", at("one.env")),
                ("/etc/two.env", "/etc/two.env".to_owned()),
            ]
        );
    }

    #[test]
    fn reads_the_files_outside_of_services() {
        let source = "\
include:
  - other.yaml
  - path: [a.yaml, b.yaml]
    env_file: a.env
configs:
  nginx: {file: ./nginx.conf}
secrets:
  key:
    file: ./key.txt
  token:
    environment: TOKEN
volumes:
  data: {}
";
        assert_eq!(
            found(source),
            [
                ("other.yaml", at("other.yaml")),
                ("a.yaml", at("a.yaml")),
                ("b.yaml", at("b.yaml")),
                ("a.env", at("a.env")),
                ("./nginx.conf", at("./nginx.conf")),
                ("./key.txt", at("./key.txt")),
            ]
        );
    }

    #[test]
    fn follows_anchors_and_merges() {
        let source = "\
x-build: &build
  context: ./app
  dockerfile: base.Dockerfile
x-files: &files [./shared.env]
services:
  a:
    build: *build
    env_file: *files
  b:
    build:
      <<: *build
      dockerfile: own.Dockerfile
";
        assert_eq!(
            found(source),
            [
                ("./app", at("./app")),
                ("base.Dockerfile", at("./app/base.Dockerfile")),
                ("./shared.env", at("./shared.env")),
                ("own.Dockerfile", at("./app/own.Dockerfile")),
            ]
        );
    }

    #[test]
    fn broken_or_endless_files_are_given_up() {
        for source in [
            "",
            "services: [",
            "services:\n  a:\n   build: {context: \n b",
            "services: &a\n  <<: *a\n  b: *a\n",
            "\"\n'",
        ] {
            found(source);
        }
        // どの段も、前の段を 10 回ずつ取り込む。
        let nested = |levels: usize| {
            let mut source = "x0: &a0 {build: ./a}\n".to_owned();
            for level in 1..=levels {
                let merged = vec![format!("*a{}", level - 1); 10].join(", ");
                writeln!(source, "x{level}: &a{level} {{<<: [{merged}]}}").unwrap();
            }
            writeln!(source, "services:\n  a: *a{levels}").unwrap();
            source
        };
        assert_eq!(found(&nested(3)), [("./a", at("./a"))]);
        assert_eq!(found(&nested(8)), []);
    }
}
