//! コードの整形。
//!
//! プロジェクトのフォーマッタ、`.editorconfig`、標準の決まりの順に従う。フォーマッタがなければ、
//! 残りの 2 つから決めた字下げで言語サーバーに整形させ、それもできなければ空白だけを整える。
//! 選択があれば、同じ手段で選択範囲だけを整形する。その手段が範囲を指定できなければ、全体の整形や
//! 別の手段に切り替えず、知らせる。

use std::ops::Range;
use std::path::PathBuf;

use anyhow::{Result, ensure};
use gpui_kit::component::input::{EditorState, TabSize};
use gpui_kit::{AppContext as _, AsyncWindowContext, Context, Entity, Window};
use lsp_types::FormattingOptions;

use super::Workbench;
use super::refactoring::first_line;
use crate::editing::reformat::{follow, stays_near, targets};
use crate::editor_tabs::{EditorTabs, ReformatCode};
use crate::file_ops::display_name;
use crate::formatter::Formatter;
use crate::formatter::editorconfig::{self, Style};
use crate::languages;
use crate::lsp::LanguageServers;
use crate::notifications::Notice;

impl Workbench {
    /// 前面のファイルか、その選択範囲を整形する。結果はエディタの編集にするので、エディタで取り消せる。
    pub(super) fn reformat_code(
        &mut self,
        _: &ReformatCode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tabs = self.editor.read(cx);
        let (Some(editor), Some(path), Some(tab_size)) = (
            tabs.active_editor().cloned(),
            tabs.active_path().map(std::path::Path::to_path_buf),
            tabs.active_tab_size(),
        ) else {
            return;
        };
        let before = editor.read(cx).value().to_string();
        let selections: Vec<_> = editor
            .read(cx)
            .selections()
            .into_iter()
            .map(|(range, _)| range)
            .collect();
        let has_selection = selections.iter().any(|range| !range.is_empty());
        let parts = targets(&before, &selections);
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
            language: languages::language_for(&path),
            search_path: servers
                .as_ref()
                .map(|servers| servers.read(cx).search_path().to_vec()),
            path: path.clone(),
            before: before.clone(),
            parts,
            tab_size,
        };
        let waiting = Self::tell_when_slow("整形しています…", window, cx);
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
                        Notice::warning(
                            "整形している間に編集されたため、反映しませんでした。もう一度行ってください。",
                        )
                    }
                    Err(error) => Notice::error(first_line(&error)),
                };
                this.notify_user(
                    notice.title(format!("{} を整形できません", display_name(&path))),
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
        let (formatted, style) = cx
            .background_spawn({
                let request = self.clone();
                async move {
                    let formatted = request.run_formatter();
                    (formatted, editorconfig::style_for(&request.path))
                }
            })
            .await;
        let formatted = match formatted {
            Some(formatted) => formatted?,
            None => {
                self.format_without_formatter(&style, editor, servers, cx)
                    .await?
            }
        };
        if let Some(parts) = &self.parts {
            ensure!(
                stays_near(&self.before, &formatted, parts, self.language),
                "選択範囲から離れた所も変わるため、反映しませんでした"
            );
        }
        Ok(formatted)
    }

    /// プロジェクトのフォーマッタで整形する。なければ `None`。
    fn run_formatter(&self) -> Option<Result<String>> {
        let search_path = self.search_path.as_deref()?;
        let formatter = Formatter::find(&self.path, &self.root, self.language, search_path)?;
        Some(match &self.parts {
            Some(parts) => formatter.run_parts(&self.path, &self.before, parts, search_path),
            None => formatter.run(&self.path, &self.before, search_path),
        })
    }

    /// 言語サーバーに整形させる。できなければ、空白だけを整える。
    async fn format_without_formatter(
        &self,
        style: &Style,
        editor: &Entity<EditorState>,
        servers: Option<&Entity<LanguageServers>>,
        cx: &mut AsyncWindowContext,
    ) -> Result<String> {
        let options = FormattingOptions {
            tab_size: u32::try_from(style.width(self.tab_size.tab_size))?,
            insert_spaces: !style.hard_tabs.unwrap_or(self.tab_size.hard_tabs),
            ..FormattingOptions::default()
        };
        let asked = servers.and_then(|servers| {
            servers.update(cx, |servers, cx| {
                // 編集されていれば、範囲がずれている。結果も反映しない。
                if *editor.read(cx).text() != *self.before {
                    return None;
                }
                servers.format(editor, self.parts.as_deref(), options, cx)
            })
        });
        let answer = match asked {
            Some(asked) => asked.await?,
            None => None,
        };
        let Some(answer) = answer else {
            return Ok(self.tidy(&self.before, self.parts.as_deref(), style));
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
        Ok(self.tidy(&answer, parts.as_deref(), &style))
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
