//! コードの整形。
//!
//! 設定の順（既定では、プロジェクトのフォーマッタ、言語サーバー、空白だけを整える）に、使える手段を
//! 探す。言語サーバーに渡す字下げと空白の整え方は、`.editorconfig`、標準の決まりの順に従う。
//! 選択があれば、同じ手段で選択範囲だけを整形する。その手段が範囲を指定できなければ、全体の整形や
//! 別の手段に切り替えず、知らせる。

use std::ops::Range;
use std::path::PathBuf;

use anyhow::{Result, bail, ensure};
use gpui_kit::component::input::{EditorState, TabSize};
use gpui_kit::{AppContext as _, AsyncWindowContext, Context, Entity, Window};
use lsp_types::FormattingOptions;

use super::Workbench;
use super::refactoring::first_line;
use crate::editing::reformat::{follow, stays_near, targets};
use crate::editor_tabs::{EditorTabs, ReformatCode};
use crate::file_ops::display_name;
use crate::formatter::editorconfig::{self, Style};
use crate::formatter::{Formatter, Tool};
use crate::localization::{tr, tr_format};
use crate::lsp::LanguageServers;
use crate::notifications::Notice;
use crate::settings::Settings;
use crate::settings::formatting::Method;

impl Workbench {
    /// 前面のファイルか、その選択範囲を整形する。結果はエディタの編集にするので、エディタで取り消せる。
    pub(super) fn reformat_code(
        &mut self,
        _: &ReformatCode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = self.editor.read(cx).active_editor();
        let selections = editor.map(|editor| editor.read(cx).selections());
        let selections = selections.unwrap_or_default().into_iter();
        let selections: Vec<_> = selections.map(|(range, _)| range).collect();
        self.reformat(&selections, window, cx);
    }

    /// 前面のファイルの `selections` を整形する。どれも空なら、ファイルの全体。
    pub(super) fn reformat(
        &mut self,
        selections: &[Range<usize>],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tabs = self.editor.read(cx);
        if tabs.is_active_readonly() {
            return;
        }
        let (Some(editor), Some(path), Some(tab_size), Some((language, _))) = (
            tabs.active_editor().cloned(),
            tabs.active_path().map(std::path::Path::to_path_buf),
            tabs.active_tab_size(),
            tabs.active_file_type(),
        ) else {
            return;
        };
        let before = editor.read(cx).value().to_string();
        let has_selection = selections.iter().any(|range| !range.is_empty());
        let parts = targets(&before, selections);
        if has_selection && parts.is_empty() {
            // 空白だけを選んでいる。
            return;
        }
        // すべてを選んでいれば、範囲を指定できない手段でも整形できる。
        let parts = (has_selection && !covers_everything(&before, &parts)).then_some(parts);
        // フォーマッタはプロジェクトの設定に従って動くので、制限モードでは使わない。
        let servers = self.servers();
        let request = Request {
            root: self.root.clone(),
            language,
            order: Settings::formatting_order(Some(language), cx),
            chosen: Settings::chosen_formatter(language, cx),
            search_path: servers
                .as_ref()
                .map(|servers| servers.read(cx).search_path(cx)),
            path: path.clone(),
            before: before.clone(),
            parts,
            tab_size,
        };
        let waiting = Self::tell_when_slow(
            tr!("整形しています…", "Reformatting…", "서식 지정 중…"),
            window,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let formatted = request.format(&editor, servers.as_ref(), cx).await;
            drop(waiting);
            this.update_in(cx, |this, window, cx| {
                let notice = match formatted {
                    Ok(text) => {
                        let replace = if has_selection {
                            EditorTabs::replace_text_keeping_selections
                        } else {
                            EditorTabs::replace_text
                        };
                        if replace(&editor, &before, &text, window, cx) {
                            return;
                        }
                        Notice::warning(tr!(
                            "整形している間に編集されたため、反映しませんでした。\
                                 もう一度行ってください。",
                            "The file was edited while it was being reformatted, so \
                                 nothing was changed. Try again.",
                            "서식을 지정하는 동안 파일이 편집되어 적용하지 않았습니다. \
                                 다시 시도하세요."
                        ))
                    }
                    Err(error) => Notice::error(first_line(&error)),
                };
                let name = display_name(&path);
                this.notify_user(
                    notice.title(tr_format!(
                        "{name} を整形できません",
                        "Couldn't reformat {name}",
                        "{name}의 서식을 지정할 수 없습니다"
                    )),
                    window,
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }
}

/// 整形するファイルと範囲。
#[derive(Clone)]
struct Request {
    path: PathBuf,
    root: PathBuf,
    language: &'static str,
    /// 使う手段を、試す順に並べたもの。
    order: Vec<Method>,
    /// 設定で選んだフォーマッタ。
    chosen: Option<Tool>,
    /// フォーマッタを探す場所。制限モードでは `None`。
    search_path: Option<Vec<PathBuf>>,
    before: String,
    /// 整形する範囲（バイト）。`None` なら全体。
    parts: Option<Vec<Range<usize>>>,
    tab_size: TabSize,
}

impl Request {
    /// 整形した中身。一部だけの整形で、離れた所も変わるなら誤りになる。
    async fn format(
        self,
        editor: &Entity<EditorState>,
        servers: Option<&Entity<LanguageServers>>,
        cx: &mut AsyncWindowContext,
    ) -> Result<String> {
        let style = cx
            .background_spawn({
                let path = self.path.clone();
                async move { editorconfig::style_for(&path) }
            })
            .await;
        let mut formatted = None;
        for method in &self.order {
            formatted = match method {
                Method::Formatter => {
                    let request = self.clone();
                    cx.background_spawn(async move { request.run_formatter() })
                        .await
                        .transpose()?
                }
                Method::LanguageServer => self.ask_server(&style, editor, servers, cx).await?,
                Method::Whitespace => Some(self.tidy(&self.before, self.parts.as_deref(), &style)),
            };
            if formatted.is_some() {
                break;
            }
        }
        let Some(formatted) = formatted else {
            bail!(self.nothing_to_use());
        };
        if let Some(parts) = &self.parts {
            ensure!(
                stays_near(&self.before, &formatted, parts, self.language),
                "{}",
                tr!(
                    "選択範囲から離れた所も変わるため、反映しませんでした",
                    "Nothing was changed, because code away from the selection would also be modified",
                    "선택 영역에서 떨어진 부분도 변경되므로 적용하지 않았습니다"
                )
            );
        }
        Ok(formatted)
    }

    /// プロジェクトのフォーマッタで整形する。なければ `None`。
    fn run_formatter(&self) -> Option<Result<String>> {
        let search_path = self.search_path.as_deref()?;
        let formatter = Formatter::find(
            &self.path,
            &self.root,
            self.language,
            search_path,
            self.chosen,
        )?;
        Some(match &self.parts {
            Some(parts) => formatter.run_parts(&self.path, &self.before, parts, search_path),
            None => formatter.run(&self.path, &self.before, search_path),
        })
    }

    /// 使える手段がなかった理由。
    fn nothing_to_use(&self) -> &'static str {
        if self.order.is_empty() {
            tr!(
                "設定の「コードの整形」で、この言語に使う手段がすべて外されています",
                "All reformatting methods for this language are turned off under “Code formatting” in Settings",
                "설정의 ‘코드 서식’에서 이 언어의 서식 지정 방법이 모두 해제되어 있습니다"
            )
        } else if self.search_path.is_none() {
            tr!(
                "設定の「コードの整形」で選んだ手段は、制限モードでは使えません",
                "The reformatting methods chosen under “Code formatting” in Settings are unavailable in restricted mode",
                "설정의 ‘코드 서식’에서 선택한 서식 지정 방법은 제한 모드에서 사용할 수 없습니다"
            )
        } else {
            tr!(
                "設定の「コードの整形」で選んだ手段に、いま使えるものがありません",
                "None of the reformatting methods chosen under “Code formatting” in Settings are currently available",
                "설정의 ‘코드 서식’에서 선택한 서식 지정 방법 중 현재 사용할 수 있는 것이 없습니다"
            )
        }
    }

    /// 言語サーバーに整形させる。整形できるサーバーがないか、サーバーがこのファイルを整形しなければ
    /// `None`。
    async fn ask_server(
        &self,
        style: &Style,
        editor: &Entity<EditorState>,
        servers: Option<&Entity<LanguageServers>>,
        cx: &mut AsyncWindowContext,
    ) -> Result<Option<String>> {
        let options = FormattingOptions {
            tab_size: u32::try_from(style.width(self.tab_size.tab_size))?,
            insert_spaces: !style.hard_tabs.unwrap_or(self.tab_size.hard_tabs),
            ..FormattingOptions::default()
        };
        let Some(servers) = servers else {
            return Ok(None);
        };
        // 編集されていれば、範囲がずれている。結果も反映しないので、尋ねない。
        if cx.update(|_, cx| *editor.read(cx).text() != *self.before)? {
            return Ok(Some(self.before.clone()));
        }
        let asked = servers.update(cx, |servers, cx| {
            servers.format(editor, self.parts.as_deref(), options, cx)
        });
        let answer = match asked {
            Some(asked) => asked.await?,
            None => None,
        };
        let Some(answer) = answer else {
            return Ok(None);
        };
        // 字下げはサーバーが決めたので、行末と最後の改行だけを揃える。
        let style = Style {
            hard_tabs: None,
            ..*style
        };
        let parts = self
            .parts
            .as_ref()
            .map(|parts| targets(&answer, &follow(&self.before, &answer, parts)));
        Ok(Some(self.tidy(&answer, parts.as_deref(), &style)))
    }

    fn tidy(&self, text: &str, parts: Option<&[Range<usize>]>, style: &Style) -> String {
        match parts {
            Some(parts) => editorconfig::tidy_parts(text, parts, style, self.language),
            None => editorconfig::tidy(text, style, self.language),
        }
    }
}

/// `parts` が、`text` の空白でない文字をすべて含むか。
fn covers_everything(text: &str, parts: &[Range<usize>]) -> bool {
    let trimmed = text.trim();
    matches!(parts, [part] if part.len() == trimmed.len())
}
