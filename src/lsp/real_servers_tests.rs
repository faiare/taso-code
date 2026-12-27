//! 本物の言語サーバーを通すテスト。サーバーの版を上げるときに、診断と補完が出るかを確かめる。
//!
//! ダウンロードするものはネットワークから入れる（npm のパッケージには Node.js が要る）。
//! gopls・clangd・sourcekit-lsp・Dart の SDK・ruby-lsp と `shellcheck` は、`PATH` か開発ツールにあるものを使う。
//! `cargo test real_servers -- --ignored` で実行する。

use std::fs;

use gpui_kit::{AppContext as _, TestAppContext};
use lsp_types::{CompletionContext, CompletionResponse, CompletionTriggerKind};

use super::multi_server_tests::{Fixture, Seen, diagnostics};
use super::tests::{open_window, wait_until};
use super::{Package, servers};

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
            packages: &[Package::BashServer],
            diagnostic: (2, "Double quote"),
            completion: ("\ngre", "greet"),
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
