//! ログの左に描くコミットグラフの、レーンへの割り当て。
//!
//! 新しい順に並んだコミットを上から順に見て、各行について「どのレーンに点を打つか」と
//! 「行の上半分・下半分にどのレーンからどのレーンへ線を引くか」を決める。
//! レーンは詰め直さないので、通り過ぎるだけの線はまっすぐ下へ伸びる。

/// 行の上半分（上の行から点まで）か、下半分（点から下の行まで）か。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half {
    Top,
    Bottom,
}

/// 1 本の線分。上半分なら行の上端の `from` から行の中ほどの `to` へ、
/// 下半分なら行の中ほどの `from` から行の下端の `to` へ引く。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub half: Half,
    pub from: usize,
    pub to: usize,
    /// 色の番号。描くときにパレットの数で割った余りを使う。
    pub color: usize,
}

/// 1 行ぶんのグラフ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphRow {
    /// 点を打つレーン。
    pub lane: usize,
    pub color: usize,
    pub edges: Vec<Edge>,
}

impl GraphRow {
    /// この行で使うレーンの数（点と線が収まる幅）。
    pub fn width(&self) -> usize {
        self.edges
            .iter()
            .flat_map(|edge| [edge.from, edge.to])
            .chain([self.lane])
            .max()
            .map_or(0, |max| max + 1)
    }
}

/// 次の行へ伸びている線。`oid` のコミットが現れるのを待っている。
#[derive(Clone, Debug)]
struct Lane<'a> {
    oid: &'a str,
    color: usize,
}

/// `commits`（コミットとその親。子が親より先に来る順）の各行のグラフを決める。
pub fn layout<'a, P>(commits: impl IntoIterator<Item = (&'a str, P)>) -> Vec<GraphRow>
where
    P: IntoIterator<Item = &'a str>,
{
    let mut lanes: Vec<Option<Lane<'a>>> = Vec::new();
    let mut next_color = 0;
    let mut new_color = || {
        let color = next_color;
        next_color += 1;
        color
    };
    let mut rows = Vec::new();

    for (oid, parents) in commits {
        let waiting: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(_, lane)| lane.as_ref().is_some_and(|lane| lane.oid == oid))
            .map(|(ix, _)| ix)
            .collect();
        // このコミットを待っていた最初のレーンに点を打つ。誰も待っていなければ（ブランチの先頭）空きに置く。
        let (lane, color) = match waiting.first() {
            Some(&ix) => (ix, lanes[ix].as_ref().map_or(0, |lane| lane.color)),
            None => (free_lane(&lanes, None), new_color()),
        };

        let mut edges = Vec::new();
        let mut passing = Vec::new();
        for (ix, slot) in lanes.iter().enumerate() {
            let Some(slot) = slot else { continue };
            if slot.oid == oid {
                edges.push(Edge {
                    half: Half::Top,
                    from: ix,
                    to: lane,
                    color: slot.color,
                });
            } else {
                edges.push(Edge {
                    half: Half::Top,
                    from: ix,
                    to: ix,
                    color: slot.color,
                });
                passing.push((ix, slot.color));
            }
        }
        for ix in waiting {
            lanes[ix] = None;
        }
        if lanes.len() <= lane {
            lanes.resize(lane + 1, None);
        }

        let mut parents = parents.into_iter();
        if let Some(first) = parents.next() {
            // 最初の親は同じレーンを同じ色で下へ伸ばす。
            lanes[lane] = Some(Lane { oid: first, color });
            edges.push(Edge {
                half: Half::Bottom,
                from: lane,
                to: lane,
                color,
            });
        }
        for parent in parents {
            // マージ元の親。すでに待っているレーンがあればそこへ合流し、なければ新しいレーンを開く。
            let existing = lanes
                .iter()
                .position(|slot| slot.as_ref().is_some_and(|slot| slot.oid == parent));
            let (target, target_color) = if let Some(ix) = existing {
                (ix, lanes[ix].as_ref().map_or(0, |slot| slot.color))
            } else {
                let ix = free_lane(&lanes, Some(lane));
                let color = new_color();
                if lanes.len() <= ix {
                    lanes.resize(ix + 1, None);
                }
                lanes[ix] = Some(Lane { oid: parent, color });
                (ix, color)
            };
            edges.push(Edge {
                half: Half::Bottom,
                from: lane,
                to: target,
                color: target_color,
            });
        }
        for (ix, color) in passing {
            edges.push(Edge {
                half: Half::Bottom,
                from: ix,
                to: ix,
                color,
            });
        }
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        rows.push(GraphRow { lane, color, edges });
    }
    rows
}

/// 最も左の空いたレーン。`except` は使わない。空きがなければ右端の次。
fn free_lane(lanes: &[Option<Lane<'_>>], except: Option<usize>) -> usize {
    lanes
        .iter()
        .enumerate()
        .position(|(ix, slot)| slot.is_none() && Some(ix) != except)
        .unwrap_or_else(|| lanes.len().max(except.map_or(0, |ix| ix + 1)))
}

#[cfg(test)]
mod tests {
    use super::{Edge, Half, layout};

    fn run(commits: &[(&'static str, &[&'static str])]) -> Vec<super::GraphRow> {
        layout(
            commits
                .iter()
                .map(|(oid, parents)| (*oid, parents.iter().copied())),
        )
    }

    fn top(from: usize, to: usize, color: usize) -> Edge {
        Edge {
            half: Half::Top,
            from,
            to,
            color,
        }
    }

    fn bottom(from: usize, to: usize, color: usize) -> Edge {
        Edge {
            half: Half::Bottom,
            from,
            to,
            color,
        }
    }

    #[test]
    fn a_straight_history_stays_in_one_lane() {
        let rows = run(&[("c", &["b"]), ("b", &["a"]), ("a", &[])]);
        assert!(rows.iter().all(|row| row.lane == 0 && row.color == 0));
        assert_eq!(rows[0].edges, [bottom(0, 0, 0)]);
        assert_eq!(rows[1].edges, [top(0, 0, 0), bottom(0, 0, 0)]);
        // 親のないコミットから下へは伸びない。
        assert_eq!(rows[2].edges, [top(0, 0, 0)]);
    }

    #[test]
    fn a_merge_opens_a_lane_that_joins_back_at_the_fork() {
        // m は a と f のマージ。f は a から分かれた。
        let rows = run(&[
            ("m", &["a2", "f"]),
            ("f", &["a"]),
            ("a2", &["a"]),
            ("a", &[]),
        ]);
        assert_eq!(rows[0].lane, 0);
        assert_eq!(rows[0].edges, [bottom(0, 0, 0), bottom(0, 1, 1)]);

        // f は 2 本目のレーンに、その色で並ぶ。
        assert_eq!((rows[1].lane, rows[1].color), (1, 1));
        assert_eq!(
            rows[1].edges,
            [top(0, 0, 0), top(1, 1, 1), bottom(1, 1, 1), bottom(0, 0, 0)]
        );

        assert_eq!(rows[2].lane, 0);
        // a は両方のレーンから待たれていて、2 本目の線が合流する。
        assert_eq!(rows[3].lane, 0);
        assert_eq!(rows[3].edges, [top(0, 0, 0), top(1, 0, 1)]);
        assert_eq!(rows[3].width(), 2);
    }

    #[test]
    fn separate_branch_tips_take_separate_lanes() {
        let rows = run(&[("x", &["a"]), ("y", &["a"]), ("a", &[])]);
        assert_eq!((rows[0].lane, rows[0].color), (0, 0));
        assert_eq!((rows[1].lane, rows[1].color), (1, 1));
        assert_eq!(rows[2].lane, 0);
        assert_eq!(rows[2].edges, [top(0, 0, 0), top(1, 0, 1)]);
    }

    #[test]
    fn freed_lanes_are_reused() {
        let rows = run(&[
            ("x", &["a"]),
            ("y", &["a"]),
            ("a", &["b"]),
            ("z", &["b"]),
            ("b", &[]),
        ]);
        // a の行で 2 本目のレーンが空くので、z はそこに入る。
        assert_eq!(rows[3].lane, 1);
    }

    #[test]
    fn a_merge_whose_second_parent_is_already_waited_for_joins_that_lane() {
        let rows = run(&[("t", &["f"]), ("m", &["a", "f"]), ("f", &["a"]), ("a", &[])]);
        assert_eq!(rows[1].lane, 1);
        assert!(rows[1].edges.contains(&bottom(1, 0, 0)));
    }
}
