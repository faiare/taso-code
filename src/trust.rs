//! 信頼したプロジェクトの一覧。
//!
//! 信頼していないプロジェクトは制限モードで開き、プロジェクトの中身が実行するかもしれない
//! 機能（Git、言語サーバー）を使わない。信頼はプロジェクトのディレクトリ（正規化したパス）
//! ごとに記録し、親や子のディレクトリには及ばない。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::{App, BorrowAppContext as _, Global};

use crate::app_data::{self, SerialWriter};

const WHAT: &str = "信頼したプロジェクトの一覧";

/// 1 回の信頼の印。取り消すと無効になり、同じプロジェクトをもう一度信頼しても戻らない。
///
/// 信頼を前提に始めた処理に持たせ、続きを行う直前に確かめる。どのスレッドからも確かめられる。
#[derive(Clone)]
pub struct Trust(Arc<AtomicBool>);

impl Trust {
    fn new(valid: bool) -> Self {
        Self(Arc::new(AtomicBool::new(valid)))
    }

    pub fn is_valid(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    fn invalidate(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub struct TrustStore {
    trusted: Vec<(PathBuf, Trust)>,
    writer: SerialWriter,
}

impl Global for TrustStore {}

impl TrustStore {
    /// データディレクトリから一覧を読み、グローバルに置く。終了時には実行中の保存を待つ。
    pub fn init(cx: &mut App) {
        Self::init_with_file(app_data::file("trusted-projects", cx), cx);
    }

    /// [`init`](Self::init) の保存先を `file` にしたもの。`None` なら保存しない。
    pub fn init_with_file(file: Option<PathBuf>, cx: &mut App) {
        let trusted = file
            .as_deref()
            .map_or_else(Vec::new, |file| app_data::load_paths(file, WHAT))
            .into_iter()
            .map(|root| (root, Trust::new(true)))
            .collect();
        cx.set_global(Self {
            trusted,
            writer: SerialWriter::new(file, WHAT),
        });
        cx.on_app_quit(|cx| {
            let saving = cx.global::<Self>().writer.pending();
            async move {
                if let Some(saving) = saving {
                    saving.await;
                }
            }
        })
        .detach();
    }

    /// どこにも保存せず、`root` だけを信頼した状態にする。
    #[cfg(test)]
    pub fn init_trusting(root: &Path, cx: &mut App) {
        Self::init_with_file(None, cx);
        Self::trust(root.to_path_buf(), cx);
    }

    pub fn is_trusted(root: &Path, cx: &App) -> bool {
        Self::current(root, cx).is_valid()
    }

    /// `root` の今の信頼の印。信頼していなければ、無効なもの。
    pub fn current(root: &Path, cx: &App) -> Trust {
        cx.global::<Self>()
            .trusted
            .iter()
            .find(|(trusted, _)| trusted == root)
            .map_or_else(|| Trust::new(false), |(_, trust)| trust.clone())
    }

    /// `root` を信頼して保存する。
    pub fn trust(root: PathBuf, cx: &mut App) {
        if Self::is_trusted(&root, cx) {
            return;
        }
        let trusted = &mut cx.global_mut::<Self>().trusted;
        trusted.push((root, Trust::new(true)));
        Self::save(cx);
    }

    /// `root` の信頼を取り消して保存する。配った印は、すべて無効になる。
    pub fn revoke(root: &Path, cx: &mut App) {
        cx.global_mut::<Self>().trusted.retain(|(trusted, trust)| {
            let keep = trusted != root;
            if !keep {
                trust.invalidate();
            }
            keep
        });
        Self::save(cx);
    }

    fn save(cx: &mut App) {
        let trusted = &cx.global::<Self>().trusted;
        let roots: Vec<PathBuf> = trusted.iter().map(|(root, _)| root.clone()).collect();
        let text = app_data::serialize_paths(&roots);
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

    #[gpui_kit::test]
    fn revoking_invalidates_only_what_was_handed_out_for_that_project(cx: &mut TestAppContext) {
        let (one, two) = (Path::new("/one"), Path::new("/two"));
        cx.update(|cx| {
            TrustStore::init_trusting(one, cx);
            assert!(!TrustStore::current(two, cx).is_valid());
            TrustStore::trust(two.into(), cx);
            let (first, other) = (TrustStore::current(one, cx), TrustStore::current(two, cx));
            assert!(first.is_valid());

            TrustStore::revoke(one, cx);
            assert!(!first.is_valid());
            assert!(other.is_valid());

            // もう一度信頼しても、前の印は戻らない。
            TrustStore::trust(one.into(), cx);
            assert!(!first.is_valid());
            assert!(TrustStore::current(one, cx).is_valid());
        });
    }
}
