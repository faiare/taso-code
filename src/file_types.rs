//! エディタで選べるファイルの種類と、利用者がファイルごとに選んだ種類。
//!
//! 種類は、ハイライトの言語の名前（[`languages::language_for`]）で表す。選んだものは、
//! プロジェクトごとに（単体のファイルのウィンドウでは [`NO_PROJECT`] に）覚える。

use std::path::{Path, PathBuf};

use gpui_kit::App;

use crate::file_ops::rebase;
use crate::languages;
use crate::localization::tr;
use crate::project_states::{ProjectState, ProjectStateStore};

/// アプリ全体で 1 つの、プロジェクトごとの利用者の選んだ種類。
pub type FileTypeStore = ProjectStateStore<ChosenFileTypes>;

/// プロジェクトのない、単体のファイルのウィンドウで選んだ種類を覚えるところ。
const NO_PROJECT: &str = "/";

/// 1 つのプロジェクトで覚えるファイルの数。
///
/// アプリの外で消えたファイルは、ブランチの切り替えで戻ることがあるので忘れない。その代わりに、
/// 古いものから捨てる。
const LIMIT: usize = 200;

/// 選べる種類の、言語の名前・画面での名前・検索で探せるほかの名前。
const FILE_TYPES: [(&str, &str, &[&str]); 44] = [
    ("dotenv", ".env", &["dotenv"]),
    ("gitattributes", ".gitattributes", &["codeowners"]),
    ("gitignore", ".gitignore", &["dockerignore"]),
    ("astro", "Astro", &[]),
    ("blade", "Blade", &["php", "laravel"]),
    ("c", "C", &["h", "header"]),
    ("csharp", "C#", &["cs", "csharp"]),
    ("cpp", "C++", &["cpp", "cc", "hpp"]),
    ("cmake", "CMake", &[]),
    ("css", "CSS / SCSS / Less", &[]),
    ("dart", "Dart", &["flutter"]),
    ("diff", "Diff", &["patch"]),
    ("containerfile", "Dockerfile", &["containerfile"]),
    ("ejs", "EJS", &["javascript"]),
    ("erb", "ERB", &["ruby", "rails"]),
    ("go", "Go", &["golang"]),
    ("graphql", "GraphQL", &["gql"]),
    ("hcl", "HCL / Terraform", &["tf"]),
    ("html", "HTML", &["htm"]),
    ("ini", "INI", &["cfg", "conf"]),
    ("java", "Java", &[]),
    ("javascript", "JavaScript", &["js", "jsx"]),
    ("json", "JSON", &["jsonc"]),
    ("kotlin", "Kotlin", &["kt", "kts"]),
    ("lua", "Lua", &[]),
    ("make", "Makefile", &["mk"]),
    ("markdown", "Markdown", &["md"]),
    ("nginx", "nginx", &["conf"]),
    ("php", "PHP", &[]),
    ("properties", "Properties", &["conf"]),
    ("proto", "Protocol Buffers", &["protobuf"]),
    ("python", "Python", &["py"]),
    ("ruby", "Ruby", &["rb", "rails"]),
    ("rust", "Rust", &["rs"]),
    ("bash", "Shell", &["bash", "sh", "zsh"]),
    ("sql", "SQL", &["mysql", "postgresql", "sqlite"]),
    ("svelte", "Svelte", &[]),
    ("swift", "Swift", &["swiftinterface"]),
    ("toml", "TOML", &[]),
    ("tsx", "TSX", &["typescript", "react"]),
    ("typescript", "TypeScript", &["ts"]),
    ("vue", "Vue", &[]),
    ("xml", "XML", &["svg", "plist"]),
    ("yaml", "YAML", &["yml"]),
];

/// 一覧から選べる種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileType {
    pub language: &'static str,
    pub name: &'static str,
    /// 名前のほかに、検索で探せる語。
    pub keywords: &'static [&'static str],
}

/// 選べる種類。画面に並べる順。
pub fn all() -> impl Iterator<Item = FileType> {
    let plain = FileType {
        language: languages::PLAIN_TEXT,
        name: tr!("プレーンテキスト", "Plain text", "일반 텍스트"),
        keywords: &["text", "txt"],
    };
    let others = FILE_TYPES
        .iter()
        .map(|(language, name, keywords)| FileType {
            language,
            name,
            keywords,
        });
    std::iter::once(plain).chain(others)
}

/// `language` の、画面での名前。
pub fn name(language: &'static str) -> &'static str {
    all()
        .find(|file_type| file_type.language == language)
        .map_or(language, |file_type| file_type.name)
}

/// 利用者が種類を選んだファイルのパスと、その種類。新しく選んだ順。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChosenFileTypes(Vec<(PathBuf, &'static str)>);

impl ChosenFileTypes {
    fn get(&self, path: &Path) -> Option<&'static str> {
        self.0
            .iter()
            .find(|(chosen, _)| chosen == path)
            .map(|(_, language)| *language)
    }

    /// `path` の種類を `language` にする。自動の判定と同じなら、覚えない。
    fn choose(&mut self, path: &Path, language: &'static str) {
        self.0.retain(|(chosen, _)| chosen != path);
        if language != languages::language_for(path) {
            self.0.insert(0, (path.to_path_buf(), language));
            self.0.truncate(LIMIT);
        }
    }

    /// `from` が `to` に移った。移した先に前からあった記録は、上書きされたファイルのもの。
    fn renamed(&mut self, from: &Path, to: &Path) {
        let (moved, mut kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.0)
            .into_iter()
            .partition(|(path, _)| path.starts_with(from));
        if !moved.is_empty() {
            kept.retain(|(path, _)| !path.starts_with(to));
        }
        self.0 = moved
            .into_iter()
            .filter_map(|(path, language)| Some((rebase(&path, from, to)?, language)))
            // 新しい名前から自動で決まるようになったら、もう要らない。
            .filter(|(path, language)| *language != languages::language_for(path))
            .chain(kept)
            .collect();
    }
}

/// 欄は 1 つで、パスと種類の組の並びを JSON で書く（JSON はタブ・改行をエスケープする）。
impl ProjectState for ChosenFileTypes {
    const FILE_NAME: &'static str = "file-types";
    const WHAT: &'static str = "ファイルの種類";
    const FIELDS: usize = 1;

    fn serialize(&self) -> String {
        // UTF-8 でないパスは JSON に書けない。
        let printable: Vec<(&str, &str)> = self
            .0
            .iter()
            .filter_map(|(path, language)| Some((path.to_str()?, *language)))
            .collect();
        serde_json::to_string(&printable).unwrap_or_default()
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        let saved: Vec<(PathBuf, String)> = serde_json::from_str(fields.first()?).ok()?;
        let chosen = saved
            .into_iter()
            // ほかの版のアプリが書いた、知らない種類は使わない。
            .filter_map(|(path, saved)| {
                let known = all().find(|file_type| file_type.language == saved)?;
                Some((path, known.language))
            })
            .take(LIMIT);
        Some(Self(chosen.collect()))
    }
}

/// `root` のプロジェクト（単体のファイルのウィンドウなら `None`）での、`path` の種類。
/// 利用者が選んでいなければ、名前から決める。
pub fn language_of(root: Option<&Path>, path: &Path, cx: &App) -> &'static str {
    chosen(root, cx)
        .and_then(|chosen| chosen.get(path))
        .unwrap_or_else(|| languages::language_for(path))
}

/// `path` の種類を `language` にする。`None` なら、自動の判定に戻す。
pub fn choose(root: Option<&Path>, path: &Path, language: Option<&'static str>, cx: &mut App) {
    let language = language.unwrap_or_else(|| languages::language_for(path));
    change(root, cx, |chosen| chosen.choose(path, language));
}

/// アプリの中で、`from` を `to` に移した。
pub fn renamed(root: Option<&Path>, from: &Path, to: &Path, cx: &mut App) {
    change(root, cx, |chosen| chosen.renamed(from, to));
}

/// `gone` に当たるファイルを、アプリの中で消した。
pub fn forget(root: Option<&Path>, gone: impl Fn(&Path) -> bool, cx: &mut App) {
    change(root, cx, |chosen| chosen.0.retain(|(path, _)| !gone(path)));
}

fn key(root: Option<&Path>) -> &Path {
    root.unwrap_or(Path::new(NO_PROJECT))
}

fn chosen<'a>(root: Option<&Path>, cx: &'a App) -> Option<&'a ChosenFileTypes> {
    // 部品だけを動かすときは、覚える仕組みを用意していない。
    cx.has_global::<FileTypeStore>()
        .then(|| FileTypeStore::get(key(root), cx))
        .flatten()
}

fn change(root: Option<&Path>, cx: &mut App, change: impl FnOnce(&mut ChosenFileTypes)) {
    if !cx.has_global::<FileTypeStore>() {
        return;
    }
    let before = chosen(root, cx).cloned().unwrap_or_default();
    let mut after = before.clone();
    change(&mut after);
    if after != before {
        FileTypeStore::record(key(root).to_path_buf(), after, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};

    use super::{ChosenFileTypes, LIMIT, all, name};
    use crate::project_states::ProjectState as _;

    fn chosen(entries: &[(&str, &'static str)]) -> ChosenFileTypes {
        ChosenFileTypes(
            entries
                .iter()
                .map(|(path, language)| (PathBuf::from(path), *language))
                .collect(),
        )
    }

    #[test]
    fn every_type_is_listed_once() {
        let languages: HashSet<_> = all().map(|file_type| file_type.language).collect();
        let names: HashSet<_> = all().map(|file_type| file_type.name).collect();
        assert_eq!(languages.len(), all().count());
        assert_eq!(names.len(), all().count());
        assert_eq!(name("containerfile"), "Dockerfile");
        assert_eq!(name("text"), "プレーンテキスト");
    }

    #[test]
    fn choosing_the_automatic_type_forgets_the_choice() {
        let path = Path::new("/p/notes.txt");
        let mut types = ChosenFileTypes::default();
        types.choose(path, "markdown");
        assert_eq!(types.get(path), Some("markdown"));
        types.choose(path, "yaml");
        assert_eq!(types, chosen(&[("/p/notes.txt", "yaml")]));
        types.choose(path, "text");
        assert_eq!(types, ChosenFileTypes::default());
    }

    #[test]
    fn choices_follow_moved_files() {
        let mut types = chosen(&[
            ("/p/dir/a", "json"),
            ("/p/dir/b", "yaml"),
            ("/p/new/a", "rust"),
            ("/p/directory", "toml"),
        ]);
        types.renamed(Path::new("/p/dir"), Path::new("/p/new"));
        assert_eq!(
            types,
            chosen(&[
                ("/p/new/a", "json"),
                ("/p/new/b", "yaml"),
                ("/p/directory", "toml"),
            ])
        );
        // 新しい名前から自動で決まるものは、覚えておかない。
        types.renamed(Path::new("/p/new/a"), Path::new("/p/a.json"));
        assert_eq!(types.get(Path::new("/p/a.json")), None);
    }

    #[test]
    fn moving_an_unrelated_file_changes_nothing() {
        let mut types = chosen(&[("/p/a", "json"), ("/p/b", "yaml")]);
        let before = types.clone();
        types.renamed(Path::new("/p/c"), Path::new("/p/d"));
        assert_eq!(types, before);
    }

    #[test]
    fn only_the_newest_choices_are_kept() {
        let mut types = ChosenFileTypes::default();
        for ix in 0..=LIMIT {
            types.choose(Path::new(&format!("/p/{ix}")), "json");
        }
        assert_eq!(types.0.len(), LIMIT);
        assert_eq!(types.get(Path::new("/p/0")), None);
        assert_eq!(types.get(Path::new(&format!("/p/{LIMIT}"))), Some("json"));
    }

    #[test]
    fn saved_choices_are_read_back_without_unknown_types() {
        let types = chosen(&[("/p/a\tb", "json"), ("/p/c", "containerfile")]);
        let saved = types.serialize();
        assert!(!saved.contains(['\t', '\n']));
        assert_eq!(ChosenFileTypes::parse(&[&saved]), Some(types));
        assert_eq!(
            ChosenFileTypes::parse(&[r#"[["/p/a","cobol"],["/p/b","json"]]"#]),
            Some(chosen(&[("/p/b", "json")]))
        );
        assert_eq!(ChosenFileTypes::parse(&["broken"]), None);
    }
}
