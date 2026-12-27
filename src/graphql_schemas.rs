//! GraphQL の設定（`.graphqlrc` など）に書かれた、リモートのスキーマの取得。
//!
//! 設定を開くと、エディタの上に案内を出す。取得は、利用者が送る内容を確かめたときだけ行い、
//! 外部ファイル（`external_files`）に置く。

mod config;
mod dialog;
mod fetch;
mod template;
#[cfg(test)]
pub mod test_server;
mod yaml;

use std::path::{Path, PathBuf};

use futures::future::join_all;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{EditorState, InputEditsEvent};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window, div,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::external_files::{ExternalFiles, ExternalFilesEvent};
use crate::localization::{tr, tr_format};
use crate::notifications::Notice;
use config::Endpoint;
use fetch::Request;

/// 読む設定の大きさの上限。編集のたびに読む。
const MAX_CONFIG: usize = 256 * 1024;

/// アプリの環境変数。空のものは、ないものとする。
fn environment(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// 開いている設定。
struct OpenConfig {
    path: PathBuf,
    editor: Entity<EditorState>,
    endpoints: Vec<Endpoint>,
    _edits: Subscription,
}

impl OpenConfig {
    fn read(&mut self, cx: &App) {
        let text = self.editor.read(cx).text();
        self.endpoints = if text.len() > MAX_CONFIG {
            Vec::new()
        } else {
            config::endpoints(&self.path, &text.to_string(), &environment)
        };
    }
}

/// プロジェクトごとの、設定とその取得。
pub struct GraphqlSchemas {
    external_files: Entity<ExternalFiles>,
    /// 制限モードでは、プロジェクトの決めた相手に何も送らないよう、案内も出さない。
    trusted: bool,
    configs: Vec<OpenConfig>,
    fetching: bool,
    _listed: Subscription,
}

impl EventEmitter<Notice> for GraphqlSchemas {}

impl GraphqlSchemas {
    pub fn new(
        external_files: Entity<ExternalFiles>,
        trusted: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        // 取得した時刻を出し直す。
        let listed = cx.subscribe(&external_files, |this, _, event, cx| {
            if matches!(event, ExternalFilesEvent::Listed) && !this.configs.is_empty() {
                cx.notify();
            }
        });
        Self {
            external_files,
            trusted,
            configs: Vec::new(),
            fetching: false,
            _listed: listed,
        }
    }

    pub fn set_trusted(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.trusted = trusted;
        cx.notify();
    }

    /// エディタで開いたファイルが GraphQL の設定なら、スキーマの在りかを読む。
    pub fn open_document(
        &mut self,
        path: &Path,
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        if !config::is_config(path) || self.config(&editor).is_some() {
            return;
        }
        let edits = cx.subscribe(&editor, |this, editor, _: &InputEditsEvent, cx| {
            if let Some(config) = this.configs.iter_mut().find(|it| it.editor == editor) {
                config.read(cx);
                cx.notify();
            }
        });
        let mut config = OpenConfig {
            path: path.to_path_buf(),
            editor,
            endpoints: Vec::new(),
            _edits: edits,
        };
        config.read(cx);
        self.configs.push(config);
        cx.notify();
    }

    pub fn close_document(&mut self, editor: &Entity<EditorState>, cx: &mut Context<Self>) {
        if self.config(editor).is_some() {
            self.configs.retain(|config| config.editor != *editor);
            cx.notify();
        }
    }

    fn config(&self, editor: &Entity<EditorState>) -> Option<&OpenConfig> {
        self.configs.iter().find(|config| config.editor == *editor)
    }

    /// `endpoint` を取得した時刻。取得していなければ `None`。
    fn fetched_at(&self, endpoint: &Endpoint, cx: &App) -> Option<String> {
        let files = self.external_files.read(cx);
        let written = files.file(&endpoint.file_name())?.written?;
        let time = Timestamp::try_from(written).ok()?;
        let time = time.to_zoned_datetime(TimeZone::system());
        Some(time.strftime("%Y/%m/%d %H:%M").to_string())
    }

    /// `editor` の上に出す案内。リモートのスキーマを書いた設定でなければ `None`。
    pub fn bar(
        this: &Entity<Self>,
        editor: &Entity<EditorState>,
        cx: &App,
    ) -> Option<impl IntoElement + use<>> {
        let schemas = this.read(cx);
        let endpoints = &schemas.config(editor)?.endpoints;
        if !schemas.trusted || endpoints.is_empty() {
            return None;
        }
        let fetched: Vec<_> = endpoints
            .iter()
            .filter_map(|endpoint| schemas.fetched_at(endpoint, cx))
            .collect();
        let status = if let [endpoint] = &endpoints[..] {
            let url = &endpoint.url;
            match fetched.first() {
                Some(time) => tr_format!(
                    "GraphQL スキーマ: {url}（{time} に取得）",
                    "GraphQL schema: {url} (fetched {time})",
                    "GraphQL 스키마: {url} ({time}에 가져옴)"
                ),
                None => tr_format!(
                    "GraphQL スキーマ: {url}（未取得）",
                    "GraphQL schema: {url} (not fetched)",
                    "GraphQL 스키마: {url} (가져오지 않음)"
                ),
            }
        } else {
            let (count, done) = (endpoints.len(), fetched.len());
            tr_format!(
                "リモートの GraphQL スキーマ {count} 件（{done} 件を取得済み）",
                "{count} remote GraphQL schemas ({done} fetched)",
                "원격 GraphQL 스키마 {count}개 ({done}개 가져옴)"
            )
        };
        let label = if schemas.fetching {
            tr!("取得中…", "Fetching…", "가져오는 중…")
        } else if fetched.is_empty() {
            tr!("スキーマを取得…", "Fetch schema…", "스키마 가져오기…")
        } else {
            tr!("スキーマを更新…", "Update schema…", "스키마 업데이트…")
        };
        let (target, editor) = (this.downgrade(), editor.clone());
        Some(
            h_flex()
                .id("graphql-schema-bar")
                .aria_label(status.clone())
                .test_support()
                .flex_none()
                .gap_2()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(div().flex_1().min_w_0().truncate().child(status))
                .child(
                    Button::new("fetch-graphql-schema")
                        .xsmall()
                        .outline()
                        .label(label)
                        .disabled(schemas.fetching)
                        .on_click(move |_, window, cx| {
                            let endpoints = target.read_with(cx, |this, _| {
                                let config = this.config(&editor)?;
                                Some(config.endpoints.clone())
                            });
                            if let Ok(Some(endpoints)) = endpoints {
                                dialog::open(target.clone(), endpoints, window, cx);
                            }
                        }),
                ),
        )
    }

    /// 利用者の確かめた `requests` を送り、届いたスキーマを `名前` の外部ファイルに置く。
    fn fetch(
        &mut self,
        requests: Vec<(Endpoint, Request)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fetching || !self.trusted {
            return;
        }
        self.fetching = true;
        cx.notify();
        let sent: Vec<_> = requests
            .into_iter()
            .map(|(endpoint, request)| {
                let sent = cx.background_spawn(async move { request.send() });
                async move { (endpoint, sent.await) }
            })
            .collect();
        cx.spawn_in(window, async move |this, cx| {
            let (mut done, mut failed) = (Vec::new(), Vec::new());
            for (endpoint, result) in join_all(sent).await {
                let name = endpoint.file_name();
                let saved = match result {
                    Ok(contents) => {
                        let saving = this.update(cx, |this, cx| {
                            let name = name.clone();
                            this.external_files
                                .update(cx, |files, cx| files.save(name, contents, cx))
                        });
                        let Ok(saving) = saving else {
                            return;
                        };
                        saving.await
                    }
                    Err(error) => Err(error.message()),
                };
                match saved {
                    Ok(()) => done.push(name),
                    Err(reason) => {
                        let url = endpoint.url;
                        failed.push(tr_format!(
                            "{url}：{reason}",
                            "{url}: {reason}",
                            "{url}: {reason}"
                        ));
                    }
                }
            }
            this.update(cx, |this, cx| {
                this.fetching = false;
                if !done.is_empty() {
                    cx.emit(Notice::success(done.join("\n")).title(tr!(
                        "スキーマを取得し、外部ファイルに置きました",
                        "Fetched the schema into external files",
                        "스키마를 가져와 외부 파일에 저장했습니다"
                    )));
                }
                if !failed.is_empty() {
                    cx.emit(Notice::error(failed.join("\n")).title(tr!(
                        "スキーマを取得できません",
                        "Couldn't fetch the schema",
                        "스키마를 가져올 수 없습니다"
                    )));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
