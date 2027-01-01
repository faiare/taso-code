//! 本物の言語サーバーを通すテスト。サーバーの版を上げるときに、診断と補完が出るかを確かめる。
//!
//! ダウンロードするものはネットワークから入れる（npm のパッケージには Node.js が要る）。
//! gopls・clangd・sourcekit-lsp・Dart の SDK・ruby-lsp と `shellcheck` は、`PATH` か開発ツールにあるものを使う。
//! `cargo test real_servers -- --ignored` で実行する。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gpui_kit::component::input::EditorState;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Task, TestAppContext};
use lsp_types::{CompletionContext, CompletionResponse, CompletionTriggerKind};

use super::multi_server_tests::{Fixture, Seen, Session, diagnostics, preparing};
use super::tests::{OnlyServers, open_window, wait_until};
use super::{Goto, LanguageServers, Package, ServerKind, servers};
use crate::file_ops::run_all;

/// 開くファイルと、出るはずのもの。
struct Case<'a> {
    /// プロジェクトに置くファイル。最後のものを開く。
    files: &'a [(&'a str, &'a str)],
    /// ダウンロードするもの。利用者のものを使うなら、空。
    packages: &'a [Package],
    /// 出るはずの診断の行と、文の一部。
    diagnostic: (u32, &'static str),
    /// 補完する位置の前の文字列（最初に見つかる所）と、出るはずの候補の名前の始まり。
    completion: (&'static str, &'static str),
}

/// `package` のダウンロードを尋ねているか。
fn offers(seen: &Seen, package: Package) -> bool {
    matches!(seen, Seen::Offer(packages) if packages.contains(&package))
}

async fn check(cx: &mut TestAppContext, case: Case<'_>) {
    let fixture = Fixture::empty();
    for (name, text) in case.files {
        let path = fixture.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    cx.update(|cx| {
        session.servers.update(cx, |servers, _| {
            servers.base_search_path = servers::search_path(
                std::env::var_os("PATH").as_deref(),
                crate::app_data::home_dir().as_deref(),
            );
        });
    });
    let (name, text) = case.files.last().unwrap();
    let editor = session.open(cx, window, &fixture.root.join(name), text);
    wait_until(cx, |_| {
        case.packages
            .iter()
            .all(|package| session.count(|seen| offers(seen, *package)) == 1)
    });
    for package in case.packages {
        cx.update(|cx| {
            session
                .servers
                .update(cx, |servers, cx| servers.download(*package, cx));
        });
    }
    let (row, message) = case.diagnostic;
    wait_until(cx, |cx| {
        diagnostics(cx, &editor)
            .iter()
            .any(|(at, text)| *at == row && text.contains(message))
    });

    let (before, label) = case.completion;
    let offset = text.find(before).unwrap() + before.len();
    let mut labels = Vec::new();
    for _ in 0..20 {
        let task = cx
            .update_window(window, |_, window, cx| {
                let editor = editor.read(cx);
                let text = editor.text().clone();
                let provider = editor.lsp().completion_provider.clone().unwrap();
                let context = CompletionContext {
                    trigger_kind: CompletionTriggerKind::INVOKED,
                    trigger_character: None,
                };
                provider.completions(&text, offset, context, window, cx)
            })
            .unwrap();
        if let Ok(CompletionResponse::Array(items)) = task.await {
            labels = items.into_iter().map(|item| item.label).collect();
        }
        if labels.iter().any(|it| it.trim_start().starts_with(label)) {
            break;
        }
        // スキーマの取得や、読み込みの途中。
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    assert!(
        labels.iter().any(|it| it.trim_start().starts_with(label)),
        "{labels:?}"
    );
    let notices = session.count(|seen| matches!(seen, Seen::Notice(_)));
    assert_eq!(notices, 0, "{:?}", session.shown.borrow());
}

#[gpui_kit::test]
#[ignore = "ネットワークを使う"]
async fn yaml_is_checked_against_its_schema(cx: &mut TestAppContext) {
    let workflow = "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    stepz: []\n    \n";
    check(
        cx,
        Case {
            files: &[(".github/workflows/ci.yml", workflow)],
            packages: &[Package::YamlServer],
            diagnostic: (4, "stepz"),
            completion: ("stepz: []\n    ", "steps"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "ネットワークを使う"]
async fn dockerfiles_are_checked(cx: &mut TestAppContext) {
    check(
        cx,
        Case {
            files: &[("Dockerfile", "FROM alpine:3.20\nRUNN echo hi\nCOP\n")],
            packages: &[Package::DockerfileServer],
            diagnostic: (1, "RUNN"),
            completion: ("\nCOP", "COPY"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "ネットワークと ShellCheck を使う"]
async fn shell_scripts_are_checked(cx: &mut TestAppContext) {
    let script = "#!/bin/bash\ngreet() {\n  echo $1\n}\ngre\n";
    check(
        cx,
        Case {
            files: &[("a.sh", script)],
            packages: &[Package::BashTasoLsp],
            diagnostic: (2, "Double quote"),
            completion: ("\ngre", "greet"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "ネットワークを使う"]
async fn lua_is_checked(cx: &mut TestAppContext) {
    let source =
        "local function add(a, b)\n  return a + b\nend\n\nmissing_function(add(1, 2))\nad\n";
    check(
        cx,
        Case {
            files: &[("a.lua", source)],
            packages: &[Package::EmmyLua],
            diagnostic: (4, "undefined"),
            completion: ("\nad", "add"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "ネットワークを使う"]
async fn proto_is_checked(cx: &mut TestAppContext) {
    // 最後の行が、構文の誤り。
    let source = "syntax = \"proto3\";\npackage shop;\n\nmessage Item {\n  int32 id = 1;\n}\n\n\
                  message Order {\n  It item = 1;\n}\n\nmessage Broken {\n  int32 = ;\n}\n";
    check(
        cx,
        Case {
            files: &[("a.proto", source)],
            packages: &[Package::Protols],
            diagnostic: (12, "Syntax error"),
            completion: ("\n  It", "Item"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "ネットワークを使う"]
async fn python_types_are_checked(cx: &mut TestAppContext) {
    let source = "def greet(name: str) -> str:\n    return name\n\n\nx: int = greet(\"a\")\ngre\n";
    check(
        cx,
        Case {
            files: &[("a.py", source)],
            packages: &[Package::Ty],
            diagnostic: (4, "not assignable"),
            completion: ("\ngre", "greet"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "ネットワークを使う"]
async fn cargo_manifests_are_completed_from_the_schema(cx: &mut TestAppContext) {
    let manifest = "[package]\nname = \"a\"\nversion = 1\n\nedi\n";
    check(
        cx,
        Case {
            files: &[("Cargo.toml", manifest)],
            packages: &[Package::Tombi],
            diagnostic: (4, ""),
            completion: ("version = 1\n", "edition"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "ネットワークを使う"]
async fn terraform_is_checked(cx: &mut TestAppContext) {
    let source = "variable \"name\" {\n  type = string\n}\n\noutput \"x\" {\n  value = var.name\n  \
                  bogus = 1\n  \n}\n";
    check(
        cx,
        Case {
            files: &[("main.tf", source)],
            packages: &[Package::TerraformLs],
            diagnostic: (6, "bogus"),
            completion: ("bogus = 1\n  ", "sensitive"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "ネットワークを使う"]
async fn graphql_is_checked_against_the_schema_of_the_project(cx: &mut TestAppContext) {
    let schema =
        "type Query {\n  user(id: ID!): User\n}\n\ntype User {\n  id: ID!\n  name: String\n}\n";
    let query = "query Find($id: ID!) {\n  user(id: $id) {\n    nam\n    name\n    \n  }\n}\n";
    check(
        cx,
        Case {
            files: &[("schema.graphqls", schema), ("q.graphql", query)],
            packages: &[Package::GqlTasoLsp],
            diagnostic: (2, "`User` にフィールド `nam` はない。もしかして `name`"),
            completion: ("name\n    ", "id"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "ネットワークを使う"]
async fn graphql_embedded_in_vue_is_checked_against_the_schema_of_the_project(
    cx: &mut TestAppContext,
) {
    let schema =
        "type Query {\n  user(id: ID!): User\n}\n\ntype User {\n  id: ID!\n  name: String\n}\n";
    let component = "<script setup lang=\"ts\">\nconst q = gql`{\n  user(id: 1) {\n    nam\n    \n  \
                     }\n}`;\n</script>\n";
    check(
        cx,
        Case {
            files: &[("schema.graphqls", schema), ("a.vue", component)],
            packages: &[Package::VueServers, Package::GqlTasoLsp],
            diagnostic: (3, "`User` にフィールド `nam` はない"),
            completion: ("nam\n    ", "id"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "ネットワークを使う"]
async fn the_script_of_a_vue_file_is_checked_as_typescript(cx: &mut TestAppContext) {
    let component = "<script setup lang=\"ts\">\nconst bad: string = 1\nconst text = 'a'\ntext.\n\
                     </script>\n";
    check(
        cx,
        Case {
            files: &[("a.vue", component)],
            packages: &[Package::VueServers],
            // テストは日本語で動くので、TypeScript の文も日本語になる。
            diagnostic: (1, "割り当てることはできません"),
            completion: ("\ntext.", "toUpperCase"),
        },
    )
    .await;
}

/// Vue のサーバーは、vtsls への取り次ぎが動いていないと、CSS の診断にも答えない。
#[gpui_kit::test]
#[ignore = "ネットワークを使う"]
async fn the_style_of_a_vue_file_is_checked_by_the_vue_server(cx: &mut TestAppContext) {
    let component = "<template>\n  <p class=\"a\">a</p>\n</template>\n<style>\n.a {\n  \
                     colr: red;\n  col\n}\n</style>\n";
    check(
        cx,
        Case {
            files: &[("a.vue", component)],
            packages: &[Package::VueServers],
            diagnostic: (5, "colr"),
            completion: ("red;\n  col", "color"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "gopls を使う"]
async fn go_is_checked_by_the_users_gopls(cx: &mut TestAppContext) {
    let source = "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tvar x int = \"a\"\n\t\
                  fmt.Println(x)\n\tfmt.Prin\n}\n";
    check(
        cx,
        Case {
            files: &[
                ("go.mod", "module example.com/a\n\ngo 1.24\n"),
                ("main.go", source),
            ],
            packages: &[],
            diagnostic: (5, "cannot use"),
            completion: ("fmt.Prin", "Println"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "sourcekit-lsp を使う"]
async fn swift_packages_are_checked_by_the_developer_tools(cx: &mut TestAppContext) {
    let manifest = "// swift-tools-version:5.9\nimport PackageDescription\nlet package = \
                    Package(name: \"a\", targets: [.executableTarget(name: \"a\")])\n";
    check(
        cx,
        Case {
            files: &[
                ("Package.swift", manifest),
                (
                    "Sources/a/main.swift",
                    "let x: Int = \"a\"\nlet s = \"b\"\ns.upp\n",
                ),
            ],
            packages: &[],
            diagnostic: (0, "Int"),
            completion: ("s.upp", "uppercased"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "clangd を使う"]
async fn cpp_and_c_headers_are_read_as_their_own_language(cx: &mut TestAppContext) {
    let source = "#include <string>\nint main() {\n  int x = std::string();\n  std::string s;\n  \
                  s.siz\n}\n";
    check(
        cx,
        Case {
            files: &[("a.cpp", source)],
            packages: &[],
            diagnostic: (2, "No viable conversion"),
            completion: ("s.siz", "size"),
        },
    )
    .await;
    // `class` は、C では名前に使える。
    check(
        cx,
        Case {
            files: &[(
                "a.h",
                "int class;\nint greet(void);\nint x = \"a\";\nint y = gre\n",
            )],
            packages: &[],
            diagnostic: (2, "Incompatible"),
            completion: ("int y = gre", "greet"),
        },
    )
    .await;
}

#[gpui_kit::test]
#[ignore = "Dart の SDK を使う"]
async fn dart_is_checked_by_the_users_sdk(cx: &mut TestAppContext) {
    check(
        cx,
        Case {
            files: &[
                ("pubspec.yaml", "name: a\nenvironment:\n  sdk: ^3.0.0\n"),
                (
                    "lib/a.dart",
                    "int greet(String name) => 1;\n\nvoid main() {\n  int x = 'a';\n  gre\n}\n",
                ),
            ],
            packages: &[],
            diagnostic: (3, "can't be assigned"),
            completion: ("  gre", "greet"),
        },
    )
    .await;
}

/// `Gemfile` がなければ、ruby-lsp は `.ruby-lsp` に自分の `Gemfile` を作り、gem を取ってくる。
#[gpui_kit::test]
#[ignore = "ruby-lsp とネットワークを使う"]
async fn ruby_is_checked_by_the_server_of_the_users_ruby(cx: &mut TestAppContext) {
    check(
        cx,
        Case {
            files: &[(
                "a.rb",
                "class Greeter\n  def greet_all; end\n\n  def run\n    gre\n  end\nend\nx = )\n",
            )],
            packages: &[],
            diagnostic: (7, "unexpected"),
            completion: ("    gre", "greet_all"),
        },
    )
    .await;
}

/// 診断を出さないサーバーなので、`check` を使わずに補完だけを確かめる。
#[gpui_kit::test]
#[ignore = "ネットワークを使う"]
async fn css_classes_of_the_project_are_completed_in_html(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let styles = fixture.root.join("styles/main.css");
    fs::create_dir_all(styles.parent().unwrap()).unwrap();
    fs::write(styles, ".card-title {\n  color: red;\n}\n").unwrap();
    let source = "<p class=\"card-t\"></p>\n";
    let path = fixture.root.join("index.html");
    fs::write(&path, source).unwrap();
    let window = open_window(cx).await;
    // `PATH` に Node.js がないので、HTML のサーバーは動かず、候補は html-class-taso-lsp のものだけ。
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &path, source);
    let package = Package::HtmlClassTasoLsp;
    wait_until(cx, |_| session.count(|seen| offers(seen, package)) == 1);
    cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.download(package, cx));
    });
    // 補完の受け口は、入れて起動した後に付く。
    wait_until(cx, |cx| {
        cx.update(|cx| editor.read(cx).lsp().completion_provider.is_some())
    });

    let offset = source.find("card-t").unwrap() + "card-t".len();
    let mut labels = Vec::new();
    for _ in 0..40 {
        let task = cx
            .update_window(window, |_, window, cx| {
                let editor = editor.read(cx);
                let text = editor.text().clone();
                let provider = editor.lsp().completion_provider.clone().unwrap();
                let context = CompletionContext {
                    trigger_kind: CompletionTriggerKind::INVOKED,
                    trigger_character: None,
                };
                provider.completions(&text, offset, context, window, cx)
            })
            .unwrap();
        if let Ok(CompletionResponse::Array(items)) = task.await {
            labels = items.into_iter().map(|item| item.label).collect();
        }
        if labels.iter().any(|label| label == "card-title") {
            break;
        }
        // 起動や、スタイルシートの読み込みの途中。
        std::thread::sleep(std::time::Duration::from_millis(250));
        cx.run_until_parked();
    }
    assert!(
        labels.iter().any(|label| label == "card-title"),
        "{labels:?}"
    );
}

/// `offset` のホバーに `expected` が出るまで尋ねる。
async fn hover_shows(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
    offset: usize,
    expected: &str,
) {
    let mut shown = None;
    for _ in 0..80 {
        let task = cx
            .update_window(window, |_, window, cx| {
                let editor = editor.read(cx);
                let text = editor.text().clone();
                let provider = editor.lsp().hover_provider.clone()?;
                Some(provider.hover(&text, offset, window, cx))
            })
            .unwrap();
        if let Some(task) = task {
            shown = task.await.ok().flatten();
        }
        if format!("{shown:?}").contains(expected) {
            return;
        }
        // 起動や、Tailwind の一覧を作る途中。
        std::thread::sleep(std::time::Duration::from_millis(250));
        cx.run_until_parked();
    }
    panic!("{expected} が出ない: {shown:?}");
}

/// HTML と CSS のサーバーの答えに隠れないことも確かめる。
#[gpui_kit::test]
#[ignore = "ネットワークを使う"]
async fn tailwind_classes_show_their_css_on_hover(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fs::write(fixture.root.join("package.json"), "{\"private\": true}\n").unwrap();
    let installed = std::process::Command::new("npm")
        .args(["install", "--ignore-scripts", "--no-audit", "--no-fund"])
        .arg("tailwindcss@4.1.0")
        .current_dir(&fixture.root)
        .status()
        .unwrap();
    assert!(installed.success());
    let styles = "@import \"tailwindcss\";\n.card {\n  @apply m-2;\n}\n";
    let page = "<p class=\"p-4 w-[3px]\"></p>\n";
    let styles_path = fixture.root.join("main.css");
    let page_path = fixture.root.join("index.html");
    fs::write(&styles_path, styles).unwrap();
    fs::write(&page_path, page).unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    cx.update(|cx| {
        session.servers.update(cx, |servers, _| {
            servers.base_search_path = servers::search_path(
                std::env::var_os("PATH").as_deref(),
                crate::app_data::home_dir().as_deref(),
            );
        });
    });
    let page_editor = session.open(cx, window, &page_path, page);
    let packages = [Package::WebServers, Package::HtmlClassTasoLsp];
    wait_until(cx, |_| {
        packages
            .iter()
            .all(|package| session.count(|seen| offers(seen, *package)) == 1)
    });
    for package in packages {
        cx.update(|cx| {
            session
                .servers
                .update(cx, |servers, cx| servers.download(package, cx));
        });
    }
    let at = |text: &str, name: &str| text.find(name).unwrap() + 1;
    // HTML のサーバーも答えている。
    hover_shows(cx, window, &page_editor, at(page, "p class"), "paragraph").await;
    hover_shows(cx, window, &page_editor, at(page, "p-4"), "padding: ").await;
    hover_shows(cx, window, &page_editor, at(page, "w-[3px]"), "width: 3px").await;

    let styles_editor = session.open(cx, window, &styles_path, styles);
    hover_shows(cx, window, &styles_editor, at(styles, ".card"), "card").await;
    hover_shows(cx, window, &styles_editor, at(styles, "m-2"), "margin: ").await;
}

/// 使っていない `use` と、使っていないように見えて消してはいけない `use` のある `src/main.rs`。
const RUST_IMPORTS: &str = r#"use std::collections::{
    BTreeMap,
    HashMap,
    HashSet,
};
use std::ffi::OsStr;
use std::fmt::Debug;
use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, Read as _};
use std::path::Path;

macro_rules! show {
    ($value:expr) => {{
        fn show(value: impl Debug) -> String {
            format!("{value:?}")
        }
        show($value)
    }};
}

mod inner {
    use std::env;
    // バイナリの中の非公開のモジュールなので、使う所がなければ rustc が警告する。
    pub use std::rc::Rc;

    pub fn one() -> u8 {
        1
    }
}

#[cfg(target_os = "windows")]
fn windows_only(name: &OsStr) -> usize {
    name.len()
}

fn main() {
    let mut text = String::new();
    write!(text, "{}", inner::one()).unwrap();
    let map: HashMap<u8, u8> = HashMap::new();
    let lines = std::io::Cursor::new("a").lines().count();
    println!("{text} {} {lines} {}", map.len(), show!(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path() {
        assert_eq!(Path::new("a").as_os_str(), "a");
    }
}
"#;

/// 消した後も残る `use`。
const KEPT_IMPORTS: [&str; 5] = [
    "use std::fmt::Write as _;",
    "use std::fmt::Debug;",
    "pub use std::rc::Rc;",
    "use std::path::Path;",
    "use std::ffi::OsStr;",
];

/// 1 つのパッケージの `src/main.rs`。
struct RustPackage {
    fixture: Fixture,
    window: AnyWindowHandle,
    session: Session,
    path: PathBuf,
    editor: Entity<EditorState>,
}

impl RustPackage {
    async fn open(cx: &mut TestAppContext, main: &str) -> Self {
        let fixture = Fixture::empty();
        let manifest = fixture.root.join("Cargo.toml");
        let path = fixture.root.join("src/main.rs");
        let package = "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&manifest, package).unwrap();
        fs::write(&path, main).unwrap();
        let window = open_window(cx).await;
        let session = fixture.start(cx);
        cx.update(|cx| {
            session.servers.update(cx, |servers, _| {
                servers.base_search_path = servers::search_path(
                    std::env::var_os("PATH").as_deref(),
                    crate::app_data::home_dir().as_deref(),
                );
            });
        });
        session.open(cx, window, &manifest, package);
        let editor = session.open(cx, window, &path, main);
        Self {
            fixture,
            window,
            session,
            path,
            editor,
        }
    }

    /// 先頭に空行を 2 つ入れる。
    fn push_down(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, window, cx| {
            self.editor.update(cx, |editor, cx| {
                editor.set_selected_range(0..0, cx);
                editor.insert("\n\n", window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// `at` で ⌥Enter を押したときに並ぶ候補の名前。
    async fn actions(&self, cx: &mut TestAppContext, at: usize) -> Vec<String> {
        let task = cx
            .update_window(self.window, |_, window, cx| {
                let provider = self.editor.update(cx, |editor, cx| {
                    editor.set_selected_range(at..at, cx);
                    editor.lsp().code_action_providers[0].clone()
                });
                provider.code_actions(self.editor.clone(), at..at, window, cx)
            })
            .unwrap();
        wait_until(cx, |_| task.is_ready());
        let actions = task.await.unwrap();
        actions.into_iter().map(|action| action.title).collect()
    }
}

/// `RUST_IMPORTS` を開き、rustc の警告が出てから使っていない `use` を消して、残った本文を返す。
/// `stale` なら、先に先頭へ空行を 2 つ入れて、警告の位置を古いままにする。
async fn remove_rust_imports(cx: &mut TestAppContext, stale: bool) -> (Fixture, String) {
    let opened = RustPackage::open(cx, RUST_IMPORTS).await;
    let warned = [
        "`std::fs`",
        "Read",
        "BTreeMap",
        "`std::env`",
        "`std::path::Path`",
        "`std::ffi::OsStr`",
        "`std::rc::Rc`",
    ];
    wait_until(cx, |cx| {
        let shown = diagnostics(cx, &opened.editor);
        warned.iter().all(|name| {
            shown
                .iter()
                .any(|(_, text)| text.contains("unused import") && text.contains(name))
        }) && preparing(cx, &opened.session).is_empty()
    });

    let mut text = RUST_IMPORTS.to_owned();
    if stale {
        opened.push_down(cx);
        text.insert_str(0, "\n\n");
        // 保存はするが、サーバーには知らせず、`cargo check` をやり直させない。
        fs::write(&opened.path, &text).unwrap();
    }
    let RustPackage {
        fixture,
        session,
        path,
        editor,
        ..
    } = opened;

    let task = cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.organize_imports(&editor, cx))
    });
    wait_until(cx, |_| task.is_ready());
    let Some(action) = task.await else {
        // 古い警告で何も消さないのはよいが、準備中や失敗で何もしなかったのでは確かめにならない。
        let shown = format!("{:?}", session.shown.borrow());
        assert!(stale && shown.contains("未使用と確かめられた"), "{shown}");
        return (fixture, text);
    };
    let task = cx.update(|cx| {
        session
            .servers
            .update(cx, |_, cx| super::LanguageServers::plan_action(action, cx))
    });
    wait_until(cx, |_| task.is_ready());
    let plan = task.await.unwrap();
    let (_, failed) = run_all(plan.edit.unwrap().into_operations().unwrap());
    assert!(failed.is_empty(), "{failed:?}");
    let text = fs::read_to_string(&path).unwrap();
    (fixture, text)
}

/// `root` が `cargo check --all-targets` を通るか。
fn assert_compiles(root: &std::path::Path) {
    let log = root.with_file_name("check.log");
    let mut child = std::process::Command::new(env!("CARGO"))
        .args(["check", "--all-targets", "--offline"])
        .current_dir(root)
        .stdout(std::process::Stdio::null())
        .stderr(fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("cargo check が終わりません");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    assert!(status.success(), "{}", fs::read_to_string(log).unwrap());
}

/// 消してはいけないものが残り、消すものが消えているか。違うものをまとめて示す。
#[gpui_kit::test]
#[ignore = "rust-analyzer と cargo を使う"]
async fn only_the_unused_imports_of_rust_are_removed(cx: &mut TestAppContext) {
    // 警告が古いままでは、何も消さなくてもよいが、使っているものは消さない。
    let (fixture, text) = remove_rust_imports(cx, true).await;
    for kept in KEPT_IMPORTS.iter().chain(&["HashMap,", "BufRead"]) {
        assert!(text.contains(kept), "古い警告で {kept} が消えた:\n{text}");
    }
    assert_compiles(&fixture.root);

    let (fixture, text) = remove_rust_imports(cx, false).await;
    let mut wrong = Vec::new();
    for kept in KEPT_IMPORTS.iter().chain(&["HashMap", "BufRead"]) {
        if !text.contains(kept) {
            wrong.push(format!("消えた: {kept}"));
        }
    }
    for removed in [
        "use std::fs;",
        "Read as _",
        "BTreeMap",
        "HashSet",
        "use std::env;",
    ] {
        if text.contains(removed) {
            wrong.push(format!("残った: {removed}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}\n{text}");
    assert_compiles(&fixture.root);
}

/// 編集してから `cargo check` が終わるまでは、位置の古い rustc の修正を候補に出さない。
#[gpui_kit::test]
#[ignore = "rust-analyzer と cargo を使う"]
async fn fixes_of_rustc_are_offered_only_for_the_checked_text(cx: &mut TestAppContext) {
    const FIX: &str = "remove the whole `use` item";
    let main = "use std::fs;\nfn main() {}\n";
    let opened = RustPackage::open(cx, main).await;
    let warned_at = |cx: &mut TestAppContext, row: u32| {
        diagnostics(cx, &opened.editor)
            .iter()
            .any(|(at, text)| *at == row && text.contains("unused import"))
    };
    wait_until(cx, |cx| {
        warned_at(cx, 0) && preparing(cx, &opened.session).is_empty()
    });
    let offered = opened.actions(cx, 5).await;
    assert!(offered.iter().any(|title| title == FIX), "{offered:?}");

    opened.push_down(cx);
    // 足す前に警告のあった行と、いま `use` のある行。
    for at in [0, 7] {
        let offered = opened.actions(cx, at).await;
        assert!(!offered.iter().any(|title| title == FIX), "{offered:?}");
    }

    fs::write(&opened.path, format!("\n\n{main}")).unwrap();
    opened.session.saved(cx, &opened.editor);
    // 編集に合わせて警告の位置も動くので、サーバーから届いたことは候補で確かめる。
    for _ in 0..100 {
        if opened.actions(cx, 7).await.iter().any(|title| title == FIX) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("cargo check が終わっても、修正が出ない");
}

/// 自分の起動した `tsc` のプロセスグループにいる、content mapper（`node dist/server.js`）の
/// 番号と、`tsc` の子かどうか。`tsc` がいなければ空。
fn content_mappers(root: &Path) -> Vec<(u32, bool)> {
    let output = Command::new("ps")
        .args(["-A", "-ww", "-o", "pid=,ppid=,pgid=,command="])
        .output()
        .unwrap();
    let list = String::from_utf8_lossy(&output.stdout);
    let processes: Vec<_> = list
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let mut number = || fields.next()?.parse::<u32>().ok();
            let (pid, parent, group) = (number()?, number()?, number()?);
            Some((pid, parent, group, fields.collect::<Vec<_>>().join(" ")))
        })
        .collect();
    // 一時ディレクトリの中の `tsc` は、このテストが起動したものだけ。
    let tsc = processes.iter().find(|(.., command)| {
        command.contains(root.to_str().unwrap()) && command.contains("/lib/tsc --lsp")
    });
    let Some(&(tsc, _, group, _)) = tsc else {
        return Vec::new();
    };
    processes
        .iter()
        .filter(|(_, _, its_group, command)| {
            *its_group == group && command.contains("dist/server.js")
        })
        .map(|(pid, parent, ..)| (*pid, *parent == tsc))
        .collect()
}

/// `pid` のプロセスが残っているか。
fn is_running(pid: u32) -> bool {
    Command::new("ps")
        .args(["-p", &pid.to_string()])
        .stdout(Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// `text` の中で、`before` の後の位置にカーソルを置く。
fn put_cursor_after(
    cx: &mut TestAppContext,
    editor: &Entity<EditorState>,
    text: &str,
    before: &str,
) -> usize {
    let offset = text.find(before).unwrap() + before.len();
    cx.update(|cx| {
        editor.update(cx, |state, cx| state.set_selected_range(offset..offset, cx));
    });
    offset
}

fn finish<T: 'static>(cx: &mut TestAppContext, task: Task<T>) -> T {
    wait_until(cx, |_| task.is_ready());
    cx.foreground_executor().block_on(task)
}

/// `offset` の補完の候補の名前。
fn completed_labels(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
    offset: usize,
) -> Vec<String> {
    let task = cx
        .update_window(window, |_, window, cx| {
            let editor = editor.read(cx);
            let text = editor.text().clone();
            let provider = editor.lsp().completion_provider.clone().unwrap();
            let context = CompletionContext {
                trigger_kind: CompletionTriggerKind::INVOKED,
                trigger_character: None,
            };
            provider.completions(&text, offset, context, window, cx)
        })
        .unwrap();
    let Ok(CompletionResponse::Array(items)) = finish(cx, task) else {
        panic!("補完の候補がない");
    };
    items.into_iter().map(|item| item.label).collect()
}

/// 利用者の `PATH` にある Node.js を使わせる。
fn use_installed_programs(cx: &mut TestAppContext, session: &Session) {
    cx.update(|cx| {
        session.servers.update(cx, |servers, _| {
            servers.base_search_path = servers::search_path(
                std::env::var_os("PATH").as_deref(),
                crate::app_data::home_dir().as_deref(),
            );
        });
    });
}

/// `root` に `files` を置き、`packages` を npm で入れる。
fn install_npm(root: &Path, files: &[(&str, &str)], packages: &[&str]) {
    for (name, text) in [("package.json", "{\"private\": true}\n")]
        .iter()
        .chain(files)
    {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let installed = Command::new("npm")
        .args(["install", "--ignore-scripts", "--no-audit", "--no-fund"])
        .args(packages)
        .current_dir(root)
        .status()
        .unwrap();
    assert!(installed.success());
}

/// content mapper で読む言語の、プロジェクトの中身。
struct Mapped<'a> {
    extension: &'a str,
    /// `tsconfig.json`。
    config: &'a str,
    /// `greeting` を使い、3 行目に型の誤りがあるファイル。
    card: &'a str,
    /// 型 `Props` を公開するファイル。
    other: &'a str,
    packages: &'a [&'a str],
}

/// 公式の content mapper を通して、本物の `tsc` に読ませる。インストールに時間がかかるので、
/// 言語ごとに 1 つのテストで確かめる。
async fn assert_read_through_content_mapper(cx: &mut TestAppContext, mapped: &Mapped<'_>) {
    const UTIL: &str = "export const greeting = \"hello\";\n";
    let Mapped {
        extension,
        config,
        card: card_text,
        other,
        packages,
    } = *mapped;
    let (card_name, other_name) = (
        format!("src/Card.{extension}"),
        format!("src/Other.{extension}"),
    );
    let main_text = format!(
        "import {{ greeting }} from \"./util\";\n\
         import type {{ Props }} from \"./Other.{extension}\";\n\
         export const props: Props = {{ size: 1 }};\n\
         export const message = greeting;\n"
    );
    cx.update(|cx| cx.set_global(OnlyServers(&[ServerKind::TypeScript])));
    let fixture = Fixture::empty();
    let path = |name: &str| fixture.root.join(name);
    install_npm(
        &fixture.root,
        &[
            ("tsconfig.json", config),
            ("src/util.ts", UTIL),
            (&card_name, card_text),
            (&other_name, other),
            ("src/main.ts", &main_text),
        ],
        packages,
    );

    let window = open_window(cx).await;
    let session = fixture.start(cx);
    use_installed_programs(cx, &session);
    let card = session.open(cx, window, &path(&card_name), card_text);
    let main = session.open(cx, window, &path("src/main.ts"), &main_text);
    let util = session.open(cx, window, &path("src/util.ts"), UTIL);

    // 型の診断。
    wait_until(cx, |cx| {
        diagnostics(cx, &card)
            .iter()
            .any(|(line, text)| *line == 2 && text.contains("number"))
    });
    assert_eq!(diagnostics(cx, &main), []);

    // 補完。
    let offset = put_cursor_after(cx, &card, card_text, "{greeting.");
    let labels = completed_labels(cx, window, &card, offset);
    assert!(
        labels.iter().any(|label| label == "toUpperCase"),
        "{labels:?}"
    );

    // ホバー。
    let offset = card_text.find("{count}").unwrap() + 2;
    hover_shows(cx, window, &card, offset, "const count: number").await;

    // 定義へ移動。
    put_cursor_after(cx, &card, card_text, "{gree");
    let task = cx.update(|cx| {
        session.servers.update(cx, |servers, cx| {
            servers.find_places(Goto::Definition, &card, cx)
        })
    });
    let places = finish(cx, task).unwrap();
    assert!(
        places.iter().any(|place| place.path == path("src/util.ts")),
        "{places:?}"
    );

    // 変換されるファイル だけがディスクで変わると、開いている `.ts` の診断が変わる。
    fs::write(path(&other_name), other.replace("number", "string")).unwrap();
    wait_until(cx, |cx| {
        diagnostics(cx, &main).iter().any(|(line, _)| *line == 2)
    });

    // `.ts` から 変換されるファイル への使用箇所。
    put_cursor_after(cx, &util, UTIL, "const gree");
    let task = cx.update(|cx| {
        let symbol = session.servers.read(cx).symbol_to_find(&util, cx);
        let symbol = symbol.unwrap().expect("名前がある");
        session
            .servers
            .update(cx, |_, cx| LanguageServers::find_references(symbol, cx))
    });
    let references = finish(cx, task).unwrap();
    assert!(
        references
            .iter()
            .any(|reference| reference.path == path(&card_name)),
        "{references:?}"
    );

    // `.ts` からの名前の変更。
    let task = cx.update(|cx| {
        let symbol = session.servers.read(cx).symbol_at_cursor(&util, cx);
        let symbol = symbol.expect("名前がある");
        session.servers.update(cx, |_, cx| {
            LanguageServers::rename_symbol(symbol, "salutation", cx)
        })
    });
    let operations = finish(cx, task).unwrap().into_operations();
    let (_, failed) = run_all(operations.unwrap());
    assert!(failed.is_empty(), "{failed:?}");
    let renamed = fs::read_to_string(path(&card_name)).unwrap();
    assert!(renamed.contains("{salutation.toUpperCase()}"), "{renamed}");
    assert!(renamed.contains("\"one\""), "{renamed}");

    // 知らせ（設定の案内を含む）は出ない。
    assert_eq!(*session.shown.borrow(), [] as [String; 0]);
    assert_mappers_stop(cx, &fixture.root, &session);
}

/// 設定に `extensions` を書く。
#[gpui_kit::test]
#[ignore = "ネットワークと Node.js を使う"]
async fn astro_is_read_by_typescript_through_its_content_mapper(cx: &mut TestAppContext) {
    const CARD: &str = "---\nimport { greeting } from \"./util\";\n\
        const count: number = \"one\";\n---\n<p>{greeting.toUpperCase()} {count}</p>\n";
    const OTHER: &str = "---\nexport interface Props {\n  size: number;\n}\n---\n<p></p>\n";
    const CONFIG: &str = r#"{
  "extends": "astro/tsconfigs/strict",
  "contentMappers": [{ "package": "@astrojs/ts-content-mapper", "extensions": [".astro"] }],
  "include": ["src"],
}
"#;
    assert_read_through_content_mapper(
        cx,
        &Mapped {
            extension: "astro",
            config: CONFIG,
            card: CARD,
            other: OTHER,
            packages: &[
                "typescript@7.1.2",
                "@astrojs/ts-content-mapper@0.2.1",
                "astro@7.5.8",
            ],
        },
    )
    .await;
}

/// 設定は、`extensions` を省いた公式の書き方。
#[gpui_kit::test]
#[ignore = "ネットワークと Node.js を使う"]
async fn svelte_is_read_by_typescript_through_its_content_mapper(cx: &mut TestAppContext) {
    const CARD: &str = "<script lang=\"ts\">\n  import { greeting } from \"./util\";\n  \
        const count: number = \"one\";\n</script>\n<p>{greeting.toUpperCase()} {count}</p>\n";
    const OTHER: &str = "<script lang=\"ts\" module>\n  export interface Props {\n    \
        size: number;\n  }\n</script>\n<p></p>\n";
    const CONFIG: &str = r#"{
  "compilerOptions": {
    "target": "esnext",
    "module": "esnext",
    "moduleResolution": "bundler",
    "strict": true,
    "noEmit": true,
  },
  "contentMappers": [{ "package": "@sveltejs/ts-content-mapper" }],
  "include": ["src"],
}
"#;
    assert_read_through_content_mapper(
        cx,
        &Mapped {
            extension: "svelte",
            config: CONFIG,
            card: CARD,
            other: OTHER,
            packages: &[
                "typescript@7.1.2",
                "@sveltejs/ts-content-mapper@0.2.2",
                "svelte@5.64.0",
            ],
        },
    )
    .await;
}

/// サーバーを止めると、content mapper も残らないことを確かめる。
fn assert_mappers_stop(cx: &mut TestAppContext, root: &Path, session: &Session) {
    let mappers = content_mappers(root);
    // `tsc` の子。`node` が版の管理ツールの取り次ぎなら、本体はさらにその子になる。
    assert!(mappers.iter().any(|(_, is_child)| *is_child), "{mappers:?}");
    let stopped = cx.update(|cx| session.servers.update(cx, LanguageServers::pause));
    cx.foreground_executor().spawn(stopped).detach();
    wait_until(cx, |_| mappers.iter().all(|(pid, _)| !is_running(*pid)));
}
