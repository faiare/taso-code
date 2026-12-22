//! ファイル操作の取り消しと、やり直しの記録。
//!
//! 取り消しも、逆向きのファイル操作として行う。できたものは消さずにゴミ箱へ移すので、
//! 取り消しでファイルの中身を失うことはない。

use std::path::PathBuf;

use crate::file_ops::FileOperation;

/// さかのぼれる操作の数。
const LIMIT: usize = 100;

/// 取り消し（やり直し）のために行うこと。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// 元の操作の説明。「〜を取り消しました」と続ける。
    label: String,
    /// 行う順の操作。
    operations: Vec<FileOperation>,
}

impl Step {
    /// `done`（済んだ操作と、その結果のパス）を元に戻すもの。戻せるものがなければ `None`。
    pub fn reversing(label: String, done: &[(FileOperation, Option<PathBuf>)]) -> Option<Self> {
        // 後の操作は前の操作の結果に依ることがあるので、逆の順に戻す。
        let operations: Vec<FileOperation> = done
            .iter()
            .rev()
            .filter_map(|(operation, result)| operation.reverse(result.as_deref()))
            .collect();
        (!operations.is_empty()).then_some(Self { label, operations })
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn operations(&self) -> &[FileOperation] {
        &self.operations
    }
}

/// 行う操作の由来。終わったときに、逆向きの操作をどちらに積むかが決まる。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    User,
    Undo,
    Redo,
}

#[derive(Default)]
pub struct UndoHistory {
    undo: Vec<Step>,
    redo: Vec<Step>,
}

impl UndoHistory {
    /// `origin` の操作が終わった後に、それを元に戻す `step` を積む。
    pub fn record(&mut self, origin: Origin, step: Option<Step>) {
        if origin == Origin::User {
            // 新しい操作をしたら、取り消した先の流れには戻れない。
            self.redo.clear();
        }
        let steps = match origin {
            Origin::User | Origin::Redo => &mut self.undo,
            Origin::Undo => &mut self.redo,
        };
        steps.extend(step);
        if steps.len() > LIMIT {
            steps.remove(0);
        }
    }

    /// 次に取り消すもの。
    pub fn next_undo(&self) -> Option<&Step> {
        self.undo.last()
    }

    /// 次に行う `origin`（取り消しかやり直し）を取り出す。
    pub fn take(&mut self, origin: Origin) -> Option<Step> {
        match origin {
            Origin::User => None,
            Origin::Undo => self.undo.pop(),
            Origin::Redo => self.redo.pop(),
        }
    }
}
