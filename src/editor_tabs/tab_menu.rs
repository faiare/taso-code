//! タブの右クリックのメニュー。前面のタブでなく、右クリックしたタブに効く。

use std::path::Path;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{Action, App, ClipboardItem, Context, Window};

use super::panes::{Direction, PaneId, TabAt};
use super::{
    CloseTab, EditorTabs, EditorTabsEvent, MoveTabToNextSplit, OpenTab, SplitDown, SplitRight,
};
use crate::file_tree::reveal_label;
use crate::localization::tr;
use crate::path_location::PathLocation;

/// 右クリックしたタブを基準にした、閉じるタブの範囲。
#[derive(Clone, Copy)]
enum Closing {
    This,
    Others,
    ToTheRight,
    All,
}

impl Closing {
    fn includes(self, ix: usize, clicked: usize) -> bool {
        match self {
            Self::This => ix == clicked,
            Self::Others => ix != clicked,
            Self::ToTheRight => ix > clicked,
            Self::All => true,
        }
    }
}

impl EditorTabs {
    /// 分割 `pane` の、`ix` 番目のタブのメニューを作る。
    pub(super) fn tab_menu(
        pane: PaneId,
        cx: &Context<Self>,
    ) -> impl Fn(usize, PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let this = cx.entity().downgrade();
        move |ix, menu, _, cx| {
            let Some(this) = this.upgrade() else {
                return menu;
            };
            this.update(cx, |this, cx| {
                this.build_tab_menu(menu, TabAt { pane, ix }, cx)
            })
        }
    }

    fn build_tab_menu(&self, menu: PopupMenu, at: TabAt, cx: &mut Context<Self>) -> PopupMenu {
        let (Some(tab), Some(tabs)) = (self.tabs.get(at), self.tabs.pane(at.pane)) else {
            return menu;
        };
        let this = cx.entity().downgrade();
        let key = tab.key(cx);
        // 開いている間にタブが増減しても違うタブに効かないよう、選んだときに場所を探し直す。
        let item = |label: &'static str,
                    act: fn(&mut Self, TabAt, &mut Window, &mut Context<Self>)| {
            let (this, key) = (this.clone(), key.clone());
            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                this.update(cx, |this, cx| {
                    if let Some(at) = this.position_of_key(&key, cx) {
                        act(this, at, window, cx);
                    }
                })
                .ok();
            })
        };
        let is_last = at.ix + 1 == tabs.len();
        let menu = menu
            .item(with_key(
                item(
                    tr!("閉じる", "Close", "닫기"),
                    |this, at, window, cx| {
                        this.close_tabs(at, Closing::This, window, cx);
                    },
                ),
                CloseTab,
            ))
            .item(
                item(
                    tr!("ほかを閉じる", "Close others", "다른 탭 닫기"),
                    |this, at, window, cx| this.close_tabs(at, Closing::Others, window, cx),
                )
                .disabled(tabs.len() == 1),
            )
            .item(
                item(
                    tr!("右側を閉じる", "Close to the right", "오른쪽 탭 닫기"),
                    |this, at, window, cx| this.close_tabs(at, Closing::ToTheRight, window, cx),
                )
                .disabled(is_last),
            )
            .item(item(
                tr!("すべて閉じる", "Close all", "모두 닫기"),
                |this, at, window, cx| this.close_tabs(at, Closing::All, window, cx),
            ));
        let menu = match tab.path() {
            Some(path) => self.path_items(menu.separator(), path, cx),
            None => menu,
        };
        menu.separator()
            .item(with_key(
                item(
                    tr!("右に分割", "Split right", "오른쪽으로 분할"),
                    |this, at, window, cx| this.split_at(at, Direction::Right, window, cx),
                ),
                SplitRight,
            ))
            .item(with_key(
                item(
                    tr!("下に分割", "Split down", "아래로 분할"),
                    |this, at, window, cx| this.split_at(at, Direction::Down, window, cx),
                ),
                SplitDown,
            ))
            .item(with_key(
                item(
                    tr!("次の分割へ移す", "Move to next split", "다음 분할로 옮기기"),
                    |this, at, window, cx| {
                        this.tabs.activate(at);
                        this.move_to_next_split(window, cx);
                    },
                )
                .disabled(!self.tabs.is_split()),
                MoveTabToNextSplit,
            ))
    }

    /// ファイルのタブだけの項目。
    fn path_items(&self, menu: PopupMenu, path: &Path, cx: &Context<Self>) -> PopupMenu {
        let copy = |label, text: String| {
            PopupMenuItem::new(label).on_click(move |_, _, cx: &mut App| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            })
        };
        let menu = menu.item(copy(
            tr!("パスをコピー", "Copy path", "경로 복사"),
            path.display().to_string(),
        ));
        let menu = match self
            .root
            .as_deref()
            .and_then(|root| path.strip_prefix(root).ok())
        {
            Some(relative) => {
                let this = cx.entity().downgrade();
                let shown = path.to_path_buf();
                menu.item(copy(
                    tr!("相対パスをコピー", "Copy relative path", "상대 경로 복사"),
                    relative.display().to_string(),
                ))
                .item(
                    PopupMenuItem::new(tr!("ツリーで表示", "Show in tree", "트리에서 보기"))
                        .on_click(move |_, _, cx| {
                            let location = PathLocation::InTree(shown.clone());
                            this.update(cx, |_, cx| cx.emit(EditorTabsEvent::ShowPath(location)))
                                .ok();
                        }),
                )
            }
            None => menu,
        };
        let revealed = path.to_path_buf();
        menu.item(
            PopupMenuItem::new(reveal_label()).on_click(move |_, _, cx| cx.reveal_path(&revealed)),
        )
    }

    fn split_at(
        &mut self,
        at: TabAt,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tabs.activate(at);
        self.split(direction, window, cx);
    }

    /// `clicked` と同じ分割のタブのうち、`closing` に入るものを閉じる。未保存の変更は、1 つずつ
    /// 閉じるときと同じく、保存するか確かめる。
    fn close_tabs(
        &mut self,
        clicked: TabAt,
        closing: Closing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tabs) = self.tabs.pane(clicked.pane) else {
            return;
        };
        let front = tabs.active();
        let mut closed: Vec<(usize, String)> = tabs
            .iter()
            .map(|tab: &OpenTab| tab.key(cx))
            .enumerate()
            .filter(|(ix, _)| closing.includes(*ix, clicked.ix))
            .collect();
        let closes_front = closed.iter().any(|(ix, _)| Some(*ix) == front);
        if closes_front && matches!(closing, Closing::Others | Closing::ToTheRight) {
            self.activate(clicked, window, cx);
        }
        // 前面を最後に閉じる。先に閉じると、これから閉じるタブが次々に前面に出て、読み込まれる。
        closed.sort_by_key(|(ix, _)| Some(*ix) == front);
        for (_, key) in closed {
            if let Some(at) = self.position_of_key(&key, cx) {
                self.request_close(at, window, cx);
            }
        }
    }
}

/// キーを `action` のものとして出す。選んだときに動くのは、項目の `on_click`。
fn with_key(item: PopupMenuItem, action: impl Action) -> PopupMenuItem {
    item.action(Box::new(action))
}
