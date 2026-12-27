//! Vue のファイルを、2 つのサーバーで扱うためのつなぎ。
//!
//! Vue の言語サーバーは、テンプレートの構文と CSS だけを自分で扱う。型の要ることは、プラグイン
//! （`@vue/typescript-plugin`）を入れた tsserver に `tsserver/request` で尋ね、`tsserver/response` で答えが
//! 届くまで、どの要求にも答えない。そこで、そのプラグインを入れた vtsls
//! （[`ServerKind::VueTypeScript`]）にも同じファイルを見せ、間を取り次ぐ。

use std::path::Path;
use std::rc::Rc;

use gpui_kit::{AsyncApp, Context, WeakEntity};
use lsp_types::notification::Notification;
use lsp_types::request::ExecuteCommand;
use lsp_types::{ExecuteCommandParams, WorkDoneProgressParams};
use serde_json::{Value, json};

use super::client::LanguageServer;
use super::{LanguageServers, Server, ServerKind};

/// Vue のサーバーが、tsserver に尋ねることを頼む知らせ。
pub const TSSERVER_REQUEST: &str = "tsserver/request";

/// 取り次ぐコマンドの始まり。プラグインが tsserver に足したものだけを通す。
const COMMAND_PREFIX: &str = "_vue:";

/// `tsserver/request` への答え。
enum TsserverResponse {}

impl Notification for TsserverResponse {
    type Params = Value;
    const METHOD: &'static str = "tsserver/response";
}

/// `file` が、Vue か Nuxt を使うパッケージのものか。`root` までさかのぼって `package.json` を調べる。
pub fn uses_vue(file: &Path, root: &Path) -> bool {
    file.parent().is_some_and(|dir| {
        dir.ancestors()
            .take_while(|dir| dir.starts_with(root))
            .any(depends_on_vue)
    })
}

fn depends_on_vue(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("package.json"))
        .ok()
        .and_then(|manifest| serde_json::from_str::<Value>(&manifest).ok())
        .is_some_and(|manifest| {
            ["dependencies", "devDependencies", "peerDependencies"]
                .iter()
                .any(|section| {
                    ["vue", "nuxt"]
                        .iter()
                        .any(|name| manifest[section][name].is_string())
                })
        })
}

/// `tsserver/request` の、尋ねること 1 件。
#[derive(Debug, PartialEq)]
struct Asked {
    id: Value,
    command: String,
    arguments: Value,
}

/// `tsserver/request` の中身を読む。`[[番号, コマンド, 引数]]` と、もう 1 段の配列に入っている
/// （`vscode-jsonrpc` は、配列 1 つの引数をこう送る）。
fn asked(params: Value) -> Option<Asked> {
    let Value::Array(outer) = params else {
        return None;
    };
    let Some(Value::Array(inner)) = outer.into_iter().next() else {
        return None;
    };
    let mut inner = inner.into_iter();
    let id = inner.next()?;
    let Some(Value::String(command)) = inner.next() else {
        return None;
    };
    Some(Asked {
        id,
        command,
        arguments: inner.next().unwrap_or(Value::Null),
    })
}

/// 番号 `id` への答え。これも、もう 1 段の配列に入れないと読まれない。
fn response(id: &Value, body: &Value) -> Value {
    json!([[id, body]])
}

impl LanguageServers {
    /// Vue のサーバーの `tsserver/request` を、vtsls に取り次ぐ。答えないと Vue のサーバーは待ち
    /// 続けるので、尋ねられなくても `null` を返す。
    pub(super) fn relay_to_tsserver(&mut self, params: Value, cx: &mut Context<Self>) {
        let (Some(Server::Running(vue)), Some(asked)) =
            (self.servers.get(&ServerKind::Vue), asked(params))
        else {
            return;
        };
        let vue = Rc::clone(&vue.server);
        cx.spawn(async move |this, cx| {
            let body = if asked.command.starts_with(COMMAND_PREFIX) {
                ask_tsserver(&this, asked.command, asked.arguments, cx).await
            } else {
                Value::Null
            };
            vue.notify::<TsserverResponse>(&response(&asked.id, &body));
        })
        .detach();
    }

    /// [`ServerKind::VueTypeScript`] のサーバー。準備しているところなら、終わるのを待つ。
    async fn vue_typescript(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
    ) -> Option<Rc<LanguageServer>> {
        loop {
            let changed = this
                .update(cx, |this, _| {
                    match this.servers.get(&ServerKind::VueTypeScript) {
                        Some(Server::Running(running)) => Ok(Rc::clone(&running.server)),
                        Some(server) if server.is_preparing() => {
                            Err(Some(this.wait_for_readiness()))
                        }
                        _ => Err(None),
                    }
                })
                .ok()?;
            match changed {
                Ok(server) => return Some(server),
                // 知らせる側は、送らずに捨てる。
                Err(changed) => changed?.await.ok(),
            };
        }
    }
}

/// `command` の答えの中身。尋ねられなければ `null`。
async fn ask_tsserver(
    servers: &WeakEntity<LanguageServers>,
    command: String,
    arguments: Value,
    cx: &mut AsyncApp,
) -> Value {
    let Some(server) = LanguageServers::vue_typescript(servers, cx).await else {
        return Value::Null;
    };
    let params = ExecuteCommandParams {
        command: "typescript.tsserverRequest".to_owned(),
        arguments: vec![json!(command), arguments],
        work_done_progress_params: WorkDoneProgressParams::default(),
    };
    // 大きなプロジェクトの読み込みは長くかかるので、時間では打ち切らない。サーバーが止まれば、
    // 誤りとして終わる。
    match server.request::<ExecuteCommand>(&params).await {
        Ok(Some(mut answer)) => answer["body"].take(),
        Ok(None) | Err(_) => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use serde_json::{Value, json};

    use super::{Asked, asked, response, uses_vue};

    fn manifest(dir: &Path, content: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("package.json"), content).unwrap();
    }

    #[test]
    fn vue_or_nuxt_in_the_dependencies_makes_a_vue_package() {
        for section in ["dependencies", "devDependencies", "peerDependencies"] {
            for name in ["vue", "nuxt"] {
                let root = tempfile::tempdir().unwrap();
                manifest(
                    root.path(),
                    &format!(r#"{{"{section}":{{"{name}":"^3"}}}}"#),
                );
                assert!(
                    uses_vue(&root.path().join("src/a.ts"), root.path()),
                    "{section} {name}"
                );
            }
        }
    }

    #[test]
    fn other_packages_do_not_make_a_vue_package() {
        for content in [
            r#"{"dependencies":{"react":"^19","vue-router":"^4"}}"#,
            r#"{"optionalDependencies":{"vue":"^3"}}"#,
            r#"{"name":"vue"}"#,
            "not json",
        ] {
            let root = tempfile::tempdir().unwrap();
            manifest(root.path(), content);
            assert!(
                !uses_vue(&root.path().join("a.ts"), root.path()),
                "{content}"
            );
        }
    }

    #[test]
    fn package_json_files_up_to_the_root_are_read() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("project");
        manifest(&root, r#"{"dependencies":{"vue":"^3"}}"#);
        // 近い `package.json` に `vue` がなくても、ルートまで調べる。
        manifest(&root.join("packages/a"), r#"{"name":"a"}"#);
        assert!(uses_vue(&root.join("packages/a/src/a.ts"), &root));

        // ルートより上は調べない。
        manifest(outer.path(), r#"{"dependencies":{"vue":"^3"}}"#);
        manifest(&root, "{}");
        assert!(!uses_vue(&root.join("packages/a/src/a.ts"), &root));
    }

    #[test]
    fn a_question_is_read_from_the_doubly_wrapped_params() {
        assert_eq!(
            asked(json!([[4, "_vue:projectInfo", {"file": "a.vue"}]])),
            Some(Asked {
                id: json!(4),
                command: "_vue:projectInfo".to_owned(),
                arguments: json!({"file": "a.vue"}),
            })
        );
        assert_eq!(
            asked(json!([[4, "_vue:projectInfo"]])).map(|asked| asked.arguments),
            Some(Value::Null)
        );
    }

    #[test]
    fn params_of_another_shape_are_not_a_question() {
        for params in [
            Value::Null,
            json!({}),
            json!([]),
            json!([1, "_vue:projectInfo", {}]),
            json!([[]]),
            json!([[1]]),
            json!([[1, 2, {}]]),
        ] {
            assert_eq!(asked(params.clone()), None, "{params}");
        }
    }

    #[test]
    fn an_answer_is_wrapped_twice() {
        assert_eq!(response(&json!(4), &Value::Null), json!([[4, null]]));
        assert_eq!(
            response(&json!(4), &json!({"a": 1})),
            json!([[4, {"a": 1}]])
        );
    }
}
