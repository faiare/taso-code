//! 信頼したプロジェクトの一覧。
//!
//! 信頼していないプロジェクトは制限モードで開き、プロジェクトの中身が実行するかもしれない
//! 機能（Git、言語サーバー）を使わない。信頼はプロジェクトのディレクトリ（正規化したパス）
//! ごとに記録し、親や子のディレクトリには及ばない。

use std::path::{Path, PathBuf};

use gpui_kit::{App, BorrowAppContext as _, Global};

use crate::app_data::{self, SerialWriter};

const WHAT: &str = "信頼したプロジェクトの一覧";

pub struct TrustStore {
    trusted: Vec<PathBuf>,
    writer: SerialWriter,
}

impl Global for TrustStore {}

impl TrustStore {
    /// 既定の保存先から一覧を読み、グローバルに置く。終了時には実行中の保存を待つ。
    pub fn init(cx: &mut App) {
        Self::init_with_file(app_data::default_file("trusted-projects"), cx);
    }

    /// [`init`](Self::init) の保存先を `file` にしたもの。`None` なら保存しない。
    pub fn init_with_file(file: Option<PathBuf>, cx: &mut App) {
        let trusted = file
            .as_deref()
            .map_or_else(Vec::new, |file| app_data::load_paths(file, WHAT));
        cx.set_global(Self {
            trusted,
            writer: SerialWriter::new(file, WHAT),
        });
        cx.on_app_quit(|cx| {
            let saving = cx.global_mut::<Self>().writer.take_pending();
            async move {
                if let Some(saving) = saving {
                    saving.await;
                }
            }
        })
        .detach();
    }

    pub fn is_trusted(root: &Path, cx: &App) -> bool {
        cx.global::<Self>()
            .trusted
            .iter()
            .any(|trusted| trusted == root)
    }

    /// `root` を信頼して保存する。
    pub fn trust(root: PathBuf, cx: &mut App) {
        let store = cx.global_mut::<Self>();
        if store.trusted.contains(&root) {
            return;
        }
        store.trusted.push(root);
        Self::save(cx);
    }

    /// `root` の信頼を取り消して保存する。
    pub fn revoke(root: &Path, cx: &mut App) {
        cx.global_mut::<Self>()
            .trusted
            .retain(|trusted| trusted != root);
        Self::save(cx);
    }

    fn save(cx: &mut App) {
        let text = app_data::serialize_paths(&cx.global::<Self>().trusted);
        cx.update_global::<Self, _>(|store, cx| store.writer.write(text, cx));
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui_kit::TestAppContext;

    use super::TrustStore;

    #[gpui_kit::test]
    fn trust_is_remembered_per_directory_and_can_be_revoked(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("trusted-projects");
        cx.update(|cx| TrustStore::init_with_file(Some(file.clone()), cx));

        cx.update(|cx| {
            assert!(!TrustStore::is_trusted(Path::new("/p"), cx));
            TrustStore::trust("/p".into(), cx);
            TrustStore::trust("/p".into(), cx);
            assert!(TrustStore::is_trusted(Path::new("/p"), cx));
            // 子のディレクトリには及ばない。
            assert!(!TrustStore::is_trusted(Path::new("/p/sub"), cx));
        });
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "/p\n");

        // 読み直しても覚えている。
        cx.update(|cx| TrustStore::init_with_file(Some(file.clone()), cx));
        cx.update(|cx| {
            assert!(TrustStore::is_trusted(Path::new("/p"), cx));
            TrustStore::revoke(Path::new("/p"), cx);
            assert!(!TrustStore::is_trusted(Path::new("/p"), cx));
        });
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
    }
}
