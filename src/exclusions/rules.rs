//! 最初から除外するディレクトリの表と、その判定。

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::Path;

/// 隣にあれば除外する目印。
enum Marker {
    Name(&'static str),
    /// この拡張子のファイル。
    Extension(&'static str),
}

use Marker::{Extension, Name};

const PACKAGE_JSON: &[Marker] = &[Name("package.json")];
const COMPOSER_OR_GO: &[Marker] = &[Name("composer.json"), Name("go.mod")];
const CARGO_OR_MAVEN: &[Marker] = &[Name("Cargo.toml"), Name("pom.xml")];
const GRADLE: &[Marker] = &[
    Name("build.gradle"),
    Name("build.gradle.kts"),
    Name("settings.gradle"),
    Name("settings.gradle.kts"),
];
const DOTNET: &[Marker] = &[
    Extension("csproj"),
    Extension("fsproj"),
    Extension("vbproj"),
];
const DART: &[Marker] = &[Name("pubspec.yaml")];
const MIX: &[Marker] = &[Name("mix.exs")];
const ZIG: &[Marker] = &[Name("build.zig")];

/// ディレクトリの名前と、隣にあれば除外する目印（どれか 1 つでよい）。
const BESIDE: &[(&str, &[Marker])] = &[
    ("node_modules", PACKAGE_JSON),
    (".next", PACKAGE_JSON),
    (".nuxt", PACKAGE_JSON),
    ("vendor", COMPOSER_OR_GO),
    ("target", CARGO_OR_MAVEN),
    ("build", GRADLE),
    (".gradle", GRADLE),
    (".build", &[Name("Package.swift")]),
    ("Pods", &[Name("Podfile")]),
    ("bin", DOTNET),
    ("obj", DOTNET),
    (".dart_tool", DART),
    ("build", DART),
    ("deps", MIX),
    ("_build", MIX),
    (".zig-cache", ZIG),
    ("zig-out", ZIG),
];

/// 目印がなくても除外する名前。
const ALWAYS: &str = "__pycache__";

/// 中にあれば、そのディレクトリを除外するファイル（Python の仮想環境と、`CMake` の出力先）。
const INSIDE: [&str; 2] = ["pyvenv.cfg", "CMakeCache.txt"];

/// `vendor` の隣にあれば、その中の [`BUNDLE`] を除外するファイル（Bundler の入れた gem）。
pub const GEMFILE: &str = "Gemfile";
const VENDOR: &str = "vendor";
const BUNDLE: &str = "bundle";

/// clangd が、プロジェクトの索引を置く `.cache/clangd`。`.cache` には、ほかのものも入る。
const CACHE: &str = ".cache";
const CLANGD: &str = "clangd";

/// 1 つのディレクトリの直下にある名前。
pub type Names = HashSet<OsString>;

/// `siblings` と並ぶディレクトリ `name` を除外するか。`parent` は並んでいるディレクトリの名前、
/// `gemfile_beside_parent` はその隣に [`GEMFILE`] があるか。
pub fn excludes(
    name: &OsStr,
    siblings: &Names,
    parent: Option<&OsStr>,
    gemfile_beside_parent: bool,
) -> bool {
    name == ALWAYS
        || (name == CLANGD && parent.is_some_and(|dir| dir == CACHE))
        || (name == BUNDLE && gemfile_beside_parent && parent.is_some_and(|dir| dir == VENDOR))
        || BESIDE
            .iter()
            .filter(|(dir, _)| name == *dir)
            .flat_map(|(_, markers)| *markers)
            .any(|marker| match marker {
                Name(marker) => siblings.contains(OsStr::new(marker)),
                Extension(extension) => siblings
                    .iter()
                    .any(|name| Path::new(name).extension() == Some(OsStr::new(extension))),
            })
}

/// 直下に `names` のあるディレクトリを、中身から除外するか。
pub fn excludes_by_contents(names: &Names) -> bool {
    INSIDE.iter().any(|name| names.contains(OsStr::new(name)))
}

/// `name` のファイルやディレクトリが増減すると、除外するディレクトリが変わりうるか。
pub fn is_relevant(name: &OsStr) -> bool {
    let is_marker = |marker: &Marker| match marker {
        Name(marker) => name == *marker,
        Extension(extension) => Path::new(name).extension() == Some(OsStr::new(extension)),
    };
    name == ALWAYS
        || name == CLANGD
        || name == GEMFILE
        || name == BUNDLE
        || INSIDE.iter().any(|inside| name == *inside)
        || BESIDE
            .iter()
            .any(|(dir, markers)| name == *dir || markers.iter().any(is_marker))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::{Names, excludes, excludes_by_contents, is_relevant};

    fn names(names: &[&str]) -> Names {
        names.iter().map(Into::into).collect()
    }

    #[test]
    fn a_directory_is_excluded_only_beside_one_of_its_markers() {
        for (dirs, markers) in [
            (
                &["node_modules", ".next", ".nuxt"][..],
                &["package.json"][..],
            ),
            (&["vendor"], &["composer.json", "go.mod"]),
            (&["target"], &["Cargo.toml", "pom.xml"]),
            (
                &["build", ".gradle"],
                &[
                    "build.gradle",
                    "build.gradle.kts",
                    "settings.gradle",
                    "settings.gradle.kts",
                ],
            ),
            (&[".build"], &["Package.swift"]),
            (&["Pods"], &["Podfile"]),
            (&["bin", "obj"], &["App.csproj", "a.fsproj", "b.vbproj"]),
            (&[".dart_tool", "build"], &["pubspec.yaml"]),
            (&["deps", "_build"], &["mix.exs"]),
            (&[".zig-cache", "zig-out"], &["build.zig"]),
        ] {
            for dir in dirs {
                let name = OsStr::new(dir);
                assert!(is_relevant(name), "{dir}");
                assert!(
                    !excludes(name, &names(&[dir, "README.md"]), None, false),
                    "{dir}"
                );
                for marker in markers {
                    assert!(is_relevant(OsStr::new(marker)), "{marker}");
                    assert!(
                        excludes(name, &names(&[dir, marker]), None, false),
                        "{dir} {marker}"
                    );
                }
            }
        }
        // ほかの目印では除外しない。
        assert!(!excludes(
            OsStr::new("target"),
            &names(&["package.json"]),
            None,
            false
        ));
        assert!(!excludes(
            OsStr::new("src"),
            &names(&["package.json"]),
            None,
            false
        ));
    }

    #[test]
    fn python_caches_need_no_marker() {
        assert!(excludes(
            OsStr::new("__pycache__"),
            &names(&[]),
            None,
            false
        ));
    }

    #[test]
    fn bundled_gems_are_excluded_only_in_a_vendor_beside_a_gemfile() {
        let bundle = OsStr::new("bundle");
        let vendor = Some(OsStr::new("vendor"));
        assert!(excludes(bundle, &names(&[]), vendor, true));
        assert!(!excludes(bundle, &names(&[]), vendor, false));
        assert!(!excludes(
            bundle,
            &names(&[]),
            Some(OsStr::new("src")),
            true
        ));
    }

    #[test]
    fn the_index_of_clangd_is_excluded_only_in_a_cache() {
        let clangd = OsStr::new("clangd");
        let excluded = |parent| excludes(clangd, &names(&[]), parent, false);
        assert!(excluded(Some(OsStr::new(".cache"))));
        assert!(!excluded(Some(OsStr::new("src"))));
        assert!(!excluded(None));
        assert!(is_relevant(clangd));
    }

    #[test]
    fn virtual_environments_and_cmake_outputs_are_known_by_what_is_inside() {
        assert!(excludes_by_contents(&names(&["bin", "pyvenv.cfg"])));
        assert!(excludes_by_contents(&names(&["CMakeCache.txt"])));
        assert!(!excludes_by_contents(&names(&["CMakeLists.txt"])));
    }

    #[test]
    fn ordinary_files_change_nothing() {
        for name in ["main.rs", "README.md", "src"] {
            assert!(!is_relevant(OsStr::new(name)), "{name}");
        }
    }
}
