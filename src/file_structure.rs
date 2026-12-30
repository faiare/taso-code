//! 開いているファイルの構造（シンボルの一覧）。画面の上に重ねて出し、選んだ場所を知らせる。
//!
//! 見た目と操作は、どこでも検索（[`crate::quick_search`]）と同じ。

use std::rc::Rc;

use anyhow::Result;
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::input::{Position, RopeExt as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IndexPath, h_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Task, TestSupportExt as _, Window, assets::IconName, div, rems,
};
use lsp_types::SymbolKind;

use crate::file_symbols::{FileSymbol, FileSymbols, Row};
use crate::localization::{tr, tr_format};
use crate::search_frame;

/// 字下げする深さの上限。深い入れ子（JSON など）で、名前が枠の外に出ないようにする。
const MAX_INDENT: usize = 12;

pub enum FileStructureEvent {
    /// シンボルを選んだ。その名前の始まり。
    Chosen(Position),
    Dismiss,
}

impl EventEmitter<FileStructureEvent> for FileStructure {}

enum Found {
    Asking,
    Symbols(FileSymbols),
    /// 得られなかった理由。
    Failed(SharedString),
}

pub struct FileStructure {
    state: Entity<CommandState>,
    file_name: String,
    /// 開いたときのカーソル。
    cursor: Position,
    found: Found,
    query: String,
    rows: Rc<[Row]>,
    /// 次に描いたら選ぶ行。部品は、描いて渡した行しか選べない。
    selecting: Option<usize>,
    _asking: Task<()>,
}

impl FileStructure {
    /// `file_name` のファイルの `symbols` が届いたら、一覧を出す。
    pub fn new(
        file_name: String,
        cursor: Position,
        symbols: Task<Result<FileSymbols>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.update(cx, |state, cx| state.focus(window, cx));
        let asking = cx.spawn(async move |this, cx| {
            let found = match symbols.await {
                Ok(symbols) => Found::Symbols(symbols),
                Err(error) => Found::Failed(format!("{error:#}").into()),
            };
            this.update(cx, |this, cx| {
                this.found = found;
                this.refresh(cx);
            })
            .ok();
        });
        Self {
            state,
            file_name,
            cursor,
            found: Found::Asking,
            query: String::new(),
            rows: Rc::default(),
            selecting: None,
            _asking: asking,
        }
    }

    fn query_changed(&mut self, query: &str, cx: &mut Context<Self>) {
        query.trim().clone_into(&mut self.query);
        self.refresh(cx);
    }

    /// 打った文字に合う行にし、もっともよく合うもの（打っていなければ、カーソルのある所）を選ぶ。
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Found::Symbols(symbols) = &self.found {
            let (rows, best) = symbols.filter(&self.query);
            self.rows = rows.into();
            self.selecting = if self.query.is_empty() {
                symbols.at(symbols.text.position_to_offset(&self.cursor))
            } else {
                best
            };
        }
        cx.notify();
    }

    fn confirm(&mut self, symbol: usize, cx: &mut Context<Self>) {
        if let Found::Symbols(symbols) = &self.found
            && let Some(symbol) = symbols.symbols.get(symbol)
        {
            let position = symbols.text.offset_to_position(symbol.target);
            cx.emit(FileStructureEvent::Chosen(position));
        }
    }

    /// 出す行がないときの文。
    fn message(&self) -> SharedString {
        match &self.found {
            Found::Asking => tr!(
                "シンボルを調べています…",
                "Looking for symbols…",
                "기호를 찾는 중입니다…"
            )
            .into(),
            Found::Failed(reason) => reason.clone(),
            Found::Symbols(symbols) if symbols.symbols.is_empty() => tr!(
                "このファイルにはシンボルがありません",
                "This file has no symbols",
                "이 파일에는 기호가 없습니다"
            )
            .into(),
            Found::Symbols(_) => tr!("見つかりません", "Nothing found", "찾을 수 없습니다").into(),
        }
    }
}

/// 種類を表すアイコン。大まかに、型など・関数・値の 3 つに分ける。
fn icon(kind: SymbolKind) -> IconName {
    match kind {
        SymbolKind::FUNCTION
        | SymbolKind::METHOD
        | SymbolKind::CONSTRUCTOR
        | SymbolKind::OPERATOR
        | SymbolKind::EVENT => IconName::SquareFunction,
        SymbolKind::FILE
        | SymbolKind::MODULE
        | SymbolKind::NAMESPACE
        | SymbolKind::PACKAGE
        | SymbolKind::CLASS
        | SymbolKind::INTERFACE
        | SymbolKind::ENUM
        | SymbolKind::STRUCT
        | SymbolKind::OBJECT => IconName::Box,
        _ => IconName::Variable,
    }
}

/// `matches` でなければ、合うものの親なので、選べないように薄く出す。
fn item(symbol: &FileSymbol, matches: bool) -> CommandItem {
    let (name, detail) = (symbol.name.clone(), symbol.detail.clone());
    let icon = icon(symbol.kind);
    #[expect(clippy::cast_precision_loss, reason = "上限のある小さな数")]
    let indent = rems(symbol.depth.min(MAX_INDENT) as f32);
    CommandItem::new()
        .label(name.clone())
        .disabled(!matches)
        .child(move |_, cx| {
            h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .pl(indent)
                .child(
                    Icon::new(icon)
                        .size_4()
                        .flex_none()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(div().min_w_0().truncate().child(name.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(detail.clone()),
                )
        })
}

impl Render for FileStructure {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(row) = self.selecting.take() {
            let state = self.state.clone();
            // 部品が、この描画で渡す行を受け取った後に選ぶ。
            window.defer(cx, move |window, cx| {
                state.update(cx, |state, cx| {
                    state.set_selected_index(Some(IndexPath::new(row)), window, cx);
                });
            });
        }
        let items: Vec<_> = match &self.found {
            Found::Symbols(symbols) => self
                .rows
                .iter()
                .map(|row| item(&symbols.symbols[row.symbol], row.matches))
                .collect(),
            Found::Asking | Found::Failed(_) => Vec::new(),
        };
        let message = self.message();
        let name = &self.file_name;
        let this = cx.entity().downgrade();
        let command = Command::new(&self.state)
            .filterable(false)
            .placeholder(tr_format!(
                "{name} のシンボルを検索",
                "Search symbols in {name}",
                "{name}의 기호 검색"
            ))
            .empty(move |_, _, cx| {
                div()
                    .id("file-structure-message")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(message.clone())
                    .px_4()
                    .py_6()
                    .text_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(message.clone())
            })
            .on_query({
                let this = this.clone();
                move |query, _, cx| {
                    this.update(cx, |this, cx| this.query_changed(query, cx))
                        .ok();
                }
            })
            .on_confirm({
                let this = this.clone();
                // 選んだ番号は、このとき渡した行の番号。
                let rows = self.rows.clone();
                move |index, _, cx| {
                    if let Some(row) = rows.get(index.row) {
                        this.update(cx, |this, cx| this.confirm(row.symbol, cx))
                            .ok();
                    }
                }
            })
            .items(items);
        search_frame::overlay(
            "file-structure",
            command,
            move |_, cx| {
                this.update(cx, |_, cx| cx.emit(FileStructureEvent::Dismiss))
                    .ok();
            },
            cx,
        )
    }
}
