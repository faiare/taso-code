//! プロジェクトごとに覚える、ツールウィンドウの配置と開閉、ペインの大きさ（Git のツールウィンドウの中を含む）。

use gpui_kit::{Pixels, px};

use super::dock_sizes::DockSizes;
use super::layout::{DockSide, Placement, ToolWindowLayout};
use super::tool_window::ToolWindow;
use crate::git_log::LogPaneSizes;
use crate::project_states::{ProjectState, ProjectStateStore};

/// アプリ全体で 1 つの、プロジェクトごとのペインの状態。
pub type PaneStateStore = ProjectStateStore<SavedPanes>;

#[derive(Clone, Debug, PartialEq)]
pub struct SavedPanes {
    pub layout: ToolWindowLayout,
    pub sizes: DockSizes,
    pub log_panes: LogPaneSizes,
}

/// 開いているツールウィンドウに付ける印。
const OPEN: &str = "open";

/// アイコンを隠しているツールウィンドウに付ける印。
const HIDDEN: &str = "hidden";

/// 欄は「ツールウィンドウ・左の幅・右の幅・下の高さ・Git のブランチの幅・Git の詳細の幅」。
///
/// ツールウィンドウは `名前:辺` に、当てはまれば `:open` と `:hidden` をこの順に付け、アイコンの並び順に
/// カンマで区切る。
impl ProjectState for SavedPanes {
    const FILE_NAME: &'static str = "pane-states";
    const WHAT: &'static str = "ペインの状態";
    const FIELDS: usize = 6;

    fn serialize(&self) -> String {
        let tools: Vec<String> = self
            .layout
            .entries()
            .map(|Placement { tool, side, hidden }| {
                let mut parts = vec![tool.key(), side.key()];
                if self.layout.is_open(tool) {
                    parts.push(OPEN);
                }
                if hidden {
                    parts.push(HIDDEN);
                }
                parts.join(":")
            })
            .collect();
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            tools.join(","),
            self.sizes.get(DockSide::Left).as_f32(),
            self.sizes.get(DockSide::Right).as_f32(),
            self.sizes.get(DockSide::Bottom).as_f32(),
            self.log_panes.branches.as_f32(),
            self.log_panes.details.as_f32(),
        )
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        let &[tools, left, right, bottom, branches, details] = fields else {
            return None;
        };
        Some(Self {
            // 知らない名前は飛ばす（ほかの版のアプリが書いたかもしれない）。
            layout: ToolWindowLayout::restore(tools.split(',').filter_map(parse_tool)),
            sizes: DockSizes::from_saved(
                parse_size(left)?,
                parse_size(right)?,
                parse_size(bottom)?,
            ),
            log_panes: LogPaneSizes {
                branches: parse_size(branches)?,
                details: parse_size(details)?,
            },
        })
    }
}

/// 置き場所と、開いているか。
fn parse_tool(text: &str) -> Option<(Placement, bool)> {
    let mut parts = text.split(':');
    let tool = ToolWindow::from_key(parts.next()?)?;
    let side = DockSide::from_key(parts.next()?)?;
    let marks: Vec<_> = parts.collect();
    let hidden = marks.contains(&HIDDEN);
    Some((Placement { tool, side, hidden }, marks.contains(&OPEN)))
}

fn parse_size(text: &str) -> Option<Pixels> {
    text.parse::<f32>()
        .ok()
        .filter(|size| size.is_finite() && *size > 0.)
        .map(px)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Option<SavedPanes> {
        SavedPanes::parse(&text.split('\t').collect::<Vec<_>>())
    }

    #[test]
    fn serialize_and_parse_round_trip() {
        let mut layout = ToolWindowLayout::new(ToolWindow::DEFAULT_PLACEMENT);
        layout.move_tool(ToolWindow::Problems, DockSide::Right, None);
        layout.toggle(ToolWindow::Project);
        layout.toggle(ToolWindow::Terminal);
        let saved = SavedPanes {
            layout,
            sizes: DockSizes::from_saved(px(300.5), px(200.), px(400.)),
            log_panes: LogPaneSizes {
                branches: px(150.),
                details: px(350.5),
            },
        };

        let text = saved.serialize();
        assert_eq!(
            text,
            "project:left:open,commit:left,pull-requests:left,issues:left,external-files:left,bookmarks:left,notifications:right,\
             problems:right,git:bottom,terminal:bottom:open,run:bottom,debug:bottom,tests:bottom,usages:bottom,call-hierarchy:bottom,search:bottom,todo:bottom\t300.5\t200\t400\t150\t350.5"
        );
        assert_eq!(parse(&text), Some(saved));
    }

    #[test]
    fn parse_skips_unknown_tools_and_keeps_missing_ones_in_their_default_place() {
        let saved =
            parse("future:left:open,git:nowhere,project:right:open\t300\t200\t400\t150\t350")
                .unwrap();
        assert_eq!(
            saved.layout.side_of(ToolWindow::Project),
            Some(DockSide::Right)
        );
        assert_eq!(
            saved.layout.side_of(ToolWindow::Git),
            Some(DockSide::Bottom)
        );
        assert_eq!(saved.layout.open_tool(DockSide::Left), None);
        assert_eq!(
            saved.layout.open_tool(DockSide::Right),
            Some(ToolWindow::Project)
        );
    }

    #[test]
    fn parse_rejects_broken_sizes() {
        assert!(parse("project:left\t300\t200\t400\t150\t350").is_some());
        assert_eq!(parse("project:left\t0\t200\t400\t150\t350"), None);
        assert_eq!(parse("project:left\t300\tNaN\t400\t150\t350"), None);
        assert_eq!(parse("project:left\t300\t200\t400\t150\t"), None);
    }

    #[test]
    fn hidden_tools_are_saved_with_their_mark_after_the_open_one() {
        let mut layout = ToolWindowLayout::new(ToolWindow::DEFAULT_PLACEMENT);
        layout.hide(ToolWindow::Commit);
        layout.hide(ToolWindow::Terminal);
        layout.toggle(ToolWindow::Terminal);
        let saved = SavedPanes {
            layout,
            sizes: DockSizes::from_saved(px(300.), px(200.), px(400.)),
            log_panes: LogPaneSizes {
                branches: px(150.),
                details: px(350.),
            },
        };

        let text = saved.serialize();
        let tools: Vec<_> = text.split('\t').next().unwrap().split(',').collect();
        assert!(tools.contains(&"commit:left:hidden"), "{text}");
        assert!(tools.contains(&"terminal:bottom:open:hidden"), "{text}");
        assert!(tools.contains(&"project:left"), "{text}");
        assert_eq!(parse(&text), Some(saved));
    }
}
