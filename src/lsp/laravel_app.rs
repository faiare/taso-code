//! Laravel LSP が、アプリを起動して情報を集められるかを見る。
//!
//! 起動できないと、Laravel LSP は集めた情報を空として扱い、実在するルートや設定にも「ない」という
//! 診断を出す。空の結果は、起動できるようになっても残る。そこで、起動できたかを尋ね、できない間は
//! 当てにならない診断を伏せ、できるようになったらサーバーを起動し直す。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::{Context, Task};
use lsp_types::notification::DidChangeWatchedFiles;
use lsp_types::request::Request;
use lsp_types::{
    Diagnostic, DidChangeWatchedFilesParams, FileChangeType, FileEvent, NumberOrString,
    PublishDiagnosticsParams,
};
use serde_json::{Value, json};

use super::{LanguageServers, Server, ServerKind, uri};
use crate::localization::tr;
use crate::notifications::Notice;

/// 集めた情報を尋ねる、Laravel LSP の拡張。
enum LaravelData {}

impl Request for LaravelData {
    type Params = Value;
    type Result = Value;
    const METHOD: &'static str = "laravel/data";
}

/// アプリを起動して集める情報のうち、最も軽いもの。起動できれば空にならない。
const PROBE: &str = "paths";

/// 変わったと知らせると、[`PROBE`] を集め直すファイル。
const PROBE_SOURCE: &str = "config/app.php";

/// アプリを起動せずに、ファイルを読むだけで決まる診断の `code`。
const STATIC_CODES: [&str; 4] = ["asset", "controllerAction", "env", "mix"];

/// Laravel LSP が、アプリの情報を集められるか。
#[derive(Default)]
pub(super) struct AppData {
    state: State,
    /// 伏せた診断を含む、ファイルごとの最後の知らせ。
    withheld: HashMap<PathBuf, PublishDiagnosticsParams>,
    /// 尋ねている要求。捨てると取りやめる。
    asking: Option<Task<()>>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum State {
    /// 答えを待っている。
    #[default]
    Asking,
    Failed,
    Collected,
}

impl AppData {
    #[cfg(test)]
    pub(super) fn has_failed(&self) -> bool {
        self.state == State::Failed
    }

    /// `params` から、アプリを起動できないと当てにならない診断を除く。除いたものは、起動できたと
    /// 分かったときのために覚えておく。
    pub(super) fn trusted(
        &mut self,
        path: &Path,
        mut params: PublishDiagnosticsParams,
    ) -> PublishDiagnosticsParams {
        if self.state == State::Collected {
            return params;
        }
        self.withheld.insert(path.to_path_buf(), params.clone());
        params.diagnostics.retain(|it| !needs_app(it));
        params
    }
}

fn needs_app(diagnostic: &Diagnostic) -> bool {
    matches!(
        &diagnostic.code,
        Some(NumberOrString::String(code)) if !STATIC_CODES.contains(&code.as_str())
    )
}

impl LanguageServers {
    /// 起動した Laravel LSP に、アプリの情報を集められるかを尋ねる。
    pub(super) fn check_laravel_app(&mut self, cx: &mut Context<Self>) {
        self.laravel_data = AppData::default();
        self.ask_laravel_app(false, cx);
    }

    /// アプリを起動できずにいたら、もう一度試す。コンテナを起動したり、設定を直したりしたかも
    /// しれないときに呼ぶ。起動できていれば何もしないので、`docker` を呼ぶこともない。
    pub fn retry_laravel_app(&mut self, cx: &mut Context<Self>) {
        if self.laravel_data.state != State::Failed {
            return;
        }
        let Some(Server::Running(running)) = self.servers.get(&ServerKind::Laravel) else {
            return;
        };
        let source = self.root_for(ServerKind::Laravel).join(PROBE_SOURCE);
        let Some(uri) = uri::from_path(&source) else {
            return;
        };
        running
            .server
            .notify::<DidChangeWatchedFiles>(&DidChangeWatchedFilesParams {
                changes: vec![FileEvent::new(uri, FileChangeType::CHANGED)],
            });
        self.laravel_data.state = State::Asking;
        self.ask_laravel_app(true, cx);
    }

    fn ask_laravel_app(&mut self, again: bool, cx: &mut Context<Self>) {
        let Some(Server::Running(running)) = self.servers.get(&ServerKind::Laravel) else {
            return;
        };
        let answer = running
            .server
            .request::<LaravelData>(&json!({"name": PROBE}));
        self.laravel_data.asking = Some(cx.spawn(async move |this, cx| {
            // 尋ねられなければ、診断を伏せる根拠がない。
            let collected = answer
                .await
                .map_or(true, |data| data.as_array().is_none_or(|it| !it.is_empty()));
            this.update(cx, |this, cx| {
                this.laravel_app_answered(collected, again, cx);
            })
            .ok();
        }));
    }

    fn laravel_app_answered(&mut self, collected: bool, again: bool, cx: &mut Context<Self>) {
        if !collected {
            self.laravel_data.state = State::Failed;
            if !again {
                cx.emit(unbootable_notice());
            }
            return;
        }
        if again {
            // ほかの情報も空のまま残っているので、まとめて集め直させる。
            self.restart(ServerKind::Laravel, cx);
            return;
        }
        self.laravel_data.state = State::Collected;
        for (_, params) in std::mem::take(&mut self.laravel_data.withheld) {
            self.receive_diagnostics(ServerKind::Laravel, params, cx);
        }
    }
}

fn unbootable_notice() -> Notice {
    Notice::warning(tr!(
        "ルート・設定・ビューなどの情報を集められないので、その補完と診断の一部を使えません。\
         Sail を使うプロジェクトでは、コンテナを起動してからこのウィンドウに戻ると、集め直します。",
        "Some completion and diagnostics for routes, config, views, and more are unavailable. \
         If the project uses Sail, start its containers and return to this window to try again.",
        "라우트, 설정, 뷰 등의 정보를 수집할 수 없어 일부 자동 완성과 진단을 사용할 수 없습니다. \
         Sail을 사용하는 프로젝트라면 컨테이너를 시작한 뒤 이 창으로 돌아오면 다시 수집합니다."
    ))
    .title(tr!(
        "Laravel のアプリを起動できません",
        "Couldn't start the Laravel app",
        "Laravel 앱을 시작할 수 없습니다"
    ))
}
