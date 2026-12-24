//! コードの整形。
//!
//! プロジェクトのフォーマッタ、`.editorconfig`、標準の決まりの順に従う。フォーマッタがなければ、
//! 残りの 2 つから決めた字下げで言語サーバーに整形させ、それもできなければ空白だけを整える。

use gpui_kit::{AppContext as _, Context, Window};
use lsp_types::FormattingOptions;

use super::Workbench;
use super::refactoring::first_line;
use crate::editor_tabs::{EditorTabs, ReformatCode};
use crate::file_ops::display_name;
use crate::formatter::Formatter;
use crate::formatter::editorconfig::{self, Style};
use crate::languages;
use crate::notifications::Notice;

impl Workbench {
    /// 前面のファイルを整形する。結果はエディタの編集にするので、エディタで取り消せる。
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
        let language = languages::language_for(&path);
        let root = self.root.clone();
        // フォーマッタはプロジェクトの設定に従って動くので、制限モードでは使わない。
        let servers = self.servers();
        let search_path = servers
            .as_ref()
            .map(|servers| servers.read(cx).search_path().to_vec());
        let waiting = Self::tell_when_slow("整形しています…", window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let formatted = async {
                let (formatted, style) = cx
                    .background_spawn({
                        let (path, before) = (path.clone(), before.clone());
                        async move {
                            let formatted = search_path.and_then(|search_path| {
                                Formatter::find(&path, &root, language, &search_path)
                                    .map(|formatter| formatter.run(&path, &before, &search_path))
                            });
                            (formatted, editorconfig::style_for(&path))
                        }
                    })
                    .await;
                if let Some(formatted) = formatted {
                    return formatted;
                }
                let options = FormattingOptions {
                    tab_size: u32::try_from(style.width(tab_size.tab_size))?,
                    insert_spaces: !style.hard_tabs.unwrap_or(tab_size.hard_tabs),
                    ..FormattingOptions::default()
                };
                let asked = match &servers {
                    Some(servers) => {
                        servers.update(cx, |servers, cx| servers.format(&editor, options, cx))
                    }
                    None => None,
                };
                let answer = match asked {
                    Some(asked) => asked.await?,
                    None => None,
                };
                Ok(match answer {
                    Some(answer) => {
                        // 字下げはサーバーが決めたので、行末と最後の改行だけを揃える。
                        let style = Style {
                            hard_tabs: None,
                            ..style
                        };
                        editorconfig::tidy(&answer, &style, language)
                    }
                    None => editorconfig::tidy(&before, &style, language),
                })
            }
            .await;
            drop(waiting);
            this.update_in(cx, |this, window, cx| {
                let notice = match formatted {
                    Ok(text) => {
                        if EditorTabs::replace_text(&editor, &before, &text, window, cx) {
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
