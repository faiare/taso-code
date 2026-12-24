//! 検索などの対象から外すディレクトリ。
//!
//! 目印のあるビルドの出力先などを最初から除外し（[`rules`]）、利用者がファイルツリーで決めた
//! ものはプロジェクトごとに覚える。どれを除外しているかは、開いたときと、変わりうる変更が
//! あったときにだけ、バックグラウンドで調べて（[`scan`]）覚えておく。

mod rules;
mod scan;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::channel::oneshot;
use gpui_kit::{App, AppContext as _, Context, Task};
use serde::{Deserialize, Serialize};

use crate::file_ops::rebase;
use crate::file_watcher::FileChanges;
use crate::project_states::{ProjectState, ProjectStateStore};

/// アプリ全体で 1 つの、プロジェクトごとの利用者の決めた除外。
pub type ExclusionStore = ProjectStateStore<ExclusionChoices>;

/// 利用者が除外したか（`true`）、除外を解除した（`false`）ディレクトリの、プロジェクトからのパス。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExclusionChoices(BTreeMap<PathBuf, bool>);

/// 欄は 1 つで、JSON で書く（JSON はタブ・改行をエスケープする）。
impl ProjectState for ExclusionChoices {
    const FILE_NAME: &'static str = "excluded-dirs";
    const WHAT: &'static str = "除外するディレクトリ";
    const FIELDS: usize = 1;

    fn serialize(&self) -> String {
        // UTF-8 でないパスは JSON に書けない。
        let printable: BTreeMap<&str, bool> = self
            .0
            .iter()
            .filter_map(|(path, excluded)| Some((path.to_str()?, *excluded)))
            .collect();
        serde_json::to_string(&printable).unwrap_or_default()
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        serde_json::from_str(fields.first()?).ok()
    }
}

/// ある時点で除外しているディレクトリ。複製は同じ一覧を指す。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExcludedDirs(Arc<BTreeSet<PathBuf>>);

impl ExcludedDirs {
    /// 除外しているディレクトリ。その中のものは含まない。
    pub fn dirs(&self) -> impl Iterator<Item = &Path> {
        self.0.iter().map(PathBuf::as_path)
    }

    /// `path` が、除外しているディレクトリそのものか。
    pub fn is_excluded_dir(&self, path: &Path) -> bool {
        self.0.contains(path)
    }

    /// `path` が、除外しているディレクトリか、その中にあるか。
    pub fn contains(&self, path: &Path) -> bool {
        !self.0.is_empty() && path.ancestors().any(|dir| self.0.contains(dir))
    }

    #[cfg(test)]
    pub fn of(dirs: impl IntoIterator<Item = PathBuf>) -> Self {
        Self(Arc::new(dirs.into_iter().collect()))
    }
}

/// 1 つのプロジェクトの除外。変わると `notify` する。
pub struct Exclusions {
    root: PathBuf,
    choices: ExclusionChoices,
    excluded: ExcludedDirs,
    /// 調べている途中か。値は、調べている間にもう一度調べるよう頼まれたか。
    scanning: Option<bool>,
    /// 調べ終わるのを待っているもの。
    waiting: Vec<oneshot::Sender<ExcludedDirs>>,
}

impl Exclusions {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let choices = ExclusionStore::get(&root, cx).cloned().unwrap_or_default();
        let mut this = Self {
            root,
            choices,
            excluded: ExcludedDirs::default(),
            scanning: None,
            waiting: Vec::new(),
        };
        this.scan(cx);
        this
    }

    /// いま除外しているディレクトリ。最初に調べ終わるまでは空。
    pub fn excluded(&self) -> &ExcludedDirs {
        &self.excluded
    }

    /// 調べている途中なら終わるのを待って、除外しているディレクトリを返す。
    pub fn settled(&mut self, cx: &App) -> Task<ExcludedDirs> {
        if self.scanning.is_none() {
            return Task::ready(self.excluded.clone());
        }
        let (sender, receiver) = oneshot::channel();
        self.waiting.push(sender);
        cx.background_spawn(async move { receiver.await.unwrap_or_default() })
    }

    /// `dirs` を除外するか、除外を解除する。
    pub fn set_excluded(&mut self, dirs: &[PathBuf], excluded: bool, cx: &mut Context<Self>) {
        let mut shown = BTreeSet::clone(&self.excluded.0);
        for dir in dirs {
            let Ok(relative) = dir.strip_prefix(&self.root) else {
                continue;
            };
            if relative.as_os_str().is_empty() {
                continue;
            }
            self.choices.0.insert(relative.to_path_buf(), excluded);
            if excluded {
                shown.retain(|inner| !inner.starts_with(dir));
                shown.insert(dir.clone());
            } else {
                shown.remove(dir);
            }
        }
        self.excluded = ExcludedDirs(Arc::new(shown));
        self.choices_changed(cx);
        cx.notify();
    }

    /// ディレクトリの名前を変えたか、移した。利用者の決めたことを、移した先に引き継ぐ。
    pub fn renamed(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let mut moved = false;
        let choices = std::mem::take(&mut self.choices.0);
        for (relative, excluded) in choices {
            let renamed = rebase(&self.root.join(&relative), from, to)
                .and_then(|path| path.strip_prefix(&self.root).ok().map(Path::to_path_buf));
            moved |= renamed.is_some();
            self.choices.0.insert(renamed.unwrap_or(relative), excluded);
        }
        if moved {
            self.choices_changed(cx);
        }
    }

    fn choices_changed(&mut self, cx: &mut Context<Self>) {
        ExclusionStore::record(self.root.clone(), self.choices.clone(), cx);
        self.scan(cx);
    }

    /// 除外するディレクトリが変わりうる変更なら、調べ直す。除外しているディレクトリの中の
    /// 変更（ビルドなど）では調べない。
    pub fn files_changed(&mut self, changes: &FileChanges, cx: &mut Context<Self>) {
        if changes.needs_rescan() {
            self.scan(cx);
            return;
        }
        let git = std::ffi::OsStr::new(".git");
        let mut others = Vec::new();
        for path in changes.paths() {
            let Ok(relative) = path.strip_prefix(&self.root) else {
                continue;
            };
            if relative.iter().any(|part| part == git)
                || path.parent().is_some_and(|dir| self.excluded.contains(dir))
            {
                continue;
            }
            if path.file_name().is_some_and(rules::is_relevant) {
                self.scan(cx);
                return;
            }
            others.push(path.clone());
        }
        if others.is_empty() {
            return;
        }
        // 外から移してきたディレクトリは、それ自身の変更としてしか届かない。
        cx.spawn(async move |this, cx| {
            let has_dir = cx
                .background_spawn(async move { others.iter().any(|path| path.is_dir()) })
                .await;
            if has_dir {
                this.update(cx, Self::scan).ok();
            }
        })
        .detach();
    }

    /// バックグラウンドで調べ直す。並べては調べず、調べている間に頼まれたら続けてもう一度行う。
    fn scan(&mut self, cx: &mut Context<Self>) {
        if let Some(again) = &mut self.scanning {
            *again = true;
            return;
        }
        self.scanning = Some(false);
        let (root, choices) = (self.root.clone(), self.choices.clone());
        cx.spawn(async move |this, cx| {
            let (found, choices) = cx
                .background_spawn(async move { (scan::scan(&root, &choices.0), choices) })
                .await;
            this.update(cx, |this, cx| {
                let again = this.scanning.take() == Some(true);
                // 調べている間に利用者が変えたら、古い結果で画面を戻さない。
                if choices == this.choices && *this.excluded.0 != found {
                    this.excluded = ExcludedDirs(Arc::new(found));
                    cx.notify();
                }
                if again {
                    this.scan(cx);
                    return;
                }
                for waiting in this.waiting.drain(..) {
                    waiting.send(this.excluded.clone()).ok();
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use gpui_kit::{AppContext as _, Entity, TestAppContext};

    use super::{ExclusionChoices, ExclusionStore, Exclusions};
    use crate::file_watcher::FileChanges;
    use crate::project_states::ProjectState as _;

    fn write(root: &Path, path: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }

    fn open(cx: &mut TestAppContext, root: &Path) -> Entity<Exclusions> {
        let exclusions = cx.update(|cx| cx.new(|cx| Exclusions::new(root.to_path_buf(), cx)));
        cx.run_until_parked();
        exclusions
    }

    fn excluded(cx: &TestAppContext, exclusions: &Entity<Exclusions>) -> Vec<String> {
        cx.read(|cx| {
            let this = exclusions.read(cx);
            this.excluded()
                .dirs()
                .map(|dir| dir.strip_prefix(&this.root).unwrap().display().to_string())
                .collect()
        })
    }

    fn change(cx: &mut TestAppContext, exclusions: &Entity<Exclusions>, paths: &[PathBuf]) {
        cx.update(|cx| {
            exclusions.update(cx, |this, cx| {
                this.files_changed(&FileChanges::of(paths.iter().cloned()), cx);
            });
        });
        cx.run_until_parked();
    }

    fn set(cx: &mut TestAppContext, exclusions: &Entity<Exclusions>, dir: &Path, on: bool) {
        cx.update(|cx| {
            exclusions.update(cx, |this, cx| {
                this.set_excluded(&[dir.to_path_buf()], on, cx);
            });
        });
    }

    #[test]
    fn choices_round_trip_through_one_line() {
        let choices = ExclusionChoices(
            [("a\tb".into(), true), ("日本 語".into(), false)]
                .into_iter()
                .collect(),
        );
        let line = choices.serialize();
        assert!(!line.contains(['\t', '\n']), "{line}");
        assert_eq!(ExclusionChoices::parse(&[&line]), Some(choices));
        assert_eq!(ExclusionChoices::parse(&["{"]), None);
    }

    #[gpui_kit::test]
    fn choices_are_kept_for_the_next_time_and_shown_at_once(cx: &mut TestAppContext) {
        cx.update(|cx| ExclusionStore::init_with_file(None, cx));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for file in ["Cargo.toml", "target/a", "docs/a.md", "docs/env/pyvenv.cfg"] {
            write(root, file);
        }
        let exclusions = open(cx, root);
        assert_eq!(excluded(cx, &exclusions), ["docs/env", "target"]);

        set(cx, &exclusions, &root.join("docs"), true);
        set(cx, &exclusions, &root.join("target"), false);
        assert_eq!(excluded(cx, &exclusions), ["docs"]);
        cx.run_until_parked();
        assert_eq!(excluded(cx, &exclusions), ["docs"]);

        let reopened = open(cx, root);
        assert_eq!(excluded(cx, &reopened), ["docs"]);

        set(cx, &reopened, &root.join("docs"), false);
        cx.run_until_parked();
        assert_eq!(excluded(cx, &reopened), ["docs/env"]);
    }

    #[gpui_kit::test]
    fn a_renamed_directory_stays_excluded(cx: &mut TestAppContext) {
        cx.update(|cx| ExclusionStore::init_with_file(None, cx));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "old/a");
        let exclusions = open(cx, root);
        set(cx, &exclusions, &root.join("old"), true);
        cx.run_until_parked();

        fs::rename(root.join("old"), root.join("new")).unwrap();
        cx.update(|cx| {
            exclusions.update(cx, |this, cx| {
                this.renamed(&root.join("old"), &root.join("new"), cx);
            });
        });
        cx.run_until_parked();

        assert_eq!(excluded(cx, &exclusions), ["new"]);
    }

    #[gpui_kit::test]
    fn only_changes_that_can_matter_are_looked_into(cx: &mut TestAppContext) {
        cx.update(|cx| ExclusionStore::init_with_file(None, cx));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "Cargo.toml");
        let exclusions = open(cx, root);
        assert_eq!(excluded(cx, &exclusions), Vec::<String>::new());

        write(root, "target/debug/a");
        // 関わりのないファイルの変更では調べ直さない。
        write(root, "a.rs");
        change(cx, &exclusions, &[root.join("a.rs")]);
        assert_eq!(excluded(cx, &exclusions), Vec::<String>::new());
        change(cx, &exclusions, &[root.join("target")]);
        assert_eq!(excluded(cx, &exclusions), ["target"]);

        // 除外したものの中の変更でも調べ直さない。
        write(root, "web/package.json");
        write(root, "web/node_modules/a");
        write(root, "target/debug/Cargo.toml");
        change(cx, &exclusions, &[root.join("target/debug/Cargo.toml")]);
        assert_eq!(excluded(cx, &exclusions), ["target"]);
        // 移してきたディレクトリは、それだけが届く。
        change(cx, &exclusions, &[root.join("web")]);
        assert_eq!(excluded(cx, &exclusions), ["target", "web/node_modules"]);

        fs::remove_file(root.join("Cargo.toml")).unwrap();
        change(cx, &exclusions, &[root.join("Cargo.toml")]);
        assert_eq!(excluded(cx, &exclusions), ["web/node_modules"]);
    }

    #[gpui_kit::test]
    fn settled_waits_for_the_scan_in_progress(cx: &mut TestAppContext) {
        cx.update(|cx| ExclusionStore::init_with_file(None, cx));
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "__pycache__/a.pyc");
        let exclusions = cx.update(|cx| cx.new(|cx| Exclusions::new(dir.path().to_path_buf(), cx)));
        let settled = cx.update(|cx| exclusions.update(cx, |this, cx| this.settled(cx)));
        let found = Rc::new(Cell::new(0));
        cx.update(|cx| {
            let found = found.clone();
            cx.spawn(async move |_| found.set(settled.await.dirs().count()))
                .detach();
        });
        cx.run_until_parked();
        assert_eq!(found.get(), 1);
    }
}
