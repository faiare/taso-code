//! 比較の画面で、変更の塊か、選んだ行だけをステージする（ステージを取り消す）操作。
//!
//! 行は、行番号のクリックとドラッグで選ぶ。塊のボタンは、塊の最初の行の行番号の右に出す。

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{
    Diff, DiffEvent, DiffGutterMarker, DiffLinePosition, DiffSide, DiffState,
};
use gpui_kit::component::{Disableable as _, IconName, Sizable as _};
use gpui_kit::{App, Context, Entity, SharedString, Subscription};

use super::{Content, DiffView};
use crate::git::{PartialStage, PickedLines, Revisions, no_picked_change};
use crate::localization::tr;

/// 変更の塊。行を選んでステージできない比較では `None`。
pub(super) type Blocks = Option<Rc<[PickedLines]>>;

impl DiffView {
    /// 選んだ行をステージする、またはステージを取り消す。できなければ、その理由を返す。
    pub fn toggle_picked_lines(&mut self, cx: &mut Context<Self>) -> Result<(), &'static str> {
        let lines = self.picked_lines(cx)?;
        self.toggle_lines(lines, cx);
        Ok(())
    }

    /// 選んだ行。変更を含まなければ、その理由。
    fn picked_lines(&self, cx: &App) -> Result<PickedLines, &'static str> {
        let (Content::Diff(diff), Some(blocks)) = (&self.content, &self.blocks) else {
            return Err(not_stageable());
        };
        let range = diff
            .read(cx)
            .selected_lines()
            .filter(|range| range.side() == range.end_side())
            .ok_or_else(how_to_pick)?;
        let (first, last) = (range.start(), range.end());
        let lines = first.min(last)..first.max(last) + 1;
        let picked = match range.side() {
            DiffSide::Original => PickedLines {
                old: lines,
                new: 0..0,
            },
            DiffSide::Modified => PickedLines {
                old: 0..0,
                new: lines,
            },
        };
        let is_changed = blocks
            .iter()
            .any(|block| overlaps(&block.old, &picked.old) || overlaps(&block.new, &picked.new));
        is_changed.then_some(picked).ok_or_else(no_picked_change)
    }

    fn toggle_lines(&self, lines: PickedLines, cx: &mut Context<Self>) {
        let part = self
            .patch_hash
            .and_then(|seen| PartialStage::new(self.comparison.clone(), seen, lines));
        if let Some(part) = part {
            self.git
                .update(cx, |git, cx| {
                    git.run(crate::git::Operation::StageLines(part), cx);
                })
                .ok();
        }
    }

    fn is_unstaging(&self) -> bool {
        *self.comparison.revisions() == Revisions::Staged
    }

    /// Git の操作の実行中か。同時に 1 つしか動かせない。
    fn is_busy(&self, cx: &App) -> bool {
        self.git
            .read_with(cx, |git, _| git.running().is_some())
            .unwrap_or(true)
    }

    /// 行の選択が変わったら、見出しのボタンを描き直す。
    pub(super) fn follow_selection(
        diff: &Entity<DiffState>,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe(diff, |_, _, event: &DiffEvent, cx| {
            if matches!(event, DiffEvent::SelectionChanged(_)) {
                cx.notify();
            }
        })
    }

    /// 選んだ行のステージを切り替える、見出しのボタン。
    pub(super) fn picked_lines_button(&self, cx: &Context<Self>) -> Option<Button> {
        self.blocks.as_ref()?;
        let picked = self.picked_lines(cx);
        let (icon, label) = if self.is_unstaging() {
            (
                IconName::Minus,
                tr!(
                    "選んだ行をアンステージ",
                    "Unstage selected lines",
                    "선택한 줄 스테이지 해제"
                ),
            )
        } else {
            (
                IconName::Plus,
                tr!(
                    "選んだ行をステージ",
                    "Stage selected lines",
                    "선택한 줄 스테이지"
                ),
            )
        };
        Some(
            Button::new("toggle-picked-lines")
                .ghost()
                .xsmall()
                .icon(icon)
                .label(label)
                .tooltip(picked.as_ref().err().copied().unwrap_or(label))
                .disabled(picked.is_err() || self.is_busy(cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    // できないときは、ボタンを押せない。
                    this.toggle_picked_lines(cx).ok();
                })),
        )
    }

    /// `diff` の塊ごとに、ステージを切り替えるボタンを付ける。
    pub(super) fn with_block_buttons(&self, diff: Diff, cx: &Context<Self>) -> Diff {
        let Some(blocks) = self.blocks.clone() else {
            return diff;
        };
        let (icon, label) = if self.is_unstaging() {
            (
                IconName::Minus,
                tr!(
                    "この変更をアンステージ",
                    "Unstage this change",
                    "이 변경 사항 스테이지 해제"
                ),
            )
        } else {
            (
                IconName::Plus,
                tr!(
                    "この変更をステージ",
                    "Stage this change",
                    "이 변경 사항 스테이지"
                ),
            )
        };
        let path = SharedString::from(self.comparison.file().path().to_owned());
        let markers: Vec<_> = blocks
            .iter()
            .map(|block| {
                let position = block_start(block, &path);
                let side = match position.side() {
                    DiffSide::Original => "old",
                    DiffSide::Modified => "new",
                };
                let id = SharedString::from(format!("toggle-block:{side}:{}", position.line()));
                DiffGutterMarker::new(id, position).with_label(label)
            })
            .collect();
        let this = cx.entity().downgrade();
        let is_busy = self.is_busy(cx);
        diff.gutter_markers(markers)
            .render_gutter_marker(move |marker, _, _| {
                let block = blocks
                    .iter()
                    .find(|block| {
                        block_start(block, marker.position().path()) == *marker.position()
                    })
                    .cloned();
                let this = this.clone();
                Button::new(marker.id().clone())
                    .ghost()
                    .xsmall()
                    .icon(icon.clone())
                    .tooltip(marker.label().clone())
                    .disabled(is_busy)
                    .on_click(move |_, _, cx| {
                        if let Some(block) = block.clone() {
                            this.update(cx, |this, cx| this.toggle_lines(block, cx))
                                .ok();
                        }
                    })
            })
    }

    /// 読み直す前に見ていた行。比べる版のうち、ステージで中身の変わらない側で数える。
    pub(super) fn visible_line(&self, diff: &DiffState) -> Option<usize> {
        let side = if self.is_unstaging() {
            DiffSide::Original
        } else {
            DiffSide::Modified
        };
        diff.top_visible_line(side).map(|position| position.line())
    }

    /// 読み直した後に見せる塊。見ていた `line` より前の塊だけになったら、最後の塊。先頭の塊なら、
    /// 読み直した比較は先頭から出るので `None`。
    pub(super) fn block_to_reveal(&self, line: usize) -> Option<DiffLinePosition> {
        let blocks = self.blocks.as_ref()?;
        let at = blocks
            .iter()
            .position(|block| {
                let lines = if self.is_unstaging() {
                    &block.old
                } else {
                    &block.new
                };
                line < lines.end.max(lines.start + 1)
            })
            .unwrap_or(blocks.len().checked_sub(1)?);
        (at > 0).then(|| {
            let path = self.comparison.file().path().to_owned();
            block_start(&blocks[at], &path.into())
        })
    }
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start.max(b.start) < a.end.min(b.end)
}

/// 塊の最初の行。追加した行があれば、新しい版の行。
fn block_start(block: &PickedLines, path: &SharedString) -> DiffLinePosition {
    let (side, line) = if block.new.is_empty() {
        (DiffSide::Original, block.old.start)
    } else {
        (DiffSide::Modified, block.new.start)
    };
    DiffLinePosition::new(path.clone(), side, line)
}

/// 行を選んでいないときの知らせ。
fn how_to_pick() -> &'static str {
    tr!(
        "行番号をクリックかドラッグして、行を選んでください。",
        "Click or drag the line numbers to select lines.",
        "줄 번호를 클릭하거나 드래그하여 줄을 선택하세요."
    )
}

/// 行を選べない比較での知らせ。
fn not_stageable() -> &'static str {
    tr!(
        "この比較では、行を選んでステージできません。できるのは、コミットしていないテキストファイルの変更だけです。",
        "Lines can't be staged from this diff. Only uncommitted changes to text files can be staged by line.",
        "이 차이에서는 줄을 선택하여 스테이지할 수 없습니다. 커밋하지 않은 텍스트 파일의 변경 사항만 가능합니다."
    )
}
