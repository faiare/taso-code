//! ツールウィンドウをどの辺に置き、どれを開いているかを表す状態。
//!
//! `JetBrains` 系 IDE と同じく、1 つの辺に開けるツールウィンドウは 1 つだけ。

use super::tool_window::ToolWindow;

/// ツールウィンドウを置ける場所。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockSide {
    Left,
    Right,
    Bottom,
}

impl DockSide {
    pub const ALL: [Self; 3] = [Self::Left, Self::Right, Self::Bottom];

    /// `ElementId` と保存に使う、辺ごとに一意な名前。
    pub fn key(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Bottom => "bottom",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|side| side.key() == key)
    }

    pub fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Right => 1,
            Self::Bottom => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolWindowLayout {
    /// アイコンを並べる順。辺ごとの並びはこの順を辺で絞り込んだもの。
    entries: Vec<(ToolWindow, DockSide)>,
    /// 辺ごとに開いているツールウィンドウ。添字は `DockSide::index`。
    open: [Option<ToolWindow>; 3],
}

impl ToolWindowLayout {
    /// `entries` の順にアイコンを並べ、どれも閉じた状態で作る。
    pub fn new(entries: impl IntoIterator<Item = (ToolWindow, DockSide)>) -> Self {
        Self {
            entries: entries.into_iter().collect(),
            open: [None; 3],
        }
    }

    /// 覚えておいた「ツールウィンドウ・置き場所・開いているか」の並びから作る。
    ///
    /// 重複は先のものを残し、並びにないツールウィンドウは既定の辺の末尾に閉じて置く。
    /// 1 つの辺で 2 つ以上が開いていれば、最初のものだけを開く。
    pub fn restore(saved: impl IntoIterator<Item = (ToolWindow, DockSide, bool)>) -> Self {
        let mut layout = Self::new([]);
        for (tool, side, open) in saved {
            if layout.side_of(tool).is_some() {
                continue;
            }
            layout.entries.push((tool, side));
            if open {
                layout.open[side.index()].get_or_insert(tool);
            }
        }
        for (tool, side) in ToolWindow::DEFAULT_PLACEMENT {
            if layout.side_of(tool).is_none() {
                layout.entries.push((tool, side));
            }
        }
        layout
    }

    /// すべてのツールウィンドウと置き場所。アイコンを並べる順。
    pub fn entries(&self) -> impl Iterator<Item = (ToolWindow, DockSide)> + '_ {
        self.entries.iter().copied()
    }

    pub fn tools(&self, side: DockSide) -> impl Iterator<Item = ToolWindow> + '_ {
        self.entries
            .iter()
            .filter(move |(_, s)| *s == side)
            .map(|(tool, _)| *tool)
    }

    pub fn side_of(&self, tool: ToolWindow) -> Option<DockSide> {
        self.entries
            .iter()
            .find(|(t, _)| *t == tool)
            .map(|(_, side)| *side)
    }

    pub fn open_tool(&self, side: DockSide) -> Option<ToolWindow> {
        self.open[side.index()]
    }

    pub fn is_open(&self, tool: ToolWindow) -> bool {
        DockSide::ALL
            .iter()
            .any(|side| self.open_tool(*side) == Some(tool))
    }

    /// 開いていれば閉じ、閉じていれば開く。同じ辺で開いていた別のツールウィンドウは閉じる。
    pub fn toggle(&mut self, tool: ToolWindow) {
        let Some(side) = self.side_of(tool) else {
            return;
        };
        let slot = &mut self.open[side.index()];
        *slot = if *slot == Some(tool) {
            None
        } else {
            Some(tool)
        };
    }

    /// `tool` を `side` へ移し、`before` の直前に並べる（`None` なら末尾）。
    ///
    /// 開いていたツールウィンドウは移した先でも開いたままにし、
    /// 移した先で開いていた別のツールウィンドウは閉じる。
    pub fn move_tool(&mut self, tool: ToolWindow, side: DockSide, before: Option<ToolWindow>) {
        if before == Some(tool) {
            return;
        }
        let Some(from) = self.entries.iter().position(|(t, _)| *t == tool) else {
            return;
        };
        let (_, old_side) = self.entries.remove(from);

        let to = before
            .and_then(|b| self.entries.iter().position(|(t, s)| *t == b && *s == side))
            .unwrap_or_else(|| self.insert_end(side));
        self.entries.insert(to, (tool, side));

        if old_side != side && self.open[old_side.index()] == Some(tool) {
            self.open[old_side.index()] = None;
            self.open[side.index()] = Some(tool);
        }
    }

    /// `side` の最後のアイコンの直後。`side` が空なら全体の末尾。
    fn insert_end(&self, side: DockSide) -> usize {
        self.entries
            .iter()
            .rposition(|(_, s)| *s == side)
            .map_or(self.entries.len(), |last| last + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ToolWindow::{Notifications, Problems, Project, Terminal};

    fn layout() -> ToolWindowLayout {
        ToolWindowLayout::new([
            (Project, DockSide::Left),
            (Notifications, DockSide::Right),
            (Terminal, DockSide::Bottom),
            (Problems, DockSide::Bottom),
        ])
    }

    fn tools(layout: &ToolWindowLayout, side: DockSide) -> Vec<ToolWindow> {
        layout.tools(side).collect()
    }

    #[test]
    fn starts_with_every_side_closed() {
        let layout = layout();
        for side in DockSide::ALL {
            assert_eq!(layout.open_tool(side), None);
        }
    }

    #[test]
    fn restore_keeps_the_order_and_what_was_open() {
        let mut layout = ToolWindowLayout::new(ToolWindow::DEFAULT_PLACEMENT);
        layout.move_tool(Problems, DockSide::Bottom, Some(Terminal));
        layout.move_tool(Project, DockSide::Right, None);
        layout.toggle(Problems);
        layout.toggle(Project);

        let saved: Vec<_> = layout
            .entries()
            .map(|(tool, side)| (tool, side, layout.is_open(tool)))
            .collect();
        assert_eq!(ToolWindowLayout::restore(saved), layout);
    }

    #[test]
    fn restore_repairs_duplicates_missing_tools_and_two_open_on_a_side() {
        let layout = ToolWindowLayout::restore([
            (Terminal, DockSide::Bottom, true),
            (Problems, DockSide::Bottom, true),
            (Terminal, DockSide::Left, true),
        ]);
        assert_eq!(layout.open_tool(DockSide::Bottom), Some(Terminal));
        assert_eq!(layout.open_tool(DockSide::Left), None);
        assert_eq!(
            tools(&layout, DockSide::Bottom),
            [
                Terminal,
                Problems,
                ToolWindow::Git,
                ToolWindow::Run,
                ToolWindow::Debug,
                ToolWindow::Tests,
                ToolWindow::Usages,
                ToolWindow::Calls,
                ToolWindow::Search,
                ToolWindow::Todo
            ]
        );
        // 後から足したツールウィンドウは、前に保存した配置にも出る。
        assert_eq!(
            tools(&layout, DockSide::Left),
            [
                Project,
                ToolWindow::Commit,
                ToolWindow::PullRequests,
                ToolWindow::Issues,
                ToolWindow::ExternalFiles,
                ToolWindow::Bookmarks
            ]
        );
        assert_eq!(tools(&layout, DockSide::Right), [Notifications]);
    }

    #[test]
    fn toggle_opens_then_closes() {
        let mut layout = layout();
        layout.toggle(Project);
        assert_eq!(layout.open_tool(DockSide::Left), Some(Project));
        assert!(layout.is_open(Project));

        layout.toggle(Project);
        assert_eq!(layout.open_tool(DockSide::Left), None);
        assert!(!layout.is_open(Project));
    }

    #[test]
    fn toggle_switches_the_open_tool_on_the_same_side() {
        let mut layout = layout();
        layout.toggle(Terminal);
        layout.toggle(Problems);
        assert_eq!(layout.open_tool(DockSide::Bottom), Some(Problems));
        assert!(!layout.is_open(Terminal));
    }

    #[test]
    fn toggle_leaves_other_sides_alone() {
        let mut layout = layout();
        layout.toggle(Project);
        layout.toggle(Terminal);
        assert_eq!(layout.open_tool(DockSide::Left), Some(Project));
        assert_eq!(layout.open_tool(DockSide::Bottom), Some(Terminal));
    }

    #[test]
    fn move_to_another_side_appends_by_default() {
        let mut layout = layout();
        layout.move_tool(Terminal, DockSide::Right, None);
        assert_eq!(tools(&layout, DockSide::Right), [Notifications, Terminal]);
        assert_eq!(tools(&layout, DockSide::Bottom), [Problems]);
        assert_eq!(layout.side_of(Terminal), Some(DockSide::Right));
    }

    #[test]
    fn move_before_a_tool_inserts_ahead_of_it() {
        let mut layout = layout();
        layout.move_tool(Problems, DockSide::Bottom, Some(Terminal));
        assert_eq!(tools(&layout, DockSide::Bottom), [Problems, Terminal]);

        layout.move_tool(Project, DockSide::Bottom, Some(Terminal));
        assert_eq!(
            tools(&layout, DockSide::Bottom),
            [Problems, Project, Terminal]
        );
        assert_eq!(tools(&layout, DockSide::Left), []);
    }

    #[test]
    fn move_before_a_tool_on_another_side_appends() {
        let mut layout = layout();
        layout.move_tool(Project, DockSide::Right, Some(Terminal));
        assert_eq!(tools(&layout, DockSide::Right), [Notifications, Project]);
    }

    #[test]
    fn move_to_an_empty_side() {
        let mut layout = layout();
        layout.move_tool(Project, DockSide::Right, None);
        layout.move_tool(Notifications, DockSide::Left, None);
        assert_eq!(tools(&layout, DockSide::Left), [Notifications]);
        assert_eq!(tools(&layout, DockSide::Right), [Project]);
    }

    #[test]
    fn move_before_itself_changes_nothing() {
        let mut layout = layout();
        layout.move_tool(Terminal, DockSide::Bottom, Some(Terminal));
        assert_eq!(tools(&layout, DockSide::Bottom), [Terminal, Problems]);
    }

    #[test]
    fn moved_open_tool_stays_open_and_replaces_the_target() {
        let mut layout = layout();
        layout.toggle(Project);
        layout.toggle(Notifications);
        layout.move_tool(Project, DockSide::Right, None);
        assert_eq!(layout.open_tool(DockSide::Left), None);
        assert_eq!(layout.open_tool(DockSide::Right), Some(Project));
        assert!(!layout.is_open(Notifications));
    }

    #[test]
    fn moving_a_closed_tool_keeps_the_target_open_tool() {
        let mut layout = layout();
        layout.toggle(Notifications);
        layout.move_tool(Project, DockSide::Right, None);
        assert_eq!(layout.open_tool(DockSide::Right), Some(Notifications));
    }

    #[test]
    fn reordering_within_a_side_keeps_it_open() {
        let mut layout = layout();
        layout.toggle(Problems);
        layout.move_tool(Problems, DockSide::Bottom, Some(Terminal));
        assert_eq!(layout.open_tool(DockSide::Bottom), Some(Problems));
    }
}
