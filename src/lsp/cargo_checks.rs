//! rust-analyzer の `cargo check` が、ファイルのどの中身を調べたか。
//!
//! rustc の診断と修正の位置は、調べたときのまま動かない。調べた中身がいまの本文と違えば、
//! その位置は使えない。

use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use lsp_types::{CodeAction, NumberOrString, ProgressToken};

use super::uri;
use crate::document::{self, fingerprint};

/// `cargo check` の進み具合の知らせの印の始まり。続きは、ワークスペースの番号。
const PROGRESS: &str = "rust-analyzer/flycheck/";

/// 調べた中身の指紋。ディスクから読み終えるまでは空。
type Checked = Rc<OnceCell<u64>>;

struct File {
    /// 最後に始まった `cargo check` のもの。
    begun: Checked,
    /// いま届いている診断と修正のもの。
    reported: Checked,
}

/// 開いたことのあるファイルごとに、調べた中身を覚える。閉じても、開き直したときに古い診断が
/// 残っているので、忘れない。
#[derive(Default)]
pub struct CargoChecks {
    files: HashMap<PathBuf, File>,
}

/// 始まった `cargo check` の調べるファイル。ディスクから読んで埋める。
pub struct Begun(Vec<(PathBuf, Checked)>);

impl CargoChecks {
    /// 初めて開いたファイルに届いている診断は、開いたときの中身のものとみなす。
    pub fn opened(&mut self, path: &Path, text: &str) {
        self.files.entry(path.to_path_buf()).or_insert_with(|| {
            let checked = Rc::new(OnceCell::from(fingerprint(text)));
            File {
                begun: checked.clone(),
                reported: checked,
            }
        });
    }

    /// `cargo check` が始まった。結果が届くまで、いまある診断と修正は前の中身のもの。
    pub fn begin(&mut self) -> Begun {
        let files = self.files.iter_mut().map(|(path, file)| {
            file.begun = Checked::default();
            (path.clone(), file.begun.clone())
        });
        Begun(files.collect())
    }

    /// `path` の診断が届いた。始まった `cargo check` に結果があれば、変わらなくても必ず届く。
    pub fn received(&mut self, path: &Path) {
        if let Some(file) = self.files.get_mut(path) {
            file.reported = file.begun.clone();
        }
    }

    /// `path` に届いている診断と修正が、`text` を調べたものか。
    pub fn describe(&self, path: &Path, text: &str) -> bool {
        self.files
            .get(path)
            .is_some_and(|file| file.reported.get() == Some(&fingerprint(text)))
    }

    pub fn clear(&mut self) {
        self.files.clear();
    }
}

impl Begun {
    pub fn paths(&self) -> Vec<PathBuf> {
        self.0.iter().map(|(path, _)| path.clone()).collect()
    }

    /// `read` の結果（[`Self::paths`] の順）を覚える。
    pub fn fill(self, read: Vec<Option<u64>>) {
        for ((_, checked), print) in self.0.into_iter().zip(read) {
            if let Some(print) = print {
                checked.set(print).ok();
            }
        }
    }
}

/// `paths` のいまの中身の指紋。読めなければ `None`。
pub fn read(paths: &[PathBuf]) -> Vec<Option<u64>> {
    paths
        .iter()
        .map(|path| document::load(path).ok().map(|text| fingerprint(&text)))
        .collect()
}

pub fn is_progress(token: &ProgressToken) -> bool {
    matches!(token, NumberOrString::String(token) if token.starts_with(PROGRESS))
}

/// `action` が rustc の修正なら、書き換えるファイル。
///
/// rust-analyzer は、自分の修正と区別する印を付けない。ただ、自分の編集は `documentChanges` で、
/// rustc の修正だけを `changes` で返す。
pub fn files_fixed(action: &CodeAction) -> impl Iterator<Item = PathBuf> {
    let changes = action.edit.as_ref().and_then(|edit| edit.changes.as_ref());
    changes
        .into_iter()
        .flat_map(|changes| changes.keys())
        .filter_map(uri::to_path)
}
