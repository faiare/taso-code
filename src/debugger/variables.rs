//! 止まっているフレームの変数の木。中は、開いたときだけアダプタに尋ねる。
//!
//! 開いた所は名前の並びで覚え、ステップで進んでも、同じ名前のものを開いたままにする。

use std::collections::HashSet;

use anyhow::Result;
use gpui_kit::{Context, Entity, Task, WeakEntity};

use super::protocol::{Scope, Variable};
use super::session::{Session, ThreadKey};

/// 根から見た、名前の並び。
type NamePath = Vec<String>;

enum Children {
    /// 開いたことがない。
    Unknown,
    Loading,
    Failed(String),
    Known(Vec<Node>),
}

struct Node {
    name: String,
    /// スコープなら `None`。
    value: Option<String>,
    kind: Option<String>,
    /// 0 なら、中がない。
    reference: i64,
    is_open: bool,
    children: Children,
}

impl Node {
    fn scope(scope: Scope) -> Self {
        Self {
            name: scope.name,
            value: None,
            kind: None,
            reference: scope.variables_reference,
            is_open: false,
            children: Children::Unknown,
        }
    }

    fn variable(variable: Variable) -> Self {
        Self {
            name: variable.name,
            value: Some(variable.value),
            kind: variable.kind,
            reference: variable.variables_reference,
            is_open: false,
            children: Children::Unknown,
        }
    }
}

/// 画面に出す 1 行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VariableRow {
    Item {
        depth: usize,
        name: String,
        value: Option<String>,
        kind: Option<String>,
        /// 開けるなら、開いているか。
        open: Option<bool>,
    },
    Loading {
        depth: usize,
    },
    Failed {
        depth: usize,
        message: String,
    },
}

struct Source {
    session: WeakEntity<Session>,
    thread: ThreadKey,
}

#[derive(Default)]
pub struct Variables {
    source: Option<Source>,
    scopes: Vec<Node>,
    /// 取れなかった理由。
    error: Option<String>,
    opened: HashSet<NamePath>,
    /// 利用者が閉じたスコープ。初めは開いて見せるので、閉じたことを覚える。
    closed: HashSet<String>,
    rows: Vec<VariableRow>,
    /// 行ごとの、根から見た番号の並び。
    addresses: Vec<Vec<usize>>,
    /// 見せるフレームを変えるたびに増やし、前のフレームの答えを捨てる。
    generation: u64,
    loading: Option<Task<()>>,
}

impl Variables {
    pub fn rows(&self) -> &[VariableRow] {
        &self.rows
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// `session` の、止まっている `thread` の `frame` の変数を見せる。答えが届くまでは、
    /// 前のものを出しておく（ステップのたびに、ちらつかせない）。
    pub fn show(
        &mut self,
        session: &Entity<Session>,
        thread: ThreadKey,
        frame: i64,
        cx: &mut Context<Self>,
    ) {
        self.generation += 1;
        let scopes = session.update(cx, |session, cx| session.scopes(thread, frame, cx));
        let source = Source {
            session: session.downgrade(),
            thread,
        };
        self.loading = Some(cx.spawn(async move |this, cx| {
            let scopes = scopes.await;
            this.update(cx, |this, cx| this.show_scopes(source, scopes, cx))
                .ok();
        }));
    }

    fn show_scopes(&mut self, source: Source, scopes: Result<Vec<Scope>>, cx: &mut Context<Self>) {
        self.source = Some(source);
        self.error = None;
        self.scopes.clear();
        match scopes {
            Ok(scopes) => {
                for (ix, scope) in scopes.into_iter().enumerate() {
                    // 時間のかかるスコープは、利用者が開いたことがあるときだけ開く。
                    let path = vec![scope.name.clone()];
                    let open = self.opened.contains(&path)
                        || ix == 0 && !scope.expensive && !self.closed.contains(&scope.name);
                    self.scopes.push(Node::scope(scope));
                    if open {
                        self.open(&[ix], cx);
                    }
                }
            }
            Err(error) => self.error = Some(error.to_string()),
        }
        self.changed(cx);
    }

    /// もう止まっていないので、何も見せない。
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.source = None;
        self.loading = None;
        self.error = None;
        self.scopes.clear();
        self.changed(cx);
    }

    fn node_mut(&mut self, address: &[usize]) -> Option<&mut Node> {
        let (first, rest) = address.split_first()?;
        let mut node = self.scopes.get_mut(*first)?;
        for ix in rest {
            let Children::Known(children) = &mut node.children else {
                return None;
            };
            node = children.get_mut(*ix)?;
        }
        Some(node)
    }

    fn name_path(&self, address: &[usize]) -> NamePath {
        let mut nodes = &self.scopes;
        let mut path = Vec::new();
        for ix in address {
            let Some(node) = nodes.get(*ix) else {
                break;
            };
            path.push(node.name.clone());
            let Children::Known(children) = &node.children else {
                break;
            };
            nodes = children;
        }
        path
    }

    /// `row` 番目の行を開閉する。
    pub fn toggle(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(address) = self.addresses.get(row).cloned() else {
            return;
        };
        let path = self.name_path(&address);
        let Some(node) = self.node_mut(&address).filter(|node| node.reference != 0) else {
            return;
        };
        if node.is_open {
            node.is_open = false;
            self.opened.remove(&path);
            if let [scope] = &path[..] {
                self.closed.insert(scope.clone());
            }
        } else {
            if let [scope] = &path[..] {
                self.closed.remove(scope);
            }
            self.opened.insert(path);
            self.open(&address, cx);
        }
        self.changed(cx);
    }

    /// `address` を開き、中を知らなければ尋ねる。
    fn open(&mut self, address: &[usize], cx: &mut Context<Self>) {
        let Some(node) = self.node_mut(address) else {
            return;
        };
        node.is_open = true;
        if !matches!(node.children, Children::Unknown | Children::Failed(_)) {
            return;
        }
        node.children = Children::Loading;
        let reference = node.reference;
        let Some(source) = &self.source else {
            return;
        };
        let thread = source.thread;
        let Ok(answer) = source
            .session
            .update(cx, |session, cx| session.variables(thread, reference, cx))
        else {
            return;
        };
        let generation = self.generation;
        let address = address.to_vec();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.show_children(&address, answer, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn show_children(
        &mut self,
        address: &[usize],
        answer: Result<Vec<Variable>>,
        cx: &mut Context<Self>,
    ) {
        let path = self.name_path(address);
        let Some(node) = self.node_mut(address) else {
            return;
        };
        let children: Vec<Node> = match answer {
            Ok(variables) => variables.into_iter().map(Node::variable).collect(),
            Err(error) => {
                node.children = Children::Failed(error.to_string());
                self.changed(cx);
                return;
            }
        };
        let openable: Vec<(usize, NamePath)> = children
            .iter()
            .enumerate()
            .filter(|(_, child)| child.reference != 0)
            .map(|(ix, child)| {
                let mut path = path.clone();
                path.push(child.name.clone());
                (ix, path)
            })
            .collect();
        node.children = Children::Known(children);
        for (ix, path) in openable {
            if self.opened.contains(&path) {
                let mut address = address.to_vec();
                address.push(ix);
                self.open(&address, cx);
            }
        }
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        self.addresses.clear();
        let mut address = Vec::new();
        flatten(
            &self.scopes,
            &mut address,
            &mut self.rows,
            &mut self.addresses,
        );
        cx.notify();
    }
}

fn flatten(
    nodes: &[Node],
    address: &mut Vec<usize>,
    rows: &mut Vec<VariableRow>,
    addresses: &mut Vec<Vec<usize>>,
) {
    let depth = address.len();
    for (ix, node) in nodes.iter().enumerate() {
        address.push(ix);
        rows.push(VariableRow::Item {
            depth,
            name: node.name.clone(),
            value: node.value.clone(),
            kind: node.kind.clone(),
            open: (node.reference != 0).then_some(node.is_open),
        });
        addresses.push(address.clone());
        if node.is_open {
            let depth = depth + 1;
            let note = match &node.children {
                Children::Known(children) => {
                    flatten(children, address, rows, addresses);
                    None
                }
                Children::Unknown => None,
                Children::Loading => Some(VariableRow::Loading { depth }),
                Children::Failed(message) => Some(VariableRow::Failed {
                    depth,
                    message: message.clone(),
                }),
            };
            if let Some(note) = note {
                rows.push(note);
                // 押すと、その親を閉じる。
                addresses.push(address.clone());
            }
        }
        address.pop();
    }
}
