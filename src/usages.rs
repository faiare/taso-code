//! 使用箇所のツールウィンドウ。カーソルの位置の名前を使っている所を、ファイルごとにまとめて並べる。
//!
//! 尋ねたときの写しを出し、その後の編集には合わせない。

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::input::{EditorState, Rope, RopeExt as _};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, ScrollStrategy,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _,
    UniformListScrollHandle, Window, div, px, uniform_list,
};
use lsp_types::Position;

use crate::document;
use crate::editor_tabs::{EditorTabs, Tenure};
use crate::grouped_rows::{self, ROW_HEIGHT, file_row};
use crate::keymap;
use crate::localization::{plural, tr, tr_format};
use crate::lsp::{Encoding, LanguageServers, Reference, to_editor_position};

/// 行の文を出す長さの上限（文字）。1 行に詰めたファイルでも、一覧を軽く保つ。
const MAX_EXCERPT: usize = 200;

/// 使用箇所がこれより右にある行は、その手前から出す（文字）。
const MAX_LEAD: usize = 100;

fn hint(cx: &App) -> SharedString {
    match keymap::label("findUsages", cx) {
        Some(key) => tr_format!(
            "エディタで名前にカーソルを置いて{key} を押すと、使っている所を一覧にします",
            "Place the caret on a name in the editor and press {key} to list its usages",
            "편집기에서 이름에 커서를 두고 {key} 키를 누르면 사용 위치가 표시됩니다"
        )
        .into(),
        None => tr!(
            "エディタで名前にカーソルを置いて「使用箇所を検索」を選ぶと、\
             使っている所を一覧にします",
            "Place the caret on a name in the editor and choose “Find usages” to list its \
             usages",
            "편집기에서 이름에 커서를 두고 ‘사용 위치 찾기’를 선택하면 사용 위치가 표시됩니다"
        )
        .into(),
    }
}

/// 選んだ使用箇所へ移動する。
pub struct OpenUsage {
    pub path: PathBuf,
    pub position: Position,
    pub encoding: Encoding,
    /// ダブルクリックで選んだら、タブを残す。
    pub tenure: Tenure,
}

impl EventEmitter<OpenUsage> for Usages {}

/// 使用箇所か宣言の 1 件。
#[derive(Clone, Debug, PartialEq)]
struct Usage {
    position: Position,
    encoding: Encoding,
    is_declaration: bool,
    /// その行の文。ファイルを読めないか、位置がファイルの外なら `None`。
    line: Option<SharedString>,
}

/// 一覧の 1 行。
enum Row {
    File { path: Arc<Path>, count: usize },
    Usage { path: Arc<Path>, usage: Usage },
}

/// 1 つのファイルの答えと、開いていればエディタの本文。
struct Answered {
    path: PathBuf,
    references: Vec<Reference>,
    open_text: Option<Rope>,
}

enum State {
    /// 一覧の代わりに文を出す。
    Message(Message),
    Found {
        name: String,
        usages: usize,
        declarations: usize,
        rows: Vec<Row>,
    },
}

/// 一覧の代わりに出すこと。文は、言語が変わっても残らないよう、描くときに作る。
enum Message {
    /// 使い方。
    Hint,
    /// カーソルの位置に名前がない。
    NoName,
    /// 尋ねるサーバーがない理由。
    NoServer(String),
    Searching(String),
    Failed {
        name: String,
        reason: String,
    },
    NotFound(String),
}

impl Message {
    fn text(&self, cx: &App) -> SharedString {
        match self {
            Self::Hint => return hint(cx),
            Self::NoName => tr!(
                "カーソルの位置に、使用箇所を調べられる名前がありません",
                "There is no name at the caret to find usages of",
                "커서 위치에 사용 위치를 찾을 수 있는 이름이 없습니다"
            )
            .to_owned(),
            Self::NoServer(reason) => reason.clone(),
            Self::Searching(name) => tr_format!(
                "「{name}」の使用箇所を調べています…",
                "Finding usages of “{name}”…",
                "‘{name}’의 사용 위치를 찾는 중…"
            ),
            Self::Failed { name, reason } => tr_format!(
                "「{name}」の使用箇所を調べられません：{reason}",
                "Couldn't find usages of “{name}”: {reason}",
                "‘{name}’의 사용 위치를 찾을 수 없습니다: {reason}"
            ),
            Self::NotFound(name) => tr_format!(
                "「{name}」の使用箇所は見つかりませんでした",
                "No usages of “{name}” found",
                "‘{name}’의 사용 위치가 없습니다"
            ),
        }
        .into()
    }
}

/// 一覧の上に出す、見つけた数。
fn summary(name: &str, usages: usize, declarations: usize) -> SharedString {
    let usages_noun = plural(usages, "usage", "usages");
    let declarations_noun = plural(declarations, "declaration", "declarations");
    if declarations > 0 {
        tr_format!(
            "「{name}」の使用箇所 {usages} 件、宣言 {declarations} 件",
            "{usages} {usages_noun} and {declarations} {declarations_noun} of “{name}”",
            "‘{name}’의 사용 위치 {usages}개, 선언 {declarations}개"
        )
    } else {
        tr_format!(
            "「{name}」の使用箇所 {usages} 件",
            "{usages} {usages_noun} of “{name}”",
            "‘{name}’의 사용 위치 {usages}개"
        )
    }
    .into()
}

pub struct Usages {
    root: PathBuf,
    tabs: Entity<EditorTabs>,
    state: State,
    /// 尋ねている最中のもの。次を尋ねると捨てるので、前の遅い答えが後から出ることはない。
    search: Option<Task<()>>,
    scroll_handle: UniformListScrollHandle,
}

impl Usages {
    pub fn new(root: PathBuf, tabs: Entity<EditorTabs>) -> Self {
        Self {
            root,
            tabs,
            state: State::Message(Message::Hint),
            search: None,
            scroll_handle: UniformListScrollHandle::default(),
        }
    }

    /// `editor` のカーソルの位置の名前を使っている所を調べて、一覧に出す。
    pub fn search(
        &mut self,
        servers: &Entity<LanguageServers>,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        self.search = None;
        let symbol = match servers.read(cx).symbol_to_find(editor, cx) {
            Ok(Some(symbol)) => symbol,
            Ok(None) => {
                self.show_message(Message::NoName, cx);
                return;
            }
            Err(error) => {
                self.show_message(Message::NoServer(format!("{error:#}")), cx);
                return;
            }
        };
        let name = symbol.name.clone();
        self.show_message(Message::Searching(name.clone()), cx);
        let answer = servers.update(cx, |_, cx| LanguageServers::find_references(symbol, cx));
        self.search = Some(cx.spawn(async move |this, cx| {
            let references = match answer.await {
                Ok(references) => references,
                Err(error) => {
                    this.update(cx, |this, cx| {
                        let reason = format!("{error:#}");
                        this.show_message(Message::Failed { name, reason }, cx);
                    })
                    .ok();
                    return;
                }
            };
            let Ok(files) = this.update(cx, |this, cx| this.with_open_texts(references, cx)) else {
                return;
            };
            let rows = cx.background_spawn(async move { rows(files) }).await;
            this.update(cx, |this, cx| this.show_rows(&name, rows, cx))
                .ok();
        }));
    }

    /// 一覧を捨て、尋ねている最中なら取りやめる。
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.search = None;
        self.show_message(Message::Hint, cx);
    }

    fn show_message(&mut self, message: Message, cx: &mut Context<Self>) {
        self.state = State::Message(message);
        cx.notify();
    }

    fn show_rows(&mut self, name: &str, rows: Vec<Row>, cx: &mut Context<Self>) {
        if rows.is_empty() {
            self.show_message(Message::NotFound(name.to_owned()), cx);
            return;
        }
        let count = |declaration: bool| {
            rows.iter()
                .filter(|row| {
                    matches!(row, Row::Usage { usage, .. } if usage.is_declaration == declaration)
                })
                .count()
        };
        let (usages, declarations) = (count(false), count(true));
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        self.state = State::Found {
            name: name.to_owned(),
            usages,
            declarations,
            rows,
        };
        cx.notify();
    }

    /// 答えをファイルごとに分け、開いているファイルにはエディタの本文を添える。
    fn with_open_texts(&self, references: Vec<Reference>, cx: &Context<Self>) -> Vec<Answered> {
        let mut files: BTreeMap<PathBuf, Vec<Reference>> = BTreeMap::new();
        for reference in references {
            files
                .entry(reference.path.clone())
                .or_default()
                .push(reference);
        }
        let tabs = self.tabs.read(cx);
        files
            .into_iter()
            .map(|(path, references)| {
                let open_text = tabs
                    .editors()
                    .find(|(open, _)| *open == path)
                    .map(|(_, editor)| editor.read(cx).text().clone());
                Answered {
                    path,
                    references,
                    open_text,
                }
            })
            .collect()
    }

    fn render_rows(&self, range: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let State::Found { rows, .. } = &self.state else {
            return Vec::new();
        };
        range
            .filter_map(|ix| Some((ix, rows.get(ix)?)))
            .map(|(ix, row)| match row {
                Row::File { path, count } => file_row(row_id(ix), &self.root, path, *count, cx),
                Row::Usage { path, usage } => Self::render_usage(ix, path, usage, cx),
            })
            .collect()
    }

    fn render_usage(ix: usize, path: &Arc<Path>, usage: &Usage, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let number = usage.position.line + 1;
        let line = tr_format!("{number} 行", "line {number}", "줄 {number}");
        let declaration = usage
            .is_declaration
            .then(|| tr!("宣言", "declaration", "선언"));
        let text = usage.line.clone().unwrap_or_default();
        let label = [declaration.unwrap_or_default(), &line, &text]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(tr!("、", ", ", ", "));
        let (path, position, encoding) = (path.clone(), usage.position, usage.encoding);
        ListItem::new(row_id(ix))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .pl_6()
            .pr_2()
            .rounded_none()
            .text_sm()
            .role(Role::ListItem)
            .accessibility_label(label)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(line),
                    )
                    .children(declaration.map(|declaration| {
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.info)
                            .child(declaration)
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(theme.mono_font_family.clone())
                            .child(text),
                    ),
            )
            .on_click(cx.listener(move |_, event, _, cx| {
                cx.emit(OpenUsage {
                    tenure: Tenure::of_click(event),
                    path: path.to_path_buf(),
                    position,
                    encoding,
                });
            }))
            .into_any_element()
    }
}

fn row_id(ix: usize) -> ElementId {
    ElementId::Name(format!("usage:{ix}").into())
}

/// 一覧の代わりに出す文。
pub fn message(text: impl Into<SharedString>, cx: &gpui_kit::App) -> AnyElement {
    grouped_rows::message("usages-message", text, cx)
}

/// 一覧の行を作る。開いていないファイルを読むので、バックグラウンドで呼ぶ。
fn rows(files: Vec<Answered>) -> Vec<Row> {
    let mut rows = Vec::new();
    for file in files {
        let text = file
            .open_text
            .or_else(|| document::load(&file.path).ok().map(Rope::from));
        let usages = usages_in(&file.references, text.as_ref());
        let path: Arc<Path> = file.path.into();
        rows.push(Row::File {
            path: path.clone(),
            count: usages.len(),
        });
        rows.extend(usages.into_iter().map(|usage| Row::Usage {
            path: path.clone(),
            usage,
        }));
    }
    rows
}

/// 1 つのファイルの答えを、位置の順に並べ、同じ場所のものを 1 つにまとめる。サーバーによって列の
/// 数え方が違うので、本文があればエディタの単位に直して比べる。
fn usages_in(references: &[Reference], text: Option<&Rope>) -> Vec<Usage> {
    let mut usages: Vec<Usage> = references
        .iter()
        .map(|reference| {
            // 本文が答えより古いか新しくて、その行がないことがある。
            let text = text.filter(|text| (reference.position.line as usize) < text.lines_len());
            let (position, encoding) =
                text.map_or((reference.position, reference.encoding), |text| {
                    let position = to_editor_position(text, reference.position, reference.encoding);
                    (position, Encoding::Utf32)
                });
            Usage {
                position,
                encoding,
                is_declaration: reference.is_declaration,
                line: text.map(|text| excerpt(text, position).into()),
            }
        })
        .collect();
    usages.sort_by_key(|usage| usage.position);
    usages.dedup_by(|later, kept| {
        let same = later.position == kept.position && later.encoding == kept.encoding;
        if same {
            kept.is_declaration |= later.is_declaration;
        }
        same
    });
    usages
}

/// `position` の行を、字下げを除いて、長すぎれば使用箇所のあたりだけにしたもの。
pub fn excerpt(text: &Rope, position: Position) -> String {
    let line = text.slice_line(position.line as usize);
    let column = position.character as usize;
    let indent = line.chars().take_while(|ch| ch.is_whitespace()).count();
    let (start, mark) = if column > indent + MAX_LEAD {
        (column - MAX_LEAD / 2, "…")
    } else {
        (indent, "")
    };
    let mut chars = line.chars().skip(start);
    let shown: String = chars.by_ref().take(MAX_EXCERPT).collect();
    let rest = if chars.next().is_some() { "…" } else { "" };
    format!("{mark}{}{rest}", shown.trim_end())
}

impl Render for Usages {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (summary, count) = match &self.state {
            State::Message(shown) => return message(shown.text(cx), cx),
            State::Found {
                name,
                usages,
                declarations,
                rows,
            } => (summary(name, *usages, *declarations), rows.len()),
        };
        v_flex()
            .size_full()
            .child(
                div()
                    .id("usages-summary")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(summary.clone())
                    .flex_none()
                    .px_2()
                    .pb_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(summary),
            )
            .child(
                div()
                    .id("usages-list")
                    .role(Role::List)
                    .aria_label(tr!("使用箇所", "Usages", "사용 위치"))
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "usage-rows",
                            count,
                            cx.processor(|this, range: Range<usize>, _, cx| {
                                this.render_rows(range, cx)
                            }),
                        )
                        .size_full()
                        .track_scroll(&self.scroll_handle),
                    )
                    .vertical_scrollbar(&self.scroll_handle),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
