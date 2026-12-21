//! 開いたファイルに未保存の変更があるか。

/// 編集と保存の回数から、未保存の変更があるかを決める。
///
/// 保存を始めてから終わるまでに編集されたら、保存が終わっても未保存のままにする。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Revision {
    edits: u64,
    saved: u64,
}

impl Revision {
    pub fn edited(&mut self) {
        self.edits += 1;
    }

    pub fn is_dirty(&self) -> bool {
        self.edits != self.saved
    }

    /// 保存を始める。終わったら返した値を [`Self::saved`] に渡す。
    pub fn start_save(&self) -> u64 {
        self.edits
    }

    pub fn saved(&mut self, at: u64) {
        self.saved = at;
    }
}

#[cfg(test)]
mod tests {
    use super::Revision;

    #[test]
    fn an_edit_during_a_save_keeps_the_file_dirty() {
        let mut revision = Revision::default();
        assert!(!revision.is_dirty());
        revision.edited();
        let save = revision.start_save();
        revision.edited();
        revision.saved(save);
        assert!(revision.is_dirty());
        let save = revision.start_save();
        revision.saved(save);
        assert!(!revision.is_dirty());
    }
}
