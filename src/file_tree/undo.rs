//! ファイル操作の取り消しと、やり直しの記録。
//!
//! 取り消しも、逆向きのファイル操作として行う。できたものは消さずにゴミ箱へ移すので、
//! 取り消しでファイルの中身を失うことはない。

use std::path::PathBuf;

use crate::file_ops::{FileOperation, OperationLabel};

/// さかのぼれる操作の数。
const LIMIT: usize = 100;

/// 取り消し（やり直し）のために行うこと。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// 元の操作の説明。
    label: OperationLabel,
    /// 行う順の操作。
    operations: Vec<FileOperation>,
}

impl Step {
    /// `done`（済んだ操作と、その結果のパス）を元に戻すもの。戻せるものがなければ `None`。
    pub fn reversing(
        label: OperationLabel,
        done: &[(FileOperation, Option<PathBuf>)],
    ) -> Option<Self> {
        // 後の操作は前の操作の結果に依ることがあるので、逆の順に戻す。
        let operations: Vec<FileOperation> = done
            .iter()
            .rev()
            .filter_map(|(operation, result)| operation.reverse(result.as_deref()))
            .collect();
        (!operations.is_empty()).then_some(Self { label, operations })
    }

    pub fn label(&self) -> &OperationLabel {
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{LIMIT, Origin, Step, UndoHistory};
    use crate::file_ops::FileOperation;

    fn rename(from: &str, to: &str) -> FileOperation {
        FileOperation::Rename {
            from: PathBuf::from(from),
            to: PathBuf::from(to),
        }
    }

    /// 名前の変更 1 つを戻す記録。
    fn step(label: &str) -> Step {
        let done = [(rename("/p/a", "/p/b"), Some(PathBuf::from("/p/b")))];
        Step::reversing(label.to_owned().into(), &done).unwrap()
    }

    fn label(step: Option<Step>) -> Option<String> {
        step.map(|step| step.label().to_string())
    }

    #[test]
    fn reversing_undoes_the_operations_in_the_opposite_order() {
        let done = [
            (rename("/p/a", "/p/b"), Some(PathBuf::from("/p/b"))),
            // 戻せないものは飛ばす。
            (FileOperation::Trash(PathBuf::from("/p/gone")), None),
            (rename("/p/c", "/p/a"), Some(PathBuf::from("/p/a"))),
        ];

        let step = Step::reversing("移動".to_owned().into(), &done).unwrap();

        assert_eq!(step.label().to_string(), "移動");
        assert_eq!(
            step.operations(),
            [rename("/p/a", "/p/c"), rename("/p/b", "/p/a")]
        );
    }

    #[test]
    fn nothing_to_reverse_makes_no_step() {
        let trash = FileOperation::Trash(PathBuf::from("/p/a"));

        assert_eq!(
            Step::reversing("x".to_owned().into(), &[(trash, None)]),
            None
        );
        assert_eq!(Step::reversing("x".to_owned().into(), &[]), None);
    }

    #[test]
    fn steps_move_between_undo_and_redo() {
        let mut history = UndoHistory::default();
        history.record(Origin::User, Some(step("1")));
        history.record(Origin::User, Some(step("2")));
        assert_eq!(label(history.next_undo().cloned()), Some("2".to_owned()));
        assert_eq!(history.take(Origin::User), None);
        assert_eq!(history.take(Origin::Redo), None);

        let undone = history.take(Origin::Undo);
        assert_eq!(label(undone.clone()), Some("2".to_owned()));
        history.record(Origin::Undo, undone);
        assert_eq!(label(history.next_undo().cloned()), Some("1".to_owned()));

        let redone = history.take(Origin::Redo);
        assert_eq!(label(redone.clone()), Some("2".to_owned()));
        history.record(Origin::Redo, redone);
        assert_eq!(label(history.next_undo().cloned()), Some("2".to_owned()));
        assert_eq!(history.take(Origin::Redo), None);
    }

    #[test]
    fn redoing_keeps_the_rest_of_the_redo_steps() {
        let mut history = UndoHistory::default();
        history.record(Origin::Undo, Some(step("later")));
        history.record(Origin::Undo, Some(step("sooner")));

        let redone = history.take(Origin::Redo);
        history.record(Origin::Redo, redone);

        assert_eq!(label(history.take(Origin::Redo)), Some("later".to_owned()));
    }

    #[test]
    fn a_new_operation_discards_the_redo_steps() {
        // 戻せない操作でも、やり直しの流れは切れる。
        for new in [Some(step("new")), None] {
            let mut history = UndoHistory::default();
            history.record(Origin::Undo, Some(step("undone")));

            history.record(Origin::User, new);

            assert_eq!(history.take(Origin::Redo), None);
        }
    }

    #[test]
    fn only_the_newest_steps_are_kept() {
        let mut history = UndoHistory::default();
        for number in 0..LIMIT + 2 {
            history.record(Origin::User, Some(step(&number.to_string())));
        }

        let kept: Vec<String> = std::iter::from_fn(|| label(history.take(Origin::Undo))).collect();

        assert_eq!(kept.len(), LIMIT);
        assert_eq!(kept.first(), Some(&(LIMIT + 1).to_string()));
        assert_eq!(kept.last(), Some(&"2".to_owned()));
    }
}
