//! Astro と Svelte のファイルを TypeScript のサーバーに読ませるための、設定の案内。
//!
//! TypeScript 7.1 以降の `tsc` は、`tsconfig.json` の `contentMappers` に書かれたプログラム（content
//! mapper）を起動して、`.astro` や `.svelte` を TypeScript に変換させる。公式のものは npm のパッケージで、
//! プロジェクトに入れて使う。足りないものがあれば案内するだけで、プロジェクトのファイルは書き換えない。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::{AppContext as _, ClipboardItem, Context, Task};
use serde_json::Value;

use super::servers::find_executable;
use super::{LanguageServers, RESTART_DELAY, ServerKind, runtime_notice};
use crate::file_types;
use crate::file_watcher::FileChanges;
use crate::localization::{tr, tr_format};
use crate::notifications::{Notice, NoticeAction};

/// content mapper で読む言語。
#[derive(Debug)]
struct Mapped {
    /// ハイライトの言語の名前（`languages::language_for`）。
    language: &'static str,
    /// 画面での名前。
    name: &'static str,
    extension: &'static str,
    /// 公式のパッケージ。
    package: &'static str,
    /// 公式のパッケージが、変換する拡張子を自分で宣言しているか。していれば、設定では省ける。
    declares_extension: bool,
    /// `tsconfig.json` に足す設定。
    setting: &'static str,
}

const ASTRO: Mapped = Mapped {
    language: "astro",
    name: "Astro",
    extension: ".astro",
    package: "@astrojs/ts-content-mapper",
    declares_extension: false,
    setting: r#""contentMappers": [{ "package": "@astrojs/ts-content-mapper", "extensions": [".astro"] }],"#,
};

const SVELTE: Mapped = Mapped {
    language: "svelte",
    name: "Svelte",
    extension: ".svelte",
    package: "@sveltejs/ts-content-mapper",
    declares_extension: true,
    setting: r#""contentMappers": [{ "package": "@sveltejs/ts-content-mapper" }],"#,
};

fn mapped(language: &str) -> Option<&'static Mapped> {
    [&ASTRO, &SVELTE]
        .into_iter()
        .find(|mapped| mapped.language == language)
}

/// `language` が、`tsc` が content mapper で読むものか。
pub fn is_mapped(language: &str) -> bool {
    mapped(language).is_some()
}

/// `extends` をたどる深さの上限。互いを指す設定で終わらなくなるのを防ぐ。
const EXTENDS_LIMIT: usize = 16;

/// ファイルを読むのに足りないもの。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Lack {
    /// `tsconfig.json` の設定。
    Setting { has_package: bool },
    /// 設定に書かれたパッケージ。
    Package(String),
    /// content mapper を動かす Node.js。
    Node,
}

/// 1 つのプロジェクトの、案内と確かめ直しの状態。
#[derive(Default)]
pub(super) struct MapperSetup {
    /// 案内したこと。同じことは、ウィンドウを開いている間に 1 度だけ案内する。
    reported: HashSet<(PathBuf, &'static str, Lack)>,
    /// 足りないもののあるファイルと、その言語。
    lacking: HashMap<PathBuf, &'static Mapped>,
    /// 変更が落ち着くのを待って、確かめ直している。
    check: Option<Task<()>>,
}

impl LanguageServers {
    /// 開いた `path` が content mapper で読むファイルなら、要るものが揃っているかを確かめ、
    /// 足りなければ案内する。
    pub(super) fn check_mapper_setup(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(mapped) = mapped(file_types::language_of(Some(&self.root), path, cx)) else {
            return;
        };
        let path = path.to_path_buf();
        let root = self.root.clone();
        let search_path = self.search_path(cx);
        cx.spawn(async move |this, cx| {
            let (path, dir, lack) = cx
                .background_spawn(async move {
                    let config = config_for(&path, &root);
                    let lack = lack(mapped, &path, config.as_deref(), &search_path);
                    let dir = config.and_then(|config| config.parent().map(Path::to_path_buf));
                    (path, dir.unwrap_or(root), lack)
                })
                .await;
            this.update(cx, |this, cx| {
                // 調べている間に閉じたか、信頼を取り消された。
                if !this.documents.iter().any(|document| document.path == path) {
                    return;
                }
                let Some(lack) = lack else {
                    if this.mappers.lacking.contains_key(&path) {
                        this.mappers_ready(&[mapped.language], cx);
                    }
                    return;
                };
                this.mappers.lacking.insert(path, mapped);
                let report = (dir, mapped.language, lack.clone());
                if this.mappers.reported.insert(report) {
                    cx.emit(notice(mapped, &lack));
                }
            })
            .ok();
        })
        .detach();
    }

    /// `changes` で、足りなかったものが揃ったかもしれなければ、落ち着いてから確かめ直す。
    pub(super) fn recheck_mapper_setup(&mut self, changes: &FileChanges, cx: &mut Context<Self>) {
        if self.mappers.lacking.is_empty() || !may_complete(changes) {
            return;
        }
        self.mappers.check = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESTART_DELAY).await;
            let Ok((lacking, search_path, root)) = this.update(cx, |this, cx| {
                let lacking = this.mappers.lacking.clone();
                (lacking, this.search_path(cx), this.root.clone())
            }) else {
                return;
            };
            let ready = cx
                .background_spawn(async move {
                    lacking
                        .into_iter()
                        .filter(|(path, mapped)| {
                            let config = config_for(path, &root);
                            lack(mapped, path, config.as_deref(), &search_path).is_none()
                        })
                        .map(|(_, mapped)| mapped.language)
                        .collect::<Vec<_>>()
                })
                .await;
            if !ready.is_empty() {
                this.update(cx, |this, cx| this.mappers_ready(&ready, cx))
                    .ok();
            }
        }));
    }

    /// 足りなかった `languages` を読むのに要るものが揃った。足りないまま動いていたサーバーは、後から
    /// 入ったパッケージに気づかないので、起動し直す。
    fn mappers_ready(&mut self, languages: &[&str], cx: &mut Context<Self>) {
        // 同じ言語の残りのファイルも、起動し直したサーバーが読む。まだ足りなければ、次に開いたときに
        // 分かる。
        self.mappers
            .lacking
            .retain(|_, lacking| !languages.contains(&lacking.language));
        self.restart(ServerKind::TypeScript, cx);
    }
}

/// `changes` で、設定かパッケージが足されたかもしれないか。
fn may_complete(changes: &FileChanges) -> bool {
    changes.needs_rescan()
        || changes.paths().iter().any(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
                || path.iter().any(|name| name == "node_modules")
        })
}

/// `file` に効く設定のファイル。`root` までさかのぼって探す。
fn config_for(file: &Path, root: &Path) -> Option<PathBuf> {
    file.ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
        .flat_map(|dir| ["tsconfig.json", "jsconfig.json"].map(|name| dir.join(name)))
        .find(|config| config.is_file())
}

/// 設定が `config` の `file` を読むのに足りないもの。ディスクを読むので、バックグラウンドで呼ぶ。
fn lack(
    mapped: &Mapped,
    file: &Path,
    config: Option<&Path>,
    search_path: &[PathBuf],
) -> Option<Lack> {
    let Some(found) = config.and_then(|config| mapper(mapped, config, EXTENDS_LIMIT)) else {
        return Some(Lack::Setting {
            has_package: is_installed(file.parent()?, mapped.package),
        });
    };
    if !is_installed(&found.dir, &found.package) {
        return Some(Lack::Package(found.package));
    }
    find_executable("node", search_path)
        .is_none()
        .then_some(Lack::Node)
}

/// ファイルを変換するパッケージ。
#[derive(Debug, PartialEq)]
struct Mapper {
    package: String,
    /// 書かれた設定のあるディレクトリ。パッケージは、ここから探される。
    dir: PathBuf,
}

/// `config` か、その `extends` の先に書かれた、`mapped` のファイルを変換するもの。
fn mapper(mapped: &Mapped, config: &Path, limit: usize) -> Option<Mapper> {
    let dir = config.parent()?;
    let settings = parse(&fs::read_to_string(config).ok()?)?;
    if let Some(mappers) = settings["contentMappers"].as_array() {
        // 書けば、`extends` の先のものは使われない。
        return mappers
            .iter()
            .filter_map(|mapper| Some((mapper["package"].as_str()?, &mapper["extensions"])))
            .find(|(package, extensions)| converts(mapped, dir, package, extensions))
            .map(|(package, _)| Mapper {
                package: package.to_owned(),
                dir: dir.to_path_buf(),
            });
    }
    let limit = limit.checked_sub(1)?;
    let extends = match &settings["extends"] {
        Value::String(name) => vec![name.as_str()],
        Value::Array(names) => names.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    // 後に書いたものが優先される。
    extends
        .into_iter()
        .rev()
        .filter_map(|name| extended(dir, name))
        .find_map(|config| mapper(mapped, &config, limit))
}

/// `dir` の設定に書かれた `package` が、`mapped` のファイルを変換するか。`extensions` は設定に書かれた
/// 拡張子で、省かれていれば、パッケージの宣言したものになる。
fn converts(mapped: &Mapped, dir: &Path, package: &str, extensions: &Value) -> bool {
    let has_extension = |extensions: &Value| {
        extensions
            .as_array()
            .is_some_and(|extensions| extensions.iter().any(|it| it == mapped.extension))
    };
    if !extensions.is_null() {
        return has_extension(extensions);
    }
    match installed_manifest(dir, package) {
        Some(manifest) => fs::read_to_string(manifest)
            .ok()
            .and_then(|text| parse(&text))
            .is_some_and(|manifest| {
                has_extension(&manifest["typescript"]["contentMapper"]["extensions"])
            }),
        // まだ入っていなければ、名前で決める。
        None => mapped.declares_extension && package == mapped.package,
    }
}

/// `dir` の設定の `extends` に書かれた `name` のファイル。
fn extended(dir: &Path, name: &str) -> Option<PathBuf> {
    let existing = |path: PathBuf| {
        let mut with_extension = path.clone().into_os_string();
        with_extension.push(".json");
        [
            path.clone(),
            with_extension.into(),
            path.join("tsconfig.json"),
        ]
        .into_iter()
        .find(|path| path.is_file())
    };
    if is_path(name) {
        return existing(dir.join(name));
    }
    dir.ancestors()
        .find_map(|dir| existing(dir.join("node_modules").join(name)))
        // pnpm は、パッケージの依存を、実体の隣に置く。
        .and_then(|path| path.canonicalize().ok())
}

/// `dir` から、パッケージ `name` が見つかるか。
fn is_installed(dir: &Path, name: &str) -> bool {
    if is_path(name) {
        return dir.join(name).exists();
    }
    installed_manifest(dir, name).is_some()
}

/// `dir` から見つかるパッケージ `name` の `package.json`。
fn installed_manifest(dir: &Path, name: &str) -> Option<PathBuf> {
    let manifest = |package: PathBuf| {
        let manifest = package.join("package.json");
        manifest.is_file().then_some(manifest)
    };
    if is_path(name) {
        return manifest(dir.join(name));
    }
    dir.ancestors()
        .find_map(|dir| manifest(dir.join("node_modules").join(name)))
}

/// パッケージの名前でなく、パスで書かれているか。
fn is_path(name: &str) -> bool {
    name.starts_with('.') || Path::new(name).is_absolute()
}

/// コメントと、最後の要素の後のカンマを書ける JSON を読む。
fn parse(text: &str) -> Option<Value> {
    let mut json = String::with_capacity(text.len());
    let mut rest = text.trim_start_matches('\u{feff}');
    while let Some(ch) = rest.chars().next() {
        let length = if ch == '"' {
            string_length(rest)
        } else if rest.starts_with("//") {
            rest = rest.find('\n').map_or("", |end| &rest[end..]);
            continue;
        } else if rest.starts_with("/*") {
            rest = rest.find("*/").map_or("", |end| &rest[end + 2..]);
            continue;
        } else {
            if matches!(ch, '}' | ']') {
                json.truncate(json.trim_end().trim_end_matches(',').len());
            }
            ch.len_utf8()
        };
        json.push_str(&rest[..length]);
        rest = &rest[length..];
    }
    serde_json::from_str(&json).ok()
}

/// `text` の初めにある文字列の、引用符を含む長さ。
fn string_length(text: &str) -> usize {
    let mut is_escaped = false;
    for (ix, ch) in text.char_indices().skip(1) {
        match ch {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => return ix + 1,
            _ => {}
        }
    }
    text.len()
}

fn notice(mapped: &Mapped, lack: &Lack) -> Notice {
    let Mapped {
        name,
        package: official,
        setting,
        ..
    } = *mapped;
    let title = tr_format!(
        "{name} の診断や補完などを使うには、設定が要ります",
        "{name} needs setup for problems, completion, and more",
        "{name}의 문제 진단과 자동 완성 등을 사용하려면 설정이 필요합니다"
    );
    let message = match lack {
        Lack::Node => return runtime_notice(name, "Node.js"),
        Lack::Package(package) => {
            return Notice::info(tr_format!(
                "tsconfig.json に書かれた {package} が見つかりません。\
                 プロジェクトの依存をインストールしてください",
                "{package}, which tsconfig.json refers to, was not found. \
                 Install the project's dependencies.",
                "tsconfig.json에 적힌 {package}을(를) 찾을 수 없습니다. \
                 프로젝트의 종속성을 설치하세요."
            ))
            .title(title);
        }
        Lack::Setting { has_package: true } => tr_format!(
            "tsconfig.json の一番外側に、次の設定を足してください: {setting}",
            "Add this setting at the top level of tsconfig.json: {setting}",
            "tsconfig.json의 최상위에 다음 설정을 추가하세요: {setting}"
        ),
        Lack::Setting { has_package: false } => tr_format!(
            "{official} をプロジェクトに入れ（npm install -D {official} など）、\
             tsconfig.json の一番外側に、次の設定を足してください: {setting}",
            "Install {official} in the project (for example, npm install -D {official}), \
             then add this setting at the top level of tsconfig.json: {setting}",
            "프로젝트에 {official}을(를) 설치하고(예: npm install -D {official}), \
             tsconfig.json의 최상위에 다음 설정을 추가하세요: {setting}"
        ),
    };
    Notice::info(message).title(title).action(NoticeAction::new(
        tr!("設定をコピー", "Copy setting", "설정 복사"),
        move |cx| cx.write_to_clipboard(ClipboardItem::new_string(setting.to_owned())),
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};

    use serde_json::json;

    use super::{ASTRO, Lack, Mapped, SVELTE, config_for, is_mapped, lack, may_complete, parse};
    use crate::file_watcher::FileChanges;

    const PACKAGE: &str = ASTRO.package;

    /// `.astro` を変換するものに `package` を書いた設定。
    fn mapping(package: &str) -> String {
        json!({"contentMappers": [{"package": package, "extensions": [".astro"]}]}).to_string()
    }

    /// ディレクトリと、その中の `project` をルートにしたプロジェクト。
    struct Project {
        /// 消えないよう持っておく。
        _dir: tempfile::TempDir,
        base: PathBuf,
        root: PathBuf,
    }

    impl Project {
        /// `node` のあるプロジェクト。
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let base = dir.path().canonicalize().unwrap();
            let root = base.join("project");
            let project = Self {
                _dir: dir,
                base,
                root,
            };
            project.write("../bin/node", "#!/bin/sh\n");
            fs::set_permissions(
                project.base.join("bin/node"),
                fs::Permissions::from_mode(0o755),
            )
            .unwrap();
            project
        }

        fn write(&self, name: &str, text: &str) {
            fs::create_dir_all(&self.root).unwrap();
            let path = self.root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        /// `dir` の `node_modules` にパッケージ `name` を置く。
        fn install(&self, dir: &str, name: &str) {
            self.write(&format!("{dir}node_modules/{name}/package.json"), "{}");
        }

        /// `.astro` の `file` を読むのに足りないもの。
        fn lack(&self, file: &str) -> Option<Lack> {
            self.lack_of(&ASTRO, file)
        }

        fn lack_of(&self, mapped: &Mapped, file: &str) -> Option<Lack> {
            let file = self.root.join(file);
            let config = config_for(&file, &self.root);
            lack(mapped, &file, config.as_deref(), &[self.base.join("bin")])
        }

        /// `dir` の `node_modules` に、拡張子 `extensions` を宣言するパッケージ `name` を置く。
        fn install_declaring(&self, dir: &str, name: &str, extensions: &[&str]) {
            let manifest = json!({"typescript": {"contentMapper": {"extensions": extensions}}});
            self.write(
                &format!("{dir}node_modules/{name}/package.json"),
                &manifest.to_string(),
            );
        }
    }

    fn missing(package: &str) -> Lack {
        Lack::Package(package.to_owned())
    }

    const NO_SETTING: Option<Lack> = Some(Lack::Setting { has_package: false });

    #[test]
    fn without_the_setting_whether_the_package_is_installed_is_told() {
        let project = Project::new();
        assert_eq!(project.lack("src/a.astro"), NO_SETTING);
        project.write("tsconfig.json", r#"{"compilerOptions": {}}"#);
        assert_eq!(project.lack("src/a.astro"), NO_SETTING);

        project.install("", PACKAGE);
        assert_eq!(
            project.lack("src/a.astro"),
            Some(Lack::Setting { has_package: true })
        );
    }

    #[test]
    fn a_mapper_of_other_extensions_is_not_the_setting() {
        let project = Project::new();
        project.write(
            "tsconfig.json",
            r#"{"contentMappers": [{"package": "vue-mapper", "extensions": [".vue"]}]}"#,
        );
        assert_eq!(project.lack("a.astro"), NO_SETTING);
    }

    #[test]
    fn the_package_of_the_setting_and_then_nodejs_are_required() {
        let project = Project::new();
        project.write("tsconfig.json", &mapping(PACKAGE));
        assert_eq!(project.lack("src/a.astro"), Some(missing(PACKAGE)));

        project.install("", PACKAGE);
        assert_eq!(project.lack("src/a.astro"), None);

        fs::remove_file(project.base.join("bin/node")).unwrap();
        assert_eq!(project.lack("src/a.astro"), Some(Lack::Node));
    }

    #[test]
    fn a_mapper_written_as_a_path_is_looked_for_from_the_setting() {
        let project = Project::new();
        project.write("tsconfig.json", &mapping("./tools/mapper"));
        assert_eq!(project.lack("src/a.astro"), Some(missing("./tools/mapper")));

        project.write("tools/mapper/package.json", "{}");
        assert_eq!(project.lack("src/a.astro"), None);
    }

    #[test]
    fn the_nearest_setting_file_is_used_and_tsconfig_comes_before_jsconfig() {
        let project = Project::new();
        project.write("tsconfig.json", &mapping("outer"));
        project.write("app/jsconfig.json", &mapping("inner-js"));
        assert_eq!(project.lack("app/src/a.astro"), Some(missing("inner-js")));
        assert_eq!(project.lack("other/a.astro"), Some(missing("outer")));

        project.write("app/tsconfig.json", &mapping("inner-ts"));
        assert_eq!(project.lack("app/src/a.astro"), Some(missing("inner-ts")));
    }

    #[test]
    fn a_setting_outside_the_project_is_not_read() {
        let project = Project::new();
        project.write("../tsconfig.json", &mapping("outside"));
        assert_eq!(project.lack("a.astro"), NO_SETTING);
    }

    #[test]
    fn a_relative_extends_is_followed_with_or_without_the_json_extension() {
        for extends in ["./config/base.json", "./config/base", "./config"] {
            let project = Project::new();
            project.write(
                "app/tsconfig.json",
                &format!(r#"{{"extends": ".{extends}"}}"#),
            );
            let name = if extends == "./config" {
                "config/tsconfig.json"
            } else {
                "config/base.json"
            };
            project.write(name, &mapping("from-base"));
            assert_eq!(
                project.lack("app/a.astro"),
                Some(missing("from-base")),
                "{extends}"
            );
        }
    }

    #[test]
    fn a_package_of_extends_is_followed_and_its_mapper_is_looked_for_from_there() {
        let project = Project::new();
        project.write(
            "app/tsconfig.json",
            r#"{"extends": "astro/tsconfigs/strict"}"#,
        );
        project.write(
            "node_modules/astro/tsconfigs/strict.json",
            &mapping("mapper-of-astro"),
        );
        assert_eq!(
            project.lack("app/a.astro"),
            Some(missing("mapper-of-astro"))
        );

        // 設定を書いたパッケージの依存は、そこから見つかる。
        project.install("node_modules/astro/", "mapper-of-astro");
        assert_eq!(project.lack("app/a.astro"), None);
    }

    #[test]
    fn the_later_of_several_extends_comes_first() {
        let project = Project::new();
        project.write(
            "tsconfig.json",
            r#"{"extends": ["./first.json", "./second.json"]}"#,
        );
        project.write("first.json", &mapping("first"));
        project.write("second.json", "{}");
        assert_eq!(project.lack("a.astro"), Some(missing("first")));

        project.write("second.json", &mapping("second"));
        assert_eq!(project.lack("a.astro"), Some(missing("second")));
    }

    #[test]
    fn extends_is_not_read_when_the_setting_has_its_own_content_mappers() {
        for own in [
            "[]",
            r#"[{"package": "vue-mapper", "extensions": [".vue"]}]"#,
        ] {
            let project = Project::new();
            project.write(
                "tsconfig.json",
                &format!(r#"{{"extends": "./base.json", "contentMappers": {own}}}"#),
            );
            project.write("base.json", &mapping("from-base"));
            assert_eq!(project.lack("a.astro"), NO_SETTING, "{own}");
        }
    }

    #[test]
    fn settings_that_extend_each_other_come_to_an_end() {
        let project = Project::new();
        project.write(
            "tsconfig.json",
            r#"{"extends": ["./base.json", "./tsconfig.json"]}"#,
        );
        project.write("base.json", r#"{"extends": "./tsconfig.json"}"#);
        // たどる先が枝分かれしないもの。
        project.write("app/tsconfig.json", r#"{"extends": "./tsconfig.json"}"#);
        assert_eq!(project.lack("app/a.astro"), NO_SETTING);
        project.write("tsconfig.json", r#"{"extends": "./base.json"}"#);
        assert_eq!(project.lack("a.astro"), NO_SETTING);
    }

    #[test]
    fn comments_and_trailing_commas_are_read() {
        let text = "\u{feff}// 設定\n{\n  /* 複数行の\n     コメント */\n  \"a\": [1, 2, // 最後\n  ],\n  \
                    \"b\": {\"c\": true, /* 後ろ */ },\n}\n";
        assert_eq!(parse(text), Some(json!({"a": [1, 2], "b": {"c": true}})));
    }

    #[test]
    fn comment_marks_and_commas_inside_strings_are_kept() {
        let text = r#"{"url": "https://example.com/*a*/", "b": ",]", "c": "\"//", "d": ["x,",]}"#;
        assert_eq!(
            parse(text),
            Some(json!({
                "url": "https://example.com/*a*/",
                "b": ",]",
                "c": "\"//",
                "d": ["x,"]
            }))
        );
    }

    #[test]
    fn broken_json_is_not_read() {
        for text in ["{", "{\"a\": \"", "{\"a\" 1}", "/* 閉じない"] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn only_json_and_node_modules_can_complete_the_setup() {
        let changes = |path: &str| FileChanges::of([Path::new("/p").join(path)]);
        for path in [
            "tsconfig.json",
            "config/base.json",
            "node_modules/@astrojs/ts-content-mapper",
        ] {
            assert!(may_complete(&changes(path)), "{path}");
        }
        for path in ["src/a.astro", "src/main.ts", "node_modules.md"] {
            assert!(!may_complete(&changes(path)), "{path}");
        }
        let many = FileChanges::of((0..2_100).map(|n| PathBuf::from(format!("/p/dist/{n}.js"))));
        assert!(may_complete(&many));
    }

    /// 公式の Svelte の書き方で、`extensions` を省いて `package` を書いた設定。
    fn declared(package: &str) -> String {
        json!({"contentMappers": [{"package": package}]}).to_string()
    }

    #[test]
    fn only_astro_and_svelte_are_read_through_content_mappers() {
        for language in ["astro", "svelte"] {
            assert!(is_mapped(language), "{language}");
        }
        for language in ["vue", "html", "typescript", "tsx", "text", ""] {
            assert!(!is_mapped(language), "{language}");
        }
    }

    #[test]
    fn without_the_setting_whether_the_svelte_package_is_installed_is_told() {
        let project = Project::new();
        assert_eq!(project.lack_of(&SVELTE, "a.svelte"), NO_SETTING);
        // ほかの言語のパッケージは数えない。
        project.install("", PACKAGE);
        assert_eq!(project.lack_of(&SVELTE, "a.svelte"), NO_SETTING);

        project.install_declaring("", SVELTE.package, &[".svelte"]);
        assert_eq!(
            project.lack_of(&SVELTE, "a.svelte"),
            Some(Lack::Setting { has_package: true })
        );
    }

    #[test]
    fn the_official_svelte_package_without_extensions_is_the_setting() {
        let project = Project::new();
        project.write("tsconfig.json", &declared(SVELTE.package));
        // まだ入っていなければ、名前で決める。
        assert_eq!(
            project.lack_of(&SVELTE, "a.svelte"),
            Some(missing(SVELTE.package))
        );

        project.install_declaring("", SVELTE.package, &[".svelte"]);
        assert_eq!(project.lack_of(&SVELTE, "a.svelte"), None);
    }

    #[test]
    fn an_installed_package_without_extensions_converts_what_it_declares() {
        // 入っていれば、名前が公式でなくても、公式でも、宣言で決まる。
        for (package, extensions, expected) in [
            ("my-mapper", &[".svelte"][..], None),
            ("my-mapper", &[".vue"][..], NO_SETTING),
            (
                SVELTE.package,
                &[".vue"][..],
                Some(Lack::Setting { has_package: true }),
            ),
        ] {
            let project = Project::new();
            project.write("tsconfig.json", &declared(package));
            project.install_declaring("", package, extensions);
            assert_eq!(
                project.lack_of(&SVELTE, "a.svelte"),
                expected,
                "{package} {extensions:?}"
            );
        }
    }

    #[test]
    fn an_unofficial_package_without_extensions_that_is_not_installed_is_not_guessed() {
        let project = Project::new();
        project.write("tsconfig.json", &declared("my-mapper"));
        assert_eq!(project.lack_of(&SVELTE, "a.svelte"), NO_SETTING);
    }

    #[test]
    fn the_extensions_of_the_setting_come_before_those_of_the_package() {
        let project = Project::new();
        project.install_declaring("", SVELTE.package, &[".svelte"]);
        project.write(
            "tsconfig.json",
            &json!({"contentMappers": [{"package": SVELTE.package, "extensions": [".vue"]}]})
                .to_string(),
        );
        assert_eq!(
            project.lack_of(&SVELTE, "a.svelte"),
            Some(Lack::Setting { has_package: true })
        );
    }

    #[test]
    fn a_mapper_path_without_extensions_converts_what_its_package_declares() {
        let project = Project::new();
        project.write("tsconfig.json", &declared("./tools/mapper"));
        project.write(
            "tools/mapper/package.json",
            r#"{"typescript": {"contentMapper": {"extensions": [".svelte"]}}}"#,
        );
        assert_eq!(project.lack_of(&SVELTE, "a.svelte"), None);
        assert_eq!(project.lack("a.astro"), NO_SETTING);
    }

    #[test]
    fn a_svelte_mapper_of_extends_is_read_from_the_package_seen_from_there() {
        let project = Project::new();
        project.write("app/tsconfig.json", r#"{"extends": "../config/base.json"}"#);
        project.write("config/base.json", &declared("my-mapper"));
        project.install_declaring("config/", "my-mapper", &[".svelte"]);
        assert_eq!(project.lack_of(&SVELTE, "app/a.svelte"), None);
    }

    #[test]
    fn the_official_astro_setting_needs_its_extensions() {
        // Astro の公式のパッケージは、拡張子を宣言していない。
        let project = Project::new();
        project.write("tsconfig.json", &declared(PACKAGE));
        project.install("", PACKAGE);
        assert_eq!(
            project.lack("a.astro"),
            Some(Lack::Setting { has_package: true })
        );
    }

    #[test]
    fn the_official_astro_package_without_extensions_is_not_the_setting_before_it_is_installed() {
        // 入れても設定が足りないままなので、入れる前から、設定の書き方を案内する。
        let project = Project::new();
        project.write("tsconfig.json", &declared(PACKAGE));
        assert_eq!(project.lack("a.astro"), NO_SETTING);
    }

    #[test]
    fn each_language_gets_its_own_mapper_from_one_setting() {
        let astro = json!({"package": PACKAGE, "extensions": [".astro"]});
        let svelte = json!({"package": SVELTE.package});
        for mappers in [[&astro, &svelte], [&svelte, &astro]] {
            let project = Project::new();
            project.write(
                "tsconfig.json",
                &json!({"contentMappers": mappers}).to_string(),
            );
            assert_eq!(project.lack("a.astro"), Some(missing(PACKAGE)));
            assert_eq!(
                project.lack_of(&SVELTE, "a.svelte"),
                Some(missing(SVELTE.package))
            );

            project.install("", PACKAGE);
            project.install_declaring("", SVELTE.package, &[".svelte"]);
            assert_eq!(project.lack("a.astro"), None, "{mappers:?}");
            assert_eq!(project.lack_of(&SVELTE, "a.svelte"), None, "{mappers:?}");
        }
    }
}
