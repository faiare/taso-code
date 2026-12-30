//! Compose のファイルと Dockerfile の中の、ローカルのファイルやディレクトリを指す所。
//!
//! 見るだけで、`docker` などのプログラムは動かさない。環境変数の中身も使わない。

mod compose;
mod containerfile;
mod written;

use std::fs;
use std::ops::{ControlFlow, Range};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use tree_sitter::{Language, ParseOptions, Parser, Tree};

pub use self::compose::{Mount, Service};
use crate::app_data::home_dir;
use crate::document::LIGHT_BYTES;
use crate::path_location::PathLocation;

/// 構文を調べるのを諦めるまでの時間。
const PARSE_LIMIT: Duration = Duration::from_secs(2);
/// Dockerfile のコンテキストを知るために読む、Compose のファイルの数の上限。
const MAX_COMPOSE_FILES: usize = 20;

/// ファイルを指す所。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    /// 書かれている範囲（バイト）。
    pub range: Range<usize>,
    target: Target,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Path(PathBuf),
    /// Dockerfile の、ビルドのコンテキストからの相対パス。
    InContext(PathBuf),
}

/// 指す先。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// エディタで開くファイル。
    File(PathBuf),
    /// ツリーか、OS のファイルマネージャーで見せるもの。
    Show(PathLocation),
    /// 実在しない。探した場所を、探した順に持つ。
    Missing(Vec<PathBuf>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Compose,
    Dockerfile,
}

/// パスを指す所を読めるファイル。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockerFile {
    kind: Kind,
    path: PathBuf,
    /// プロジェクトのディレクトリ。単体で開いたファイルなら `None`。
    root: Option<PathBuf>,
}

impl DockerFile {
    /// `language` の種類で開いた `path` が、読めるファイルなら返す。
    pub fn new(path: &Path, language: &str, root: Option<&Path>) -> Option<Self> {
        let kind = match language {
            "yaml" if compose::is_compose(path) => Kind::Compose,
            "containerfile" => Kind::Dockerfile,
            _ => return None,
        };
        Some(Self {
            kind,
            path: path.to_path_buf(),
            root: root.map(Path::to_path_buf),
        })
    }

    fn directory(&self) -> &Path {
        self.path.parent().unwrap_or(&self.path)
    }

    /// 中身 `source` の、ファイルを指す所。時間がかかりうるので、バックグラウンドで呼ぶ。
    pub fn references(&self, source: &str) -> Vec<Reference> {
        match self.kind {
            Kind::Compose => {
                compose::read(source, self.directory(), home_dir().as_deref()).references
            }
            Kind::Dockerfile => containerfile::read(source),
        }
    }

    /// `reference` の指す先。ディスクを見るので、バックグラウンドで呼ぶ。
    pub fn locate(&self, reference: &Reference) -> Destination {
        let tried = match &reference.target {
            Target::Path(path) => vec![path.clone()],
            Target::InContext(path) => {
                let mut tried = Vec::new();
                for context in self.contexts() {
                    let path = normalize(&context.join(path));
                    if !tried.contains(&path) {
                        tried.push(path);
                    }
                }
                tried
            }
        };
        // 単体で開いたファイルでは、そのディレクトリの中だけをエディタで開く。
        let root = self.root.as_deref().unwrap_or(self.directory());
        let Some(found) = tried.iter().find_map(|path| PathLocation::find(path, root)) else {
            return Destination::Missing(tried.iter().map(|path| normalize(path)).collect());
        };
        match found {
            PathLocation::InTree(path) if path.is_file() => Destination::File(path),
            // ツリーがない。
            PathLocation::InTree(path) if self.root.is_none() => {
                Destination::Show(PathLocation::Outside(path))
            }
            found => Destination::Show(found),
        }
    }

    /// Dockerfile の中のパスの起点になりうるディレクトリ。確からしい順。
    fn contexts(&self) -> Vec<PathBuf> {
        let mut contexts = self.contexts_in_compose();
        contexts.push(self.directory().to_path_buf());
        contexts.extend(self.root.clone());
        contexts
    }

    /// この Dockerfile を使う Compose のファイルが決めているコンテキスト。同じディレクトリから、
    /// プロジェクトの直下までを探す。
    fn contexts_in_compose(&self) -> Vec<PathBuf> {
        let root = self.root.as_deref().unwrap_or(self.directory());
        let home = home_dir();
        let own = normalize(&self.path);
        self.directory()
            .ancestors()
            .take_while(|directory| directory.starts_with(root))
            .flat_map(compose_files)
            .take(MAX_COMPOSE_FILES)
            .filter_map(|path| {
                let source = read_small(&path)?;
                Some(compose::read(&source, path.parent()?, home.as_deref()).builds)
            })
            .flatten()
            .filter(|build| normalize(&build.dockerfile) == own)
            .map(|build| build.context)
            .collect()
    }
}

/// `directory` の Compose のファイルで、コンテナに見せているもの。ディスクを読む。
pub fn mounts(directory: &Path) -> Vec<Mount> {
    let services = compose_services(directory).into_iter();
    services
        .flat_map(|(_, services)| services)
        .flat_map(|service| service.mounts)
        .collect()
}

/// `directory` の直下の Compose のファイルと、そのサービス。ディスクを読む。
pub fn compose_services(directory: &Path) -> Vec<(PathBuf, Vec<Service>)> {
    let home = home_dir();
    compose_files(directory)
        .into_iter()
        .take(MAX_COMPOSE_FILES)
        .filter_map(|path| {
            let read = compose::read(&read_small(&path)?, directory, home.as_deref());
            Some((path, read.services))
        })
        .collect()
}

/// `directory` の直下の Compose のファイル。名前の順。
fn compose_files(directory: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| compose::is_compose(path))
        .collect();
    files.sort_unstable();
    files
}

fn read_small(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    let small = usize::try_from(metadata.len()).is_ok_and(|len| len <= LIGHT_BYTES);
    (metadata.is_file() && small)
        .then(|| fs::read_to_string(path).ok())
        .flatten()
}

/// `.` と `..` を、書かれたとおりに畳んだパス。
pub fn normalize(path: &Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            component => normal.push(component),
        }
    }
    normal
}

/// ローカルのパスでなく、URL か Git のリポジトリか。
fn is_remote(written: &str) -> bool {
    written.contains("://") || written.starts_with("git@") || written.starts_with("github.com/")
}

/// `source` の構文木。時間がかかりすぎれば諦める。
pub fn parse(source: &str, language: &Language) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(language).ok()?;
    let started = Instant::now();
    let mut watch = |_: &_| {
        if started.elapsed() > PARSE_LIMIT {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    parser.parse_with_options(
        &mut |offset, _| source.as_bytes().get(offset..).unwrap_or_default(),
        None,
        Some(ParseOptions::new().progress_callback(&mut watch)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `files` を置いたプロジェクト。
    fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("project");
        for (name, contents) in files {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        (dir, root)
    }

    /// `root` の `name` の中の `written` が指す先。
    fn destination(root: Option<&Path>, path: &Path, written: &str) -> Destination {
        let language = crate::languages::language_for(path);
        let file = DockerFile::new(path, language, root).unwrap();
        let source = fs::read_to_string(path).unwrap();
        let reference = file
            .references(&source)
            .into_iter()
            .find(|reference| &source[reference.range.clone()] == written)
            .unwrap();
        file.locate(&reference)
    }

    #[test]
    fn compose_paths_lead_into_the_project_or_out_of_it() {
        let compose = "\
services:
  a:
    build: {context: ./app, dockerfile: dev.Dockerfile}
    volumes: ['../outside:/x']
    env_file: missing/../gone.env
";
        let (_dir, root) = project(&[
            ("compose.yaml", compose),
            ("app/dev.Dockerfile", ""),
            ("../outside/a.txt", ""),
        ]);
        let path = root.join("compose.yaml");
        let to = |written| destination(Some(&root), &path, written);
        let shown = |path| Destination::Show(PathLocation::InTree(path));
        assert_eq!(to("./app"), shown(root.join("app")));
        assert_eq!(
            to("dev.Dockerfile"),
            Destination::File(root.join("app/dev.Dockerfile"))
        );
        let outside = root.parent().unwrap().join("outside");
        assert_eq!(
            to("../outside"),
            Destination::Show(PathLocation::Outside(outside))
        );
        assert_eq!(
            to("missing/../gone.env"),
            Destination::Missing(vec![root.join("gone.env")])
        );
    }

    #[test]
    fn dockerfile_paths_start_from_the_context_of_its_compose_file() {
        let (_dir, root) = project(&[
            (
                "deploy/compose.yaml",
                "services: {a: {build: {context: ../web, dockerfile: ../deploy/php/Dockerfile}}}",
            ),
            ("deploy/php/Dockerfile", "COPY a.txt b.txt c.txt d.txt /x\n"),
            ("web/a.txt", ""),
            ("deploy/php/a.txt", ""),
            ("deploy/php/b.txt", ""),
            ("b.txt", ""),
            ("c.txt", ""),
        ]);
        let path = root.join("deploy/php/Dockerfile");
        let to = |written| destination(Some(&root), &path, written);
        assert_eq!(to("a.txt"), Destination::File(root.join("web/a.txt")));
        assert_eq!(
            to("b.txt"),
            Destination::File(root.join("deploy/php/b.txt"))
        );
        assert_eq!(to("c.txt"), Destination::File(root.join("c.txt")));
        assert_eq!(
            to("d.txt"),
            Destination::Missing(vec![
                root.join("web/d.txt"),
                root.join("deploy/php/d.txt"),
                root.join("d.txt"),
            ])
        );
    }

    #[test]
    fn a_dockerfile_without_a_project_uses_its_own_directory() {
        let (_dir, root) = project(&[("Dockerfile", "COPY a.txt src /x\n"), ("a.txt", "")]);
        fs::create_dir(root.join("src")).unwrap();
        let path = root.join("Dockerfile");
        assert_eq!(
            destination(None, &path, "a.txt"),
            Destination::File(root.join("a.txt"))
        );
        assert_eq!(
            destination(None, &path, "src"),
            Destination::Show(PathLocation::Outside(root.join("src")))
        );
    }

    #[test]
    fn other_files_are_not_read() {
        let new = |path: &str, language| DockerFile::new(Path::new(path), language, None);
        assert!(new("/a/config.yaml", "yaml").is_none());
        // 種類を選び直したもの。
        assert!(new("/a/compose.yaml", "text").is_none());
        assert!(new("/a/build", "containerfile").is_some());
    }
}
