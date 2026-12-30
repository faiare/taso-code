//! 仮のタブ。設定で入にしたときだけ使う。
//!
//! 眺めるだけのファイルは、分割ごとに 1 つだけの仮のタブに出し、次に眺めるファイルで置き換える。編集・保存・
//! ダブルクリック・並べ替えなど、使い続けると分かる操作で、残るタブにする。

use std::path::{Path, PathBuf};

use gpui_kit::{App, ClickEvent, Context, Entity, Subscription};

use super::{EditorState, EditorTabs, OpenTab, PaneId, TabAt};
use crate::document::fingerprint;
use crate::settings::Settings;
use crate::tabs::Tabs;

/// 開いたファイルのタブを残すか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tenure {
    /// 次に仮に開くファイルで置き換える。設定が切なら、`Kept` と同じ。
    Tentative,
    Kept,
}

impl Tenure {
    /// 一覧の行をクリックして開くとき。ダブルクリックなら残す。
    pub fn of_click(event: &ClickEvent) -> Self {
        if event.click_count() > 1 {
            Self::Kept
        } else {
            Self::Tentative
        }
    }

    /// 設定に合わせて、仮に開くか。
    pub(super) fn is_tentative(self, cx: &App) -> bool {
        self == Self::Tentative && Settings::opens_preview_tabs(cx)
    }
}

impl EditorTabs {
    /// 設定を切にしたら、いまの仮のタブを残す。
    pub(super) fn watch_preview_setting(cx: &mut Context<Self>) -> Subscription {
        cx.observe_global::<Settings>(|this, cx| {
            if !Settings::opens_preview_tabs(cx) && !this.tentative.is_empty() {
                this.tentative.clear();
                cx.notify();
            }
        })
    }

    pub(super) fn is_tentative(&self, tab: &OpenTab) -> bool {
        tab.path()
            .is_some_and(|path| self.tentative.iter().any(|tentative| tentative == path))
    }

    /// `path` のタブが仮のものなら、残るタブにする。
    pub(super) fn keep(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(ix) = self
            .tentative
            .iter()
            .position(|tentative| tentative == path)
        {
            self.tentative.remove(ix);
            cx.notify();
        }
    }

    pub(super) fn keep_at(&mut self, at: TabAt, cx: &mut Context<Self>) {
        if let Some(path) = self.tabs.get(at).and_then(OpenTab::path) {
            let path = path.to_path_buf();
            self.keep(&path, cx);
        }
    }

    /// 前面のタブを残す。その中から定義などへ移動するときに呼ぶ（読んでいた所を、移動した先で
    /// 置き換えない）。
    pub fn keep_active(&mut self, cx: &mut Context<Self>) {
        if let Some(at) = self.tabs.active() {
            self.keep_at(at, cx);
        }
    }

    /// `state` の本文が変わった。利用者の編集なら残し、外での変更を読み直しただけなら変えない。
    pub(super) fn keep_if_edited(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        let edited = self
            .position_of(state)
            .and_then(|at| self.tabs.get(at))
            .filter(|tab| self.is_tentative(tab))
            .and_then(OpenTab::file)
            .filter(|file| fingerprint(&state.read(cx).value()) != file.on_disk)
            .map(|file| file.path.clone());
        if let Some(path) = edited {
            self.keep(&path, cx);
        }
    }

    /// 開いて前面に出した `path` を仮のタブにし、同じ分割の、前の仮のタブを閉じる。
    pub(super) fn replace_tentative(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let old = self.tentative_in(self.tabs.active_pane());
        self.tentative.retain(|tentative| !old.contains(tentative));
        self.tentative.push(path);
        for old in old {
            // 編集した時点で残るタブになっているが、未保存の変更は何があっても捨てない。
            if let Some(at) = self
                .tabs
                .position(|tab| tab.path() == Some(&old) && !tab.is_dirty())
            {
                self.remove(at, cx);
            }
        }
        cx.notify();
    }

    /// `pane` の仮のタブのファイル。
    fn tentative_in(&self, pane: PaneId) -> Vec<PathBuf> {
        let tabs = self.tabs.pane(pane).into_iter().flat_map(Tabs::iter);
        tabs.filter(|tab| self.is_tentative(tab))
            .filter_map(OpenTab::path)
            .map(Path::to_path_buf)
            .collect()
    }

    /// 前の状態から戻したタブのうち、`restored` を仮のタブにする。仮のタブは分割ごとに 1 つなので、
    /// もうある分割では、残るタブにする。
    pub(super) fn settle_tentative(&mut self, restored: Vec<PathBuf>) {
        // 先にあったものを優先する。
        self.tentative.extend(restored);
        let mut kept = Vec::new();
        for pane in self.tabs.pane_ids() {
            let here = self.tentative_in(pane);
            kept.extend(
                self.tentative
                    .iter()
                    .find(|path| here.contains(path))
                    .cloned(),
            );
        }
        self.tentative = kept;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::fs;
    use std::path::{Path, PathBuf};

    use gpui_kit::component::input::{Position, Rope};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, Window};

    use super::super::tests::{open_file, press, render, setup, type_text};
    use super::super::{EditorTabs, Layout, TogglePreview, ToggleSplitPreview};
    use super::Tenure;
    use crate::file_watcher::FileChanges;
    use crate::settings::Settings;
    use crate::test_wait::wait_until;

    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        handle: AnyWindowHandle,
        tabs: Entity<EditorTabs>,
    }

    impl Fixture {
        /// `names` のファイルがあり、仮のタブを使う設定のウィンドウ。中身は名前と同じ。
        async fn new(cx: &mut TestAppContext, names: &[&str]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            for name in names {
                fs::write(dir.path().join(name), name).unwrap();
            }
            cx.update(|cx| {
                Settings::init_with_file(None, cx);
                Settings::set_opens_preview_tabs(true, cx);
            });
            let (handle, tabs) = setup(cx).await;
            Self {
                root: dir.path().to_path_buf(),
                _dir: dir,
                handle,
                tabs,
            }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.root.join(name)
        }

        fn update(
            &self,
            cx: &mut TestAppContext,
            f: impl FnOnce(&mut EditorTabs, &mut Window, &mut gpui_kit::Context<EditorTabs>),
        ) {
            cx.update_window(self.handle, |_, window, cx| {
                self.tabs.update(cx, |tabs, cx| f(tabs, window, cx));
            })
            .unwrap();
            wait_until(cx, |cx| cx.read(|cx| self.tabs.read(cx).loading.is_empty()));
            render(cx, self.handle);
        }

        /// ツリーのクリックと同じく、仮に開く。
        fn show(&self, cx: &mut TestAppContext, name: &str) {
            let path = self.path(name);
            self.update(cx, |tabs, window, cx| tabs.show(path, window, cx));
        }

        fn open(&self, cx: &mut TestAppContext, name: &str) {
            open_file(cx, self.handle, &self.tabs, &self.path(name));
        }

        fn jump(&self, cx: &mut TestAppContext, name: &str) {
            let path = self.path(name);
            self.update(cx, |tabs, window, cx| {
                let start = Box::new(|_: &Rope| Position::new(0, 0));
                tabs.jump_to(path, start, Tenure::Tentative, window, cx);
            });
        }

        /// タブの名前。仮のものには `?` を付ける。
        fn names(&self, cx: &TestAppContext) -> Vec<String> {
            cx.read(|cx| {
                let tabs = self.tabs.read(cx);
                tabs.tabs
                    .iter()
                    .map(|tab| {
                        let name = tab.path().and_then(Path::file_name).unwrap();
                        let mark = if tabs.is_tentative(tab) { "?" } else { "" };
                        format!("{}{mark}", name.to_string_lossy())
                    })
                    .collect()
            })
        }
    }

    #[gpui_kit::test]
    async fn without_the_setting_every_file_gets_its_own_tab(cx: &mut TestAppContext) {
        let it = Fixture::new(cx, &["a", "b"]).await;
        cx.update(|cx| Settings::set_opens_preview_tabs(false, cx));
        it.show(cx, "a");
        it.show(cx, "b");
        assert_eq!(it.names(cx), ["a", "b"]);
    }

    #[gpui_kit::test]
    async fn the_next_file_replaces_the_tentative_tab(cx: &mut TestAppContext) {
        let it = Fixture::new(cx, &["a", "b", "c", "d"]).await;
        it.open(cx, "a");
        it.show(cx, "b");
        assert_eq!(it.names(cx), ["a", "b?"]);
        it.show(cx, "c");
        assert_eq!(it.names(cx), ["a", "c?"]);
        // 開いているタブを仮に開いても、どちらの状態も変わらない。
        it.show(cx, "a");
        it.show(cx, "c");
        assert_eq!(it.names(cx), ["a", "c?"]);
        // 残るように開き直すと、次のファイルは隣に開く。
        it.open(cx, "c");
        it.show(cx, "d");
        assert_eq!(it.names(cx), ["a", "c", "d?"]);
    }

    #[gpui_kit::test]
    async fn only_the_last_of_files_clicked_in_a_row_is_shown(cx: &mut TestAppContext) {
        let it = Fixture::new(cx, &["a", "b"]).await;
        let (a, b) = (it.path("a"), it.path("b"));
        it.update(cx, |tabs, window, cx| {
            tabs.show(a.clone(), window, cx);
            tabs.show(b.clone(), window, cx);
        });
        cx.run_until_parked();
        assert_eq!(it.names(cx), ["b?"]);

        // 読んでいる間のダブルクリックでも残る。
        it.update(cx, |tabs, window, cx| {
            tabs.show(a.clone(), window, cx);
            tabs.open(a, window, cx);
        });
        assert_eq!(it.names(cx), ["b?", "a"]);
    }

    #[gpui_kit::test]
    async fn an_edited_or_saved_tab_is_kept(cx: &mut TestAppContext) {
        let it = Fixture::new(cx, &["a", "b", "c"]).await;
        it.show(cx, "a");
        cx.update_window(it.handle, |_, window, cx| {
            it.tabs
                .update(cx, |tabs, cx| tabs.show_active(true, window, cx));
        })
        .unwrap();
        type_text(cx, it.handle, "X");
        assert_eq!(it.names(cx), ["a"]);
        it.show(cx, "b");
        assert_eq!(it.names(cx), ["a", "b?"]);
        cx.read(|cx| assert!(it.tabs.read(cx).is_unsaved(&it.path("a"))));

        let save = if cfg!(target_os = "macos") {
            "cmd-s"
        } else {
            "ctrl-s"
        };
        press(cx, it.handle, save);
        it.show(cx, "c");
        assert_eq!(it.names(cx), ["a", "b", "c?"]);
    }

    #[gpui_kit::test]
    async fn a_change_on_disk_does_not_keep_the_tab(cx: &mut TestAppContext) {
        let it = Fixture::new(cx, &["a"]).await;
        it.show(cx, "a");
        fs::write(it.path("a"), "changed").unwrap();
        let changes = FileChanges::of([it.path("a")]);
        it.update(cx, |tabs, window, cx| {
            tabs.files_changed(&changes, window, cx);
        });
        wait_until(cx, |cx| {
            cx.read(|cx| {
                let editor = it.tabs.read(cx).active_editor().unwrap();
                editor.read(cx).value() == "changed"
            })
        });
        assert_eq!(it.names(cx), ["a?"]);
    }

    #[gpui_kit::test]
    async fn going_back_reopens_a_replaced_file(cx: &mut TestAppContext) {
        let it = Fixture::new(cx, &["a", "b", "c"]).await;
        it.show(cx, "a");
        // 一覧から次々に移動しても、タブは増えない。
        it.jump(cx, "b");
        it.jump(cx, "c");
        assert_eq!(it.names(cx), ["c?"]);
        it.update(cx, EditorTabs::go_back);
        assert_eq!(it.names(cx), ["b?"]);
        it.update(cx, EditorTabs::go_back);
        assert_eq!(it.names(cx), ["a?"]);
        it.update(cx, EditorTabs::go_forward);
        assert_eq!(it.names(cx), ["b?"]);

        // ファイルの中から移動するときは、元のファイルを残す。
        it.update(cx, |tabs, _, cx| tabs.keep_active(cx));
        it.jump(cx, "a");
        assert_eq!(it.names(cx), ["b", "a?"]);
    }

    #[gpui_kit::test]
    async fn a_tab_with_a_preview_beside_it_is_replaced_as_a_whole(cx: &mut TestAppContext) {
        let it = Fixture::new(cx, &["a.md", "b.md"]).await;
        let layout =
            |cx: &TestAppContext| cx.read(|cx| it.tabs.read(cx).saved_tabs(cx).tabs[0].view.layout);
        for split in [true, false] {
            it.show(cx, "a.md");
            cx.update_window(it.handle, |_, window, cx| {
                it.tabs
                    .update(cx, |tabs, cx| tabs.show_active(true, window, cx));
                window.render_frame(cx);
                if split {
                    window.dispatch_action(Box::new(ToggleSplitPreview), cx);
                } else {
                    window.dispatch_action(Box::new(TogglePreview), cx);
                }
            })
            .unwrap();
            cx.run_until_parked();
            assert_ne!(layout(cx), Layout::Editor);
            assert_eq!(it.names(cx), ["a.md?"]);
            it.show(cx, "b.md");
            assert_eq!(it.names(cx), ["b.md?"]);
            assert_eq!(layout(cx), Layout::Editor);
        }
    }

    #[gpui_kit::test]
    async fn a_renamed_tab_stays_tentative_and_a_closed_one_is_forgotten(cx: &mut TestAppContext) {
        let it = Fixture::new(cx, &["a", "b"]).await;
        it.show(cx, "a");
        fs::rename(it.path("a"), it.path("z")).unwrap();
        it.update(cx, |tabs, _, cx| {
            tabs.path_renamed(&it.path("a"), &it.path("z"), cx);
        });
        assert_eq!(it.names(cx), ["z?"]);
        it.update(cx, |tabs, window, cx| {
            tabs.close_active(window, cx);
        });
        it.open(cx, "z");
        assert_eq!(it.names(cx), ["z"]);
    }

    #[gpui_kit::test]
    async fn a_restored_tab_is_still_tentative_until_the_setting_is_off(cx: &mut TestAppContext) {
        let it = Fixture::new(cx, &["a", "b", "c"]).await;
        it.open(cx, "a");
        it.show(cx, "b");
        let saved = cx.read(|cx| it.tabs.read(cx).saved_tabs(cx));
        assert_eq!(saved.tentative, [it.path("b")]);
        let restore = |cx: &mut TestAppContext| {
            let saved = saved.clone();
            it.update(cx, |tabs, window, cx| {
                tabs.restore(saved, &HashSet::new(), None, window, cx);
            });
        };
        let close_all = |cx: &mut TestAppContext| {
            it.update(
                cx,
                |tabs, window, cx| {
                    while tabs.close_active(window, cx) {}
                },
            );
        };

        close_all(cx);
        restore(cx);
        assert_eq!(it.names(cx), ["a", "b?"]);

        // すでに仮のタブがあれば、2 つにしない。
        close_all(cx);
        it.show(cx, "c");
        restore(cx);
        assert_eq!(it.names(cx), ["a", "b", "c?"]);

        // 切にすると残り、戻しても仮にならない。
        cx.update(|cx| Settings::set_opens_preview_tabs(false, cx));
        cx.run_until_parked();
        assert_eq!(it.names(cx), ["a", "b", "c"]);
        close_all(cx);
        restore(cx);
        assert_eq!(it.names(cx), ["a", "b"]);
    }
}
