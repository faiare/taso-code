//! ターミナルの出力の URL・パスを、⌘（macOS 以外は Ctrl）で示し・たどる処理と、右クリックのメニュー。
//!
//! パスが実在するかは、⌘ を押して乗せたときと、クリック・右クリックしたときにだけ、
//! バックグラウンドで確かめる。

use std::time::Duration;

use futures::future::{self, Either};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::{
    Action, App, AppContext as _, ClipboardItem, Context, Modifiers, Pixels, Point, Task, Window,
};

use super::emulator::{CellPosition, Span};
use super::links::{self, Link, Written};
use super::{
    Clear, Copy, CopyLink, OpenLink, Paste, SelectAll, TerminalEvent, TerminalKind, TerminalView,
    mods,
};
use crate::localization::tr;

/// 右クリックのメニューを出すのを、パスの確認のために待つ上限。
const MENU_WAIT: Duration = Duration::from_millis(300);

/// 画面に書かれている、URL かパスかもしれないもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Hit {
    Url(String, Vec<Span>),
    /// 長い順。
    Paths(Vec<(String, Vec<Span>)>),
}

impl Hit {
    fn covers(&self, cell: CellPosition) -> bool {
        let covers = |spans: &[Span]| spans.iter().any(|span| span.contains(cell));
        match self {
            Self::Url(_, spans) => covers(spans),
            Self::Paths(paths) => paths.iter().any(|(_, spans)| covers(spans)),
        }
    }
}

/// たどれることを確かめたリンク。
#[derive(Clone, Debug)]
struct Found {
    link: Link,
    spans: Vec<Span>,
}

/// ⌘ を押して乗せているセルと、そこにあるもの。
pub(super) struct Hover {
    cell: CellPosition,
    hit: Option<Hit>,
    found: Option<Found>,
    _lookup: Option<Task<()>>,
}

/// マウスの下のリンクの状態。
#[derive(Default)]
pub(super) struct LinkState {
    /// マウスの位置。ターミナルの外にあれば `None`。
    pub pointer: Option<Point<Pixels>>,
    pub hover: Option<Hover>,
    /// ⌘ を押しながら押し、まだ離していないもの。
    pub pressed: Option<Hit>,
    /// 最後に右クリックした所のリンク。
    menu: Option<Link>,
}

/// 右クリックのメニューの項目。
#[derive(Debug)]
struct MenuItem {
    label: &'static str,
    action: Box<dyn Action>,
    disabled: bool,
}

impl TerminalView {
    /// 下線で示すリンクのセル。
    pub(super) fn highlighted_link(&self) -> &[Span] {
        self.links
            .hover
            .as_ref()
            .and_then(|hover| hover.found.as_ref())
            .map_or(&[], |found| &found.spans)
    }

    /// 押しているキーで、クリックがリンクをたどるか。
    ///
    /// マウスの報告を求めるプログラムには、Ctrl を押したクリックも届ける（Shift も押せば、こちらで
    /// 受ける）。⌘ はターミナルのマウスの報告では表せないので、いつもこちらで受ける。
    pub(super) fn follows_links(&self, modifiers: Modifiers, cx: &App) -> bool {
        // Alt（Option）を合わせて押すのは、矩形の選択。
        modifiers.secondary(cx)
            && !modifiers.alt
            && (modifiers.platform || !self.reports_mouse(modifiers))
    }

    pub(super) fn reports_mouse(&self, modifiers: Modifiers) -> bool {
        self.emulator
            .reports_mouse(mods(modifiers))
            .unwrap_or(false)
    }

    fn cell_under(&self, position: Point<Pixels>) -> Option<CellPosition> {
        self.emulator.cell_at(self.grid_position(position)?)
    }

    fn hit_at(&self, cell: CellPosition) -> Option<Hit> {
        let line = self.emulator.line_at(cell).ok()??;
        let written = match self.emulator.hyperlink(&line).ok()? {
            Some((uri, range)) => links::hyperlink(&uri, range),
            None => links::find(&line.text, line.at),
        }?;
        Some(match written {
            Written::Url(url, range) => Hit::Url(url, line.spans(&range)),
            Written::Paths(paths) => Hit::Paths(
                paths
                    .into_iter()
                    .map(|(path, range)| (path, line.spans(&range)))
                    .collect(),
            ),
        })
    }

    /// `position` に書かれている、URL かパスかもしれないもの。
    pub(super) fn hit_under(&self, position: Point<Pixels>) -> Option<Hit> {
        self.hit_at(self.cell_under(position)?)
    }

    /// `hit` のたどる先を調べる。実在しないパスなら `None`。
    fn look_up(&self, hit: Hit, cx: &App) -> Task<Option<Found>> {
        let paths = match hit {
            Hit::Url(url, spans) => {
                let link = Link::Url(url);
                return Task::ready(Some(Found { link, spans }));
            }
            Hit::Paths(paths) => paths,
        };
        let working_directory = self.pty.working_directory();
        let started_in = self.launch.directory.clone();
        let root = self.launch.root.clone();
        cx.background_spawn(async move {
            let directory = working_directory().unwrap_or(started_in);
            paths.into_iter().find_map(|(path, spans)| {
                let link = Link::Path(links::locate(&path, &directory, &root)?);
                Some(Found { link, spans })
            })
        })
    }

    /// マウスかキーが動いた。`position` は、ターミナルの外なら `None`。
    pub(super) fn point_at(
        &mut self,
        position: Option<Point<Pixels>>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        self.links.pointer = position;
        let cell = position
            .filter(|_| self.follows_links(modifiers, cx))
            .and_then(|position| self.cell_under(position));
        let Some(cell) = cell else {
            self.stop_hover(cx);
            return;
        };
        let same = self.links.hover.as_ref().is_some_and(|hover| {
            let shown = self.highlighted_link();
            hover.cell == cell || shown.iter().any(|span| span.contains(cell))
        });
        if !same {
            self.start_hover(cell, cx);
        }
    }

    fn start_hover(&mut self, cell: CellPosition, cx: &mut Context<Self>) {
        let hit = self.hit_at(cell);
        let lookup = hit.clone().map(|hit| self.look_up(hit, cx));
        let task = lookup.map(|lookup| {
            cx.spawn(async move |this, cx| {
                let found = lookup.await;
                this.update(cx, |this, cx| {
                    if let Some(hover) = &mut this.links.hover {
                        hover.found = found;
                        cx.notify();
                    }
                })
                .ok();
            })
        });
        self.links.hover = Some(Hover {
            cell,
            hit,
            found: None,
            _lookup: task,
        });
        cx.notify();
    }

    pub(super) fn stop_hover(&mut self, cx: &mut Context<Self>) {
        if self.links.hover.take().is_some() {
            cx.notify();
        }
    }

    /// 出力やスクロールで画面が変わった。乗せている所の文字が変わっていれば、調べ直す。
    pub(super) fn refresh_hover(&mut self, cx: &mut Context<Self>) {
        let Some(hover) = &self.links.hover else {
            return;
        };
        let cell = hover.cell;
        if self.hit_at(cell) != hover.hit {
            self.start_hover(cell, cx);
        }
    }

    /// 押したときに `pressed` だったものの上で離したら、たどる。
    pub(super) fn release_link(
        &mut self,
        pressed: Hit,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let on_it = self
            .cell_under(position)
            .is_some_and(|cell| pressed.covers(cell));
        if !on_it {
            return;
        }
        let lookup = self.look_up(pressed, cx);
        cx.spawn(async move |this, cx| {
            if let Some(found) = lookup.await {
                this.update(cx, |this, cx| this.follow(&found.link, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn follow(&mut self, link: &Link, cx: &mut Context<Self>) {
        // ほかのアプリが前に出ると、⌘ を離したことが届かない。
        self.stop_hover(cx);
        match link {
            Link::Url(url) => cx.open_url(url),
            Link::Path(location) => cx.emit(TerminalEvent::ShowPath(location.clone())),
        }
    }

    pub(super) fn open_link(&mut self, _: &OpenLink, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(link) = self.links.menu.clone() {
            self.follow(&link, cx);
        }
    }

    pub(super) fn copy_link(&mut self, _: &CopyLink, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(link) = &self.links.menu {
            cx.write_to_clipboard(ClipboardItem::new_string(link.text()));
        }
    }

    pub(super) fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.emulator.select_all().ok();
        cx.notify();
    }

    pub(super) fn clear(&mut self, _: &Clear, _: &mut Window, cx: &mut Context<Self>) {
        self.emulator.clear().ok();
        self.refresh_hover(cx);
        self.flush(cx);
    }

    /// `position` の下にあるものを調べてから、右クリックのメニューを出す。
    pub(super) fn open_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stop_hover(cx);
        let lookup = match self.hit_under(position) {
            Some(hit) => self.look_up(hit, cx),
            None => Task::ready(None),
        };
        // 応えないディスク（切れた共有フォルダなど）のために、メニューを出せなくしない。
        let timeout = cx.background_executor().timer(MENU_WAIT);
        cx.spawn_in(window, async move |this, cx| {
            let found = match future::select(lookup, timeout).await {
                Either::Left((found, _)) => found,
                Either::Right(_) => None,
            };
            this.update_in(cx, |this, window, cx| {
                this.links.menu = found.map(|found| found.link);
                let menu = this
                    .menu_items()
                    .into_iter()
                    .fold(NativeMenu::new(), |menu, item| match item {
                        Some(item) => {
                            menu.menu_with_disabled(item.label, item.disabled, item.action)
                        }
                        None => menu.separator(),
                    });
                menu.show(position, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// 右クリックのメニューの項目。区切りは `None`。
    fn menu_items(&self) -> Vec<Option<MenuItem>> {
        let item = |label, action, disabled| {
            Some(MenuItem {
                label,
                action,
                disabled,
            })
        };
        let mut items = match &self.links.menu {
            Some(Link::Url(_)) => vec![
                item(
                    tr!("リンクを開く", "Open link", "링크 열기"),
                    Box::new(OpenLink),
                    false,
                ),
                item(
                    tr!("リンクをコピー", "Copy link", "링크 복사"),
                    Box::new(CopyLink),
                    false,
                ),
                None,
            ],
            Some(Link::Path(location)) => vec![
                item(location.show_label(), Box::new(OpenLink), false),
                item(
                    tr!("パスをコピー", "Copy path", "경로 복사"),
                    Box::new(CopyLink),
                    false,
                ),
                None,
            ],
            None => Vec::new(),
        };
        items.push(item(
            tr!("コピー", "Copy", "복사"),
            Box::new(Copy),
            !self.emulator.has_selection(),
        ));
        if self.launch.kind == TerminalKind::Shell {
            items.push(item(
                tr!("貼り付け", "Paste", "붙여넣기"),
                Box::new(Paste),
                self.exit.is_some(),
            ));
        }
        items.push(item(
            tr!("すべて選択", "Select all", "모두 선택"),
            Box::new(SelectAll),
            false,
        ));
        items.push(None);
        items.push(item(
            tr!("消去", "Clear", "지우기"),
            Box::new(Clear),
            self.emulator.is_full_screen(),
        ));
        items
    }
}

/// メニューは OS が描き、テストのウィンドウには出ないので、項目を確かめる。
#[cfg(test)]
impl TerminalView {
    /// 見えている画面で、最後に `text` が始まるセル（打った行でなく、その出力）の中央。
    pub fn position_of(&mut self, text: &str) -> Option<Point<Pixels>> {
        let layout = self.layout?;
        let (cols, rows) = self.emulator.size().ok()?;
        let cell = (0..rows)
            .flat_map(|row| (0..cols).map(move |col| CellPosition { col, row }))
            .rfind(|cell| {
                let line = self.emulator.line_at(*cell).ok().flatten();
                line.is_some_and(|line| line.text[line.at..].starts_with(text))
            })?;
        let offset = gpui_kit::point(
            layout.cell.width * (f32::from(cell.col) + 0.5),
            layout.cell.height * (f32::from(cell.row) + 0.5),
        );
        Some(layout.origin + offset)
    }

    /// 最後に右クリックした所のメニューの、選べる項目。
    pub fn enabled_menu_labels(&self) -> Vec<&'static str> {
        self.menu_items()
            .into_iter()
            .flatten()
            .filter(|item| !item.disabled)
            .map(|item| item.label)
            .collect()
    }

    pub fn has_highlighted_link(&self) -> bool {
        !self.highlighted_link().is_empty()
    }
}
