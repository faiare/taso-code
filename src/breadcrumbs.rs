//! ファイルの場所を、上の階層から順に並べたパンくず。
//!
//! プロジェクトの中はプロジェクトから、標準ライブラリなどはそのライブラリから並べ、置いてある
//! 実際の場所は出さない。

use std::path::{Path, PathBuf};

use gpui_kit::{App, SharedString};

use crate::app_data::home_dir;
use crate::external_files;
use crate::file_ops::display_name;
use crate::library_files::{self, Library};
use crate::localization::tr;
use crate::welcome::display_path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breadcrumbs {
    top: Top,
    /// `top` の下の、ディレクトリとファイルの名前。
    names: Vec<String>,
}

/// パンくずの始まり。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Top {
    /// プロジェクトのルート。
    Project(PathBuf),
    Library(Library),
    ExternalFiles,
    /// どれでもない。パスのとおりに並べる。
    Disk,
}

/// パンくずの 1 つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumb {
    pub label: SharedString,
    /// プロジェクトの中なら、そのパス。
    pub in_project: Option<PathBuf>,
}

impl Breadcrumbs {
    /// `root` のプロジェクト（単体のファイルのウィンドウでは `None`）で開いた `path` のもの。
    pub fn of(path: &Path, root: Option<&Path>, cx: &App) -> Self {
        let library = library_files::find(path, cx);
        // ホームディレクトリなどを開くと、言語サーバーの写しもプロジェクトの中に入る。
        if let Some(file) = library
            .as_ref()
            .filter(|file| file.library.belongs_to_server())
        {
            return Self::new(Top::Library(file.library), file.names.clone());
        }
        if external_files::contains(path, cx) {
            return Self::new(Top::ExternalFiles, vec![display_name(path)]);
        }
        if let Some(root) = root
            && let Ok(rest) = path.strip_prefix(root)
        {
            return Self::new(Top::Project(root.to_path_buf()), parts(rest));
        }
        if let Some(file) = library {
            return Self::new(Top::Library(file.library), file.names);
        }
        let shown = display_path(path, home_dir().as_deref());
        Self::new(Top::Disk, parts(Path::new(&shown)))
    }

    fn new(top: Top, names: Vec<String>) -> Self {
        Self { top, names }
    }

    pub fn crumbs(&self) -> Vec<Crumb> {
        let label = match &self.top {
            Top::Project(root) => Some(display_name(root)),
            Top::Library(library) => Some(library.label().to_owned()),
            Top::ExternalFiles => {
                Some(tr!("外部ファイル", "External files", "외부 파일").to_owned())
            }
            Top::Disk => None,
        };
        let mut path = match &self.top {
            Top::Project(root) => Some(root.clone()),
            Top::Library(_) | Top::ExternalFiles | Top::Disk => None,
        };
        let top = label.map(|label| Crumb {
            label: label.into(),
            in_project: path.clone(),
        });
        let names = self.names.iter().map(|name| {
            if let Some(path) = &mut path {
                path.push(name);
            }
            Crumb {
                label: name.clone().into(),
                in_project: path.clone(),
            }
        });
        top.into_iter().chain(names).collect()
    }
}

fn parts(path: &Path) -> Vec<String> {
    path.iter()
        .map(|name| name.to_string_lossy().into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use gpui_kit::TestAppContext;

    use super::{Breadcrumbs, Crumb};

    fn crumbs(cx: &mut TestAppContext, path: &str, root: Option<&str>) -> Vec<Crumb> {
        cx.read(|cx| Breadcrumbs::of(Path::new(path), root.map(Path::new), cx).crumbs())
    }

    fn labels(crumbs: &[Crumb]) -> Vec<&str> {
        crumbs.iter().map(|crumb| crumb.label.as_ref()).collect()
    }

    fn in_project(crumbs: &[Crumb]) -> Vec<Option<PathBuf>> {
        crumbs
            .iter()
            .map(|crumb| crumb.in_project.clone())
            .collect()
    }

    #[gpui_kit::test]
    fn a_project_file_is_listed_from_the_project_with_a_path_for_each_level(
        cx: &mut TestAppContext,
    ) {
        let crumbs = crumbs(cx, "/work/app/src/main.rs", Some("/work/app"));

        assert_eq!(labels(&crumbs), ["app", "src", "main.rs"]);
        assert_eq!(
            in_project(&crumbs),
            ["/work/app", "/work/app/src", "/work/app/src/main.rs"]
                .map(|path| Some(PathBuf::from(path)))
        );
    }

    #[gpui_kit::test]
    fn only_copies_made_by_language_servers_leave_the_project_that_contains_them(
        cx: &mut TestAppContext,
    ) {
        let root = Some("/Users/me");

        let stub = crumbs(
            cx,
            "/Users/me/.cache/ty/vendored/typeshed/0f3a/stdlib/os/path.pyi",
            root,
        );
        assert_eq!(labels(&stub), ["Python 標準ライブラリ", "os", "path.pyi"]);
        assert_eq!(in_project(&stub), [None, None, None]);

        let krate = crumbs(
            cx,
            "/Users/me/.cargo/registry/src/index.crates.io-abc/serde-1.0.0/lib.rs",
            root,
        );
        assert_eq!(
            labels(&krate),
            [
                "me",
                ".cargo",
                "registry",
                "src",
                "index.crates.io-abc",
                "serde-1.0.0",
                "lib.rs"
            ]
        );
    }

    #[gpui_kit::test]
    fn a_file_outside_the_project_is_listed_as_its_path(cx: &mut TestAppContext) {
        let crumbs = crumbs(cx, "/opt/data/a.txt", Some("/work/app"));

        assert_eq!(labels(&crumbs), ["/", "opt", "data", "a.txt"]);
        assert_eq!(in_project(&crumbs), [None, None, None, None]);
    }
}
