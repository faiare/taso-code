//! プロジェクトとブランチごとに覚える、開いているファイルとファイルツリーの開閉。
//!
//! プロジェクトを開いたときと、ブランチが切り替わったときに、そのブランチで最後に開いていた
//! 状態に戻す。まだ覚えていないブランチでは、直前の状態を引き継ぐ。どちらの場合も、
//! なくなったファイルとディレクトリは戻さない。

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use gpui_kit::{App, AppContext as _, Context, Entity, Subscription, Task, Window};
use serde::{Deserialize, Serialize};

use super::Workbench;
use crate::editor_tabs::{EditorTabs, SavedTabs};
use crate::file_tree::FileTree;
use crate::git_state::GitState;
use crate::project_states::{ProjectState, ProjectStateStore};

/// アプリ全体で 1 つの、プロジェクトごとの開いていた状態。
pub type SessionStore = ProjectStateStore<SavedSessions>;

/// 1 つのプロジェクトで覚えておくブランチの数。
const BRANCH_LIMIT: usize = 20;

/// 開いていたファイルと、ファイルツリーで開いていたディレクトリ。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub files: SavedTabs,
    pub dirs: BTreeSet<PathBuf>,
}

impl Session {
    /// 1 行の JSON に書けない（UTF-8 でない）パスを除いたもの。
    fn without_unprintable_paths(mut self) -> Self {
        let printable = |path: &Path| path.to_str().is_some();
        self.files.tabs.retain(|tab| printable(&tab.path));
        self.files.active = self.files.active.filter(|path| printable(path));
        self.files.tentative = self.files.tentative.filter(|path| printable(path));
        self.dirs.retain(|dir| printable(dir));
        self
    }

    /// いまもあるファイルとディレクトリだけにしたもの。ディスクを読むので、バックグラウンドで呼ぶ。
    fn existing(mut self) -> Self {
        self.files.tabs.retain(|tab| tab.path.is_file());
        self.dirs.retain(|dir| dir.is_dir());
        self
    }
}

/// 1 つのプロジェクトの、ブランチごとの状態。新しく記録した順。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedSessions(Vec<BranchSession>);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct BranchSession {
    /// 制限モード・Git のリポジトリでない・ブランチを離れているときは `None`。
    branch: Option<String>,
    session: Session,
}

impl SavedSessions {
    /// `branch` の状態。覚えていなければ、最後に記録したもの。
    pub fn get_or_latest(&self, branch: Option<&str>) -> Option<&Session> {
        self.0
            .iter()
            .find(|saved| saved.branch.as_deref() == branch)
            .or(self.0.first())
            .map(|saved| &saved.session)
    }

    /// `branch` の状態を先頭に置く。変わらなければ `false`。
    pub fn record(&mut self, branch: Option<&str>, session: Session) -> bool {
        if self
            .0
            .first()
            .is_some_and(|first| first.branch.as_deref() == branch && first.session == session)
        {
            return false;
        }
        self.0.retain(|saved| saved.branch.as_deref() != branch);
        self.0.insert(
            0,
            BranchSession {
                branch: branch.map(str::to_owned),
                session,
            },
        );
        self.0.truncate(BRANCH_LIMIT);
        true
    }
}

/// 欄は 1 つで、JSON で書く（JSON はタブ・改行をエスケープする）。
impl ProjectState for SavedSessions {
    const FILE_NAME: &'static str = "sessions";
    const WHAT: &'static str = "開いていたファイル";
    const FIELDS: usize = 1;

    fn serialize(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        serde_json::from_str(fields.first()?).ok()
    }
}

/// どのブランチの状態を画面に出しているか。
pub(super) struct CurrentSession {
    /// 覚えていた状態を戻し終えたか。それまでは、`branch` に意味がない。
    restored: bool,
    /// 画面に出している状態のブランチ。
    branch: Option<String>,
    /// 戻している途中のブランチ。終わるまでは、画面の状態を記録しない。
    restoring: Option<(Option<String>, Task<()>)>,
    _subscriptions: [Subscription; 4],
}

impl CurrentSession {
    /// 開いているファイルとツリーの開閉が変わるたびに覚える。カーソルの動きだけでは知らせが
    /// 届かないので、閉じるときと終了するときにも覚える。
    pub(super) fn new(
        editor: &Entity<EditorTabs>,
        file_tree: &Entity<FileTree>,
        cx: &mut Context<Workbench>,
    ) -> Self {
        Self {
            restored: false,
            branch: None,
            restoring: None,
            _subscriptions: [
                cx.observe(editor, |this, _, cx| this.remember_session(cx)),
                cx.observe(file_tree, |this, _, cx| this.remember_session(cx)),
                cx.on_release(|this, cx| this.remember_session(cx)),
                cx.on_app_quit(|this, cx| {
                    this.remember_session(cx);
                    SessionStore::flush(cx)
                }),
            ],
        }
    }

    /// 画面の状態がどのブランチのものか決まっているか。戻し終えるまでは決まらない。
    fn is_settled(&self) -> bool {
        self.restored && self.restoring.is_none()
    }
}

impl Workbench {
    /// 画面の状態を、いまのブランチの状態として覚える。
    pub(super) fn remember_session(&self, cx: &mut App) {
        if !self.session.is_settled() {
            return;
        }
        let session = Session {
            files: self.editor.read(cx).saved_tabs(cx),
            dirs: self.file_tree.read(cx).wanted_dirs(),
        }
        .without_unprintable_paths();
        let mut sessions = SessionStore::get(&self.root, cx)
            .cloned()
            .unwrap_or_default();
        if sessions.record(self.session.branch.as_deref(), session) {
            SessionStore::record(self.root.clone(), sessions, cx);
        }
    }

    /// Git の状態を読み直した。ブランチが切り替わっていれば、そのブランチの状態に替える。
    ///
    /// ブランチを離れている間は、前のブランチの状態のまま続ける（リベースの途中などで
    /// 何度も入れ替えない）。
    pub(super) fn follow_branch(
        &mut self,
        git: &Entity<GitState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let loaded = git.read(cx).loaded().clone();
        // 読み終えるまで、名前は空。
        if let Some(branch) = loaded.snapshot().head().branch()
            && !branch.is_empty()
        {
            self.switch_session(Some(branch.to_owned()), window, cx);
        }
    }

    /// `branch` で最後に開いていた状態に替える。
    ///
    /// プロジェクトを開いて最初に呼ばれたときは、それまでに利用者が開いたものを残して加える。
    pub(super) fn switch_session(
        &mut self,
        branch: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = match &self.session.restoring {
            Some((branch, _)) => Some(branch),
            None => self.session.restored.then_some(&self.session.branch),
        };
        if current == Some(&branch) {
            return;
        }
        // カーソルの位置など、知らせの届かない変化もここで覚える。
        self.remember_session(cx);
        let saved = SessionStore::get(&self.root, cx)
            .and_then(|sessions| sessions.get_or_latest(branch.as_deref()))
            .cloned()
            .unwrap_or_default();
        let replacing = self.session.restored;
        let editor = self.editor.read(cx);
        let open: HashSet<PathBuf> = if replacing {
            editor.paths().map(Path::to_path_buf).collect()
        } else {
            HashSet::new()
        };
        let front = editor.active_path().map(Path::to_path_buf);
        let restore = cx.spawn_in(window, {
            let branch = branch.clone();
            async move |this, cx| {
                let session = cx.background_spawn(async move { saved.existing() }).await;
                this.update_in(cx, |this, window, cx| {
                    let Session { files, mut dirs } = session;
                    let mut stale = open;
                    for tab in &files.tabs {
                        stale.remove(&tab.path);
                    }
                    this.editor.update(cx, |editor, cx| {
                        editor.restore(files, &stale, front.as_deref(), window, cx);
                    });
                    this.file_tree.update(cx, |tree, cx| {
                        if !replacing {
                            dirs.extend(tree.wanted_dirs());
                        }
                        tree.restore_dirs(dirs, cx);
                    });
                    this.session.restored = true;
                    this.session.branch = branch;
                    this.session.restoring = None;
                    this.remember_session(cx);
                })
                .ok();
            }
        });
        self.session.restoring = Some((branch, restore));
    }

    /// 信頼を取り消して、ブランチが分からなくなった。画面の状態はそのまま引き継ぐ。
    pub(super) fn leave_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.session.is_settled() {
            self.switch_session(None, window, cx);
            return;
        }
        self.remember_session(cx);
        self.session.branch = None;
        self.remember_session(cx);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    use gpui_kit::component::input::Position;

    use super::{BRANCH_LIMIT, SavedSessions, Session};
    use crate::editor_tabs::{EditorView, SavedTab, SavedTabs};
    use crate::project_states::ProjectState as _;

    fn tabs(paths: &[&Path], active: Option<&Path>) -> SavedTabs {
        SavedTabs {
            tabs: paths
                .iter()
                .map(|path| SavedTab {
                    path: path.to_path_buf(),
                    view: EditorView {
                        cursor: Position::new(3, 4),
                        scroll: (-5., -60.),
                        ..EditorView::default()
                    },
                })
                .collect(),
            active: active.map(Path::to_path_buf),
            tentative: None,
        }
    }

    /// `name` だけを開いた状態。
    fn session(name: &str) -> Session {
        Session {
            files: tabs(&[Path::new(name)], Some(Path::new(name))),
            dirs: BTreeSet::from([PathBuf::from("/proj/src")]),
        }
    }

    #[test]
    fn each_branch_has_its_own_session() {
        let mut sessions = SavedSessions::default();
        assert!(sessions.record(Some("main"), session("/a")));
        assert!(sessions.record(Some("feature"), session("/b")));
        assert!(sessions.record(None, session("/c")));

        assert_eq!(sessions.get_or_latest(Some("main")), Some(&session("/a")));
        assert_eq!(
            sessions.get_or_latest(Some("feature")),
            Some(&session("/b"))
        );
        assert_eq!(sessions.get_or_latest(None), Some(&session("/c")));
    }

    #[test]
    fn an_unknown_branch_gets_the_latest_session() {
        let mut sessions = SavedSessions::default();
        assert_eq!(sessions.get_or_latest(Some("main")), None);

        sessions.record(Some("main"), session("/a"));
        sessions.record(Some("feature"), session("/b"));
        sessions.record(Some("main"), session("/c"));

        assert_eq!(sessions.get_or_latest(Some("other")), Some(&session("/c")));
        assert_eq!(sessions.get_or_latest(None), Some(&session("/c")));
    }

    #[test]
    fn recording_the_latest_session_again_reports_no_change() {
        let mut sessions = SavedSessions::default();
        sessions.record(Some("main"), session("/a"));
        assert!(!sessions.record(Some("main"), session("/a")));
        // ブランチが違えば、同じ中身でも変化。
        assert!(sessions.record(Some("feature"), session("/a")));
        // 先頭でないブランチは、同じ中身でも先頭に移る。
        assert!(sessions.record(Some("main"), session("/a")));
    }

    #[test]
    fn only_the_most_recent_branches_are_kept() {
        let mut sessions = SavedSessions::default();
        for n in 0..=BRANCH_LIMIT {
            sessions.record(Some(&format!("b{n}")), session(&format!("/{n}")));
        }

        assert_eq!(BRANCH_LIMIT, 20);
        assert_eq!(sessions.0.len(), BRANCH_LIMIT);
        // 最も古い b0 は忘れ、最後に記録したものを引き継ぐ。
        assert_eq!(
            sessions.get_or_latest(Some("b0")),
            Some(&session(&format!("/{BRANCH_LIMIT}")))
        );
        assert_eq!(sessions.get_or_latest(Some("b1")), Some(&session("/1")));
    }

    #[test]
    fn sessions_are_written_as_one_field_on_one_line_and_read_back() {
        let mut sessions = SavedSessions::default();
        sessions.record(Some("main"), session("/with\ttab/and\nbreak"));
        sessions.record(None, session("/日本語.txt"));

        let text = sessions.serialize();

        assert!(!text.contains(['\t', '\n']), "{text}");
        assert_eq!(SavedSessions::parse(&[&text]), Some(sessions));
    }

    #[test]
    fn a_broken_field_is_not_read() {
        assert_eq!(SavedSessions::parse(&["{broken"]), None);
        assert_eq!(SavedSessions::parse(&[]), None);
    }

    #[test]
    fn paths_that_are_not_utf8_are_dropped() {
        use std::os::unix::ffi::OsStrExt as _;
        let broken = PathBuf::from(std::ffi::OsStr::from_bytes(b"/proj/\xff"));
        let ok = Path::new("/proj/ok");
        let session = Session {
            files: tabs(&[&broken, ok], Some(&broken)),
            dirs: BTreeSet::from([broken.clone(), ok.to_path_buf()]),
        };

        assert_eq!(
            session.without_unprintable_paths(),
            Session {
                files: tabs(&[ok], None),
                dirs: BTreeSet::from([ok.to_path_buf()]),
            }
        );
    }

    #[test]
    fn missing_files_and_directories_are_not_restored() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        let sub = dir.path().join("sub");
        std::fs::write(&file, "").unwrap();
        std::fs::create_dir(&sub).unwrap();
        let missing = dir.path().join("missing");
        // ディレクトリになったファイルと、ファイルになったディレクトリも戻さない。
        let session = Session {
            files: tabs(&[&missing, &file, &sub], Some(&file)),
            dirs: BTreeSet::from([missing.clone(), sub.clone(), file.clone()]),
        };

        assert_eq!(
            session.existing(),
            Session {
                files: tabs(&[&file], Some(&file)),
                dirs: BTreeSet::from([sub]),
            }
        );
    }
}
