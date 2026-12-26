//! エディタと並べている間の、スクロールの同期。エディタの一番上の行が、プレビューの上に来るようにする。
//!
//! プレビューの側のスクロールは、エディタに伝えない。

use gpui_kit::component::input::EditorState;
use gpui_kit::{AppContext as _, Context, ListOffset, Task, px};
use markdown::mdast::Node;

use super::{MarkdownPreview, links};

/// 並べている間だけ持つ状態。
#[derive(Default)]
pub(super) struct Following {
    blocks: Option<Blocks>,
    /// 最後に見た、エディタの一番上の行。
    top: Option<f64>,
    /// 次に描くときに、エディタの位置に合わせるか。
    pending: bool,
    finding: Option<Task<()>>,
}

/// 本文の一番外側の要素。部品は、この順に 1 つずつリストの項目にする。
struct Blocks {
    /// 始まりの行と、終わりの次の行。
    lines: Vec<(usize, usize)>,
    /// 脚注の定義があるか。部品は、末尾にまとめて並べる。
    has_footnotes: bool,
}

impl Blocks {
    fn of(source: &str) -> Option<Self> {
        let tree = links::parse(source)?;
        let mut has_footnotes = false;
        let mut lines = Vec::new();
        for node in tree.children()? {
            if matches!(node, Node::FootnoteDefinition(_)) {
                has_footnotes = true;
                continue;
            }
            let position = node.position()?;
            lines.push((position.start.line - 1, position.end.line));
        }
        Some(Self {
            lines,
            has_footnotes,
        })
    }

    /// 部品の並べた項目の数と合うか。合わなければ、対応が分からない。
    fn matches(&self, items: usize) -> bool {
        self.lines.len() == items || (self.has_footnotes && self.lines.len() < items)
    }

    /// 行 `top` のある要素と、その中のどこか（0〜1）。
    #[allow(clippy::cast_precision_loss)] // 行数は f64 で正確に表せる。
    fn locate(&self, top: f64) -> (usize, f64) {
        let after = self
            .lines
            .partition_point(|(start, _)| *start as f64 <= top);
        let Some(ix) = after.checked_sub(1) else {
            return (0, 0.);
        };
        let (start, end) = self.lines[ix];
        let fraction = (top - start as f64) / (end - start).max(1) as f64;
        (ix, fraction.min(1.))
    }
}

/// エディタの一番上に見えている行。行の途中なら小数になる。まだ描いていなければ `None`。
fn top_line(editor: &EditorState) -> Option<f64> {
    let line_height = f64::from(editor.line_height()?.as_f32());
    let row = (-editor.scroll_y_f64() / line_height).max(0.);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0 以上の行数。
    let line = editor
        .display_map()
        .display_row_to_buffer_line(row.floor() as usize);
    #[allow(clippy::cast_precision_loss)] // 行数は f64 で正確に表せる。
    Some(line as f64 + row.fract())
}

impl MarkdownPreview {
    /// エディタと並べているかを伝える。並べている間は、エディタのスクロールに合わせる。
    pub fn set_beside_editor(&mut self, beside: bool, cx: &mut Context<Self>) {
        if self.following.is_some() == beside {
            return;
        }
        self.following = beside.then(|| Following {
            pending: true,
            ..Following::default()
        });
        // 待っていた更新は、次に描くときに済ませる。
        self.stale |= self.pause.take().is_some();
        if !self.stale {
            let text = self.editor.read(cx).value().to_string();
            self.find_blocks(text, cx);
        }
        cx.notify();
    }

    /// 並べていれば、本文 `text` の要素の行を調べ直す。
    pub(super) fn find_blocks(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(following) = &mut self.following else {
            return;
        };
        following.blocks = None;
        following.finding = Some(cx.spawn(async move |this, cx| {
            let blocks = cx.background_spawn(async move { Blocks::of(&text) }).await;
            this.update(cx, |this, cx| {
                if let Some(following) = &mut this.following {
                    following.blocks = blocks;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// エディタがスクロールしていたら、次に描くときに合わせる。
    pub(super) fn editor_changed(&mut self, cx: &mut Context<Self>) {
        let Some(following) = &mut self.following else {
            return;
        };
        let top = top_line(self.editor.read(cx));
        if following.top != top {
            following.top = top;
            following.pending = true;
            cx.notify();
        }
    }

    /// 待っていれば、エディタの位置に合わせる。部品が段落を並べ直した後に呼ぶ。
    pub(super) fn follow_editor(&mut self, cx: &mut Context<Self>) {
        let Some(following) = &mut self.following else {
            return;
        };
        let (true, Some(blocks), Some(top)) = (
            following.pending,
            &following.blocks,
            top_line(self.editor.read(cx)),
        ) else {
            return;
        };
        following.pending = false;
        let list = self.text.read(cx).list_state();
        if !blocks.matches(list.item_count()) {
            return;
        }
        let (item_ix, fraction) = blocks.locate(top);
        list.scroll_to(ListOffset {
            item_ix,
            offset_in_item: px(0.),
        });
        // 高さは、上端に出した項目から下だけ分かる。
        if let Some(bounds) = list.bounds_for_item(item_ix) {
            #[allow(clippy::cast_possible_truncation)] // 0〜1 の割合。
            let offset_in_item = bounds.size.height * fraction as f32;
            list.scroll_to(ListOffset {
                item_ix,
                offset_in_item,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Blocks;

    #[test]
    fn a_line_is_located_in_its_block() {
        let blocks = Blocks::of("# Title\n\none\ntwo\n\n```\na\nb\n```\n").unwrap();
        assert_eq!(blocks.lines, [(0, 1), (2, 4), (5, 9)]);
        assert_eq!(blocks.locate(0.), (0, 0.));
        assert_eq!(blocks.locate(2.), (1, 0.));
        assert_eq!(blocks.locate(3.), (1, 0.5));
        // 空行は、前の要素の終わり。
        assert_eq!(blocks.locate(4.5), (1, 1.));
        assert_eq!(blocks.locate(7.), (2, 0.5));
        assert_eq!(blocks.locate(100.), (2, 1.));
    }

    #[test]
    fn footnotes_are_not_counted_as_blocks() {
        let blocks = Blocks::of("a[^1]\n\n[^1]: note\n\nb\n").unwrap();
        assert_eq!(blocks.lines, [(0, 1), (4, 5)]);
        assert!(blocks.matches(3));
        assert!(!blocks.matches(1));
        assert!(!Blocks::of("a\n\nb\n").unwrap().matches(3));
        assert_eq!(Blocks::of("").unwrap().locate(0.), (0, 0.));
    }
}
