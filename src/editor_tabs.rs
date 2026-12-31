//! 中央のペイン。開いたファイルをタブに並べ、前面のタブをエディタで編集する。
//! マークダウンと SVG は、プレビュー（`preview`）に切り替えられる。
//! 画像（`ImageView`）と、ファイルの新旧の比較（`DiffView`）も、同じ並びのタブに出す。

mod annotations;
mod bookmarks;
mod breakpoints;
mod changes;
mod code_assist;
mod commands;
mod completed_call;
mod content;
mod file_links;
mod go_to_line;
mod gutter;
mod history;
mod inlay_hints;
mod latest;
mod local_history;
mod name_colors;
mod occurrences;
mod panes;
mod places;
mod preview;
mod recent;
mod revision;
mod saved_tabs;
mod servers;
mod splits;
mod structure;
mod tab_drag;
mod tab_menu;
mod tentative;
mod test_marks;
mod vim_actions;
mod vim_bar;
mod vim_input;
mod vim_keys;

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::lock::Mutex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    Editor, EditorState, GoToDefinition, InputEditsEvent, InputEvent, InputHitArea,
    LineDecorationCollection, Position, Rope, RopeExt as _, TabSize, default_context_menu,
};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    Render, SharedString, Styled, Subscription, Task, TestSupportExt as _, Window, actions, div,
    prelude::FluentBuilder as _,
};

use crate::call_hierarchy::ShowCallHierarchy;
use crate::conflict_view::ConflictView;
use crate::debugger::Debugger;
use crate::dependencies::{self, DependencyVersions};
use crate::diff_view::DiffView;
use crate::document::{LoadError, SaveOverError, fingerprint};
use crate::editing::TextChange;
use crate::editing::selection::Expansions;
use crate::editor_scroll::center_cursor;
use crate::file_ops::{display_name, rebase};
use crate::file_watcher::FileChanges;
use crate::git::Comparison;
use crate::git_state::GitState;
use crate::github::{Github, Page, PageKey};
use crate::graphql_schemas::GraphqlSchemas;
use crate::image_view::ImageView;
use crate::languages::PLAIN_TEXT;
use crate::local_history::LocalHistory;
use crate::local_history::view::{LocalHistoryView, Target};
use crate::localization::{tr, tr_format};
use crate::notifications::Notice;
use crate::path_location::PathLocation;
use crate::settings::Settings;
use crate::workbench::local_history::ShowLocalHistory;
use crate::{
    document, external_files, file_types, languages, open_source_licenses, shutdown, unopenable,
    unsaved_dialog,
};
use annotations::Annotations;
pub use bookmarks::ToggleBookmark;
use changes::Changes;
pub use changes::{NextChange, PreviousChange, RevertChange};
use code_assist::ListFiles;
pub use commands::{
    AcceptCompletion, CompleteStatement, DeleteLine, DuplicateLine, ExpandSelection, FindUsages,
    GoToLine, JoinLines, MoveLineDown, MoveLineUp, OrganizeImports, ReformatCode, ShrinkSelection,
    StartNewLine, StartNewLineBefore, ToggleBlockComment, ToggleCase, ToggleLineComment,
    parse_position,
};
use content::{Content, OpenError};
use file_links::Links;
pub use go_to_line::prompt_for_line;
use history::{History, Place};
pub use panes::SavedPanes;
use panes::{PaneId, Panes, TabAt};
pub use places::{GoToImplementation, GoToTypeDefinition};
use preview::Shown;
use recent::RecentFiles;
pub use recent::RecentFilesStore;
use revision::Revision;
pub use saved_tabs::{EditorView, Layout, SavedTab, SavedTabs};
use servers::Answers;
use splits::PaneFocus;
use structure::OpenStructure;
pub use structure::{ShowStructure, SymbolServers};
pub use tentative::Tenure;
use test_marks::TestMarks;
pub use test_marks::TestRequest;
use vim_input::{VimFile, VimWindow};

actions!(
    editor_tabs,
    [
        /// 前面のファイルを保存する。
        Save,
        /// 前面のタブを閉じる。
        CloseTab,
        /// 右のタブを前面に出す。
        NextTab,
        /// 左のタブを前面に出す。
        PreviousTab,
        /// マークダウンか SVG の、エディタとプレビューを切り替える。
        TogglePreview,
        /// マークダウンか SVG の、エディタとプレビューを並べる。並べていればエディタだけに戻す。
        ToggleSplitPreview,
        /// 定義へ移動する前の場所に戻る。プロジェクトのウィンドウが受ける。
        GoBack,
        /// 戻る前の場所に進む。プロジェクトのウィンドウが受ける。
        GoForward,
        /// カーソルの位置の名前を、使っている所もまとめて変える。プロジェクトのウィンドウが受ける。
        RenameSymbol,
        /// カーソルの行のブレークポイントを、置くか取り除く。
        ToggleBreakpoint,
        /// 前面のタブを、右に作る分割に移す。
        SplitRight,
        /// 前面のタブを、下に作る分割に移す。
        SplitDown,
        /// 次の分割に移る。
        FocusNextSplit,
        /// 前の分割に移る。
        FocusPreviousSplit,
        /// 前面のタブを、次の分割に移す。
        MoveTabToNextSplit
    ]
);

pub const CONTEXT: &str = "EditorTabs";

/// 編集が止まってから、自動で保存するまでの時間。
pub(crate) const AUTO_SAVE_DELAY: Duration = Duration::from_secs(1);

/// 開いたファイルの出来事。言語サーバーなど、ファイルの中身を見るものに知らせる。
pub enum EditorTabsEvent {
    Opened {
        path: PathBuf,
        editor: Entity<EditorState>,
    },
    Saved(Entity<EditorState>),
    Closed(Entity<EditorState>),
    /// 開いたまま、ファイルのパスが変わった。
    Renamed {
        path: PathBuf,
        editor: Entity<EditorState>,
    },
    /// 範囲の行を整形する。
    Reformat {
        editor: Entity<EditorState>,
        range: Range<usize>,
    },
    /// 開いたまま、利用者がファイルの種類を選び直した。
    TypeChanged {
        path: PathBuf,
        editor: Entity<EditorState>,
    },
    /// ファイルの中のパスから、エディタで開かないもの（ディレクトリなど）へ移動する。
    ShowPath(PathLocation),
}

impl EventEmitter<EditorTabsEvent> for EditorTabs {}
impl EventEmitter<Notice> for EditorTabs {}

/// 開いたファイルのどこにカーソルを置くか。テキストから位置を決める。
pub type Placement = Box<dyn FnOnce(&Rope) -> Position>;

/// 開いたファイルを、どう見せるか。
enum Arrival {
    /// 前面に出すだけで、見せ方は変えない。
    Front,
    /// カーソルを置く。エディタでしか見せられない。
    At(Placement),
    /// プレビューのリンクから開いた。リンク元と同じ `layout` で見せ、`anchor` の見出しに移る。
    Linked {
        layout: Layout,
        anchor: Option<String>,
    },
}

pub struct EditorTabs {
    /// プロジェクトのディレクトリ。プレビューのリンクと画像は、この中のファイルだけを扱う。
    /// プロジェクトのない単体のファイルのウィンドウでは `None`。
    root: Option<PathBuf>,
    tabs: Panes<OpenTab>,
    /// 分割のそれぞれのフォーカス。分割していなければ空。
    pane_focus: Vec<PaneFocus>,
    /// ドラッグしているタブを離したときの行き先。
    drop_target: Option<tab_drag::DropTarget>,
    /// 仮のタブのファイル。1 つの分割に 1 つまで。閉じたら除く。
    tentative: Vec<PathBuf>,
    _preview_setting: Subscription,
    /// 読み込み中のファイル。続けてクリックされても 2 つ開かない。
    loading: Vec<Loading>,
    /// 次に作る `UnloadedFile` の番号。
    next_unloaded: u64,
    history: History,
    recent: RecentFiles,
    /// 次にエディタとプレビューを並べるときの、エディタの幅の割合。
    split_ratio: f32,
    /// ファイルの中のパスか名前の、指す先を調べている移動。
    following: Option<Task<()>>,
    /// 型の宣言を探すときに、プロジェクトのファイルを調べる。
    list_files: Option<ListFiles>,
    focus_handle: FocusHandle,
    vim: VimWindow,
    _vim: [Subscription; 2],
    /// 依存の行の右に重ねる版。
    versions: Option<(Entity<DependencyVersions>, Subscription)>,
    /// 設定に書かれたリモートのスキーマ。取得の案内を、エディタの上に出す。
    schemas: Option<(Entity<GraphqlSchemas>, Subscription)>,
    /// ブレークポイントと、デバッグで止まっている所。
    debugger: Option<(Entity<Debugger>, Subscription)>,
    /// HEAD からの変更を調べるリポジトリ。
    git: Option<changes::Source>,
    /// 変更前の行を見せている小窓。
    change_popup: Option<changes::Popup>,
    /// テストの行の、実行のボタン。
    tests: Option<TestMarks>,
    /// 本文に重ねるものを尋ねる言語サーバー。
    servers: Option<servers::Source>,
    /// 開いている、ファイルの構造か、移動する先の候補の一覧。
    structure: Option<OpenStructure>,
    /// 行の左に出すブックマーク。プロジェクトのないウィンドウでは `None`。
    bookmarks: Option<bookmarks::Source>,
    /// 保存などの直前の内容を残す所。プロジェクトのないウィンドウでは `None`。
    local_history: Option<LocalHistory>,
}

/// 初めて開くので、読んでいるファイル。
struct Loading {
    path: PathBuf,
    /// 頼んだときに使っていた分割。ここに開く。
    pane: PaneId,
    arrival: Arrival,
    /// 読み終えたら、フォーカスを移すか。
    focus: bool,
    tenure: Tenure,
}

enum OpenTab {
    File(OpenFile),
    Image(ImageFile),
    Unloaded(UnloadedFile),
    Diff(Entity<DiffView>),
    Conflict(Entity<ConflictView>),
    LocalHistory(Entity<LocalHistoryView>),
    /// GitHub の issue・プルリクエストの詳細か、作成の画面。
    Github(Page),
}

impl OpenTab {
    /// 編集しているファイル。まだ読んでいないファイルと、画像・比較のタブなら `None`。
    fn file(&self) -> Option<&OpenFile> {
        match self {
            Self::File(file) => Some(file),
            Self::Image(_)
            | Self::Unloaded(_)
            | Self::Diff(_)
            | Self::Conflict(_)
            | Self::LocalHistory(_)
            | Self::Github(_) => None,
        }
    }

    fn file_mut(&mut self) -> Option<&mut OpenFile> {
        match self {
            Self::File(file) => Some(file),
            Self::Image(_)
            | Self::Unloaded(_)
            | Self::Diff(_)
            | Self::Conflict(_)
            | Self::LocalHistory(_)
            | Self::Github(_) => None,
        }
    }

    /// ファイルのタブのパス。まだ読んでいないものも含む。
    fn path(&self) -> Option<&Path> {
        match self {
            Self::File(file) => Some(&file.path),
            Self::Image(file) => Some(&file.path),
            Self::Unloaded(file) => Some(&file.path),
            Self::Diff(_) | Self::Conflict(_) | Self::LocalHistory(_) | Self::Github(_) => None,
        }
    }

    /// タブに出す名前。
    fn label(&self, cx: &App) -> SharedString {
        match self {
            Self::File(file) => file.name.clone(),
            Self::Image(file) => file.name.clone(),
            Self::Unloaded(file) => file.name.clone(),
            Self::Diff(view) => view.read(cx).title(),
            Self::Conflict(view) => view.read(cx).title(),
            Self::LocalHistory(view) => view.read(cx).title(),
            Self::Github(page) => page.title(cx),
        }
    }

    /// ほかのタブと見分ける名前。位置と違い、タブが増減しても変わらない。
    fn key(&self, cx: &App) -> String {
        match self {
            Self::File(OpenFile { path, .. })
            | Self::Image(ImageFile { path, .. })
            | Self::Unloaded(UnloadedFile { path, .. }) => path.display().to_string(),
            Self::Diff(view) => {
                let comparison = view.read(cx).comparison();
                // 題は言語で変わるので、版で見分ける。
                let revisions = comparison.revisions();
                format!("diff:{revisions:?}:{}", comparison.file().path())
            }
            Self::Conflict(view) => format!("conflict:{}", view.read(cx).path()),
            Self::LocalHistory(view) => match view.read(cx).target() {
                Target::File(path) => format!("local-history:{}", path.display()),
                Target::Deleted => "deleted-files".to_owned(),
            },
            Self::Github(page) => format!("github:{:?}", page.key()),
        }
    }

    fn is_dirty(&self) -> bool {
        self.file().is_some_and(|file| file.revision.is_dirty())
    }
}

/// 画像のタブ。見せるだけで、編集も保存もしない。
struct ImageFile {
    path: PathBuf,
    name: SharedString,
    view: Entity<ImageView>,
}

/// 前に開いていた状態から戻したが、まだ読んでいないファイル。初めて前面に出たときに読む
/// （裏のタブの分まで、メモリと言語サーバーを使わないように）。
struct UnloadedFile {
    /// 読み終えたときに、どのタブの結果かを見分ける（待つ間に、パスも位置も変わりうる）。
    id: u64,
    path: PathBuf,
    name: SharedString,
    view: EditorView,
    /// `view` より優先する見せ方。
    arrival: Arrival,
    loading: bool,
}

impl Arrival {
    /// `current` の見せ方だったファイルを、どう見せるか。
    fn layout(&self, current: Layout) -> Layout {
        match self {
            Self::At(_) if current == Layout::Preview => Layout::Editor,
            Self::Front | Self::At(_) => current,
            Self::Linked { layout, .. } => *layout,
        }
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "それぞれ別の理由で決まり、組み合わせに制約がない"
)]
struct OpenFile {
    path: PathBuf,
    name: SharedString,
    state: Entity<EditorState>,
    /// ファイルの種類（[`file_types::language_of`]）。
    language: &'static str,
    tab_size: TabSize,
    /// 大きいので、ハイライトと言語サーバーを使わずに開いているか。
    light: bool,
    /// 外部ファイルか同梱したライセンス文なので、書き換えも保存もしないか。
    readonly: bool,
    /// 折り返さないと重い行があるので、折り返しているか。
    wrapped: bool,
    revision: Revision,
    /// 最後に読むか書いたときの、ディスク上の中身の指紋。外で変えられたかを見分ける。
    on_disk: u64,
    /// このファイルのディスクとのやり取りを 1 つずつにする。結果を反映し終えるまで持つ。
    disk: Arc<Mutex<()>>,
    /// 自動保存を止めているか。外での変更とぶつかったか、保存に失敗した後、解消するまで止める。
    auto_save_paused: bool,
    /// 編集が止まるのを待っている自動保存。次の編集で置き換える。
    auto_save: Option<Task<()>>,
    /// カーソルの行を中央に寄せるために、最初に描かれるのを待っている購読。
    centering: Option<Subscription>,
    /// エディタの代わりか、エディタと並べて出しているプレビュー。
    preview: Option<Box<Shown>>,
    /// 選択範囲を広げた履歴。本文か選択がほかで変わったら捨てる。
    expansions: Box<Expansions>,
    /// 補完で `()` まで入れた直後の、カーソルの位置。次の編集かキーで捨てる。
    completed_call: Option<usize>,
    vim: Box<VimFile>,
    /// 言語サーバーを使わずに付けた、補完と定義の受け口。
    links: Option<Box<Links>>,
    /// 行の左に出す、最後に変えたコミット。
    annotations: Option<Box<Annotations>>,
    /// 行の左の印。出すものがないファイルなら `None`。
    gutter: Option<Box<LineDecorationCollection>>,
    /// HEAD からの変更。Git で調べないファイルなら `None`。
    changes: Option<Box<Changes>>,
    /// 言語サーバーに尋ねて、本文に重ねたもの。
    answers: Box<Answers>,
    _changes: Subscription,
    _edits: Subscription,
    _selections: Subscription,
}

impl OpenFile {
    /// ハイライトと字下げの幅を `language` のものにする。
    fn set_language(&mut self, language: &'static str, cx: &mut App) {
        self.language = language;
        self.tab_size.tab_size = languages::indent_width(language);
        // 言語サーバーと同じく、今の大きさで決め直す。
        let limit = document::light_bytes(&self.path, language);
        self.light = self.state.read(cx).text().len() > limit;
        let highlighted = if self.light { PLAIN_TEXT } else { language };
        let tab_size = self.tab_size;
        self.state.update(cx, |state, cx| {
            state.set_highlighter(highlighted, cx);
            state.set_tab_size(tab_size, cx);
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveMode {
    /// 利用者が頼んだ保存。外での変更を上書きし、なくなったファイルは作り直す。
    Explicit,
    /// 自動保存。未保存の変更があり、ディスクの中身が最後に見たときのままなら書く。
    Auto,
}

/// `path` か、それを含むディレクトリが変わったか。
fn is_touched(changes: &FileChanges, path: &Path) -> bool {
    changes.needs_rescan()
        || path
            .ancestors()
            .any(|ancestor| changes.paths().contains(ancestor))
}

impl EditorTabs {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            root: None,
            tabs: Panes::new(),
            pane_focus: Vec::new(),
            drop_target: None,
            tentative: Vec::new(),
            _preview_setting: Self::watch_preview_setting(cx),
            loading: Vec::new(),
            next_unloaded: 0,
            history: History::default(),
            recent: RecentFiles::default(),
            split_ratio: 0.5,
            following: None,
            list_files: None,
            focus_handle: cx.focus_handle(),
            vim: VimWindow::default(),
            _vim: Self::watch_vim(cx),
            versions: None,
            schemas: None,
            debugger: None,
            git: None,
            change_popup: None,
            tests: None,
            servers: None,
            structure: None,
            bookmarks: None,
            local_history: None,
        }
    }

    /// `root` のプロジェクトのタブにする。最近のファイルは、前に開いたときの続きになる。
    pub fn with_root(mut self, root: PathBuf, cx: &App) -> Self {
        self.recent = RecentFiles::load(&root, cx);
        self.root = Some(root);
        self
    }

    /// 依存を書くファイルに重ねる版を、`versions` から読む。
    pub fn show_versions(&mut self, versions: Entity<DependencyVersions>, cx: &mut Context<Self>) {
        let changes = cx.observe(&versions, |_, _, cx| cx.notify());
        self.versions = Some((versions, changes));
    }

    pub fn show_schemas(&mut self, schemas: Entity<GraphqlSchemas>, cx: &mut Context<Self>) {
        let changes = cx.observe(&schemas, |_, _, cx| cx.notify());
        self.schemas = Some((schemas, changes));
    }

    /// `path` を開いて前面に出す。開いていればそのタブを前面に出す。
    pub fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_at(path, None, window, cx);
    }

    /// `path` を仮に開く。[`Self::open`] と違い、ほかの所にあるフォーカスを奪わない。
    pub fn show(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.arrive(path, Arrival::Front, false, Tenure::Tentative, window, cx);
    }

    /// `path` を開いて前面に出し、`placement` があればそこにカーソルを置く。
    pub fn open_at(
        &mut self,
        path: PathBuf,
        placement: Option<Placement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let arrival = placement.map_or(Arrival::Front, Arrival::At);
        self.arrive(path, arrival, true, Tenure::Kept, window, cx);
    }

    /// `path` を開いて前面に出し、`arrival` に合わせて見せる。`focus` なら、フォーカスも移す。
    /// すでに開いているタブは、`tenure` で残すことはあっても、仮には戻さない。
    fn arrive(
        &mut self,
        path: PathBuf,
        arrival: Arrival,
        focus: bool,
        tenure: Tenure,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if tenure == Tenure::Kept {
            self.keep(&path, cx);
        }
        // ほかの分割で開いていれば、そちらに移る（1 つのファイルの本文を、2 つに分けない）。
        if let Some(at) = self.tabs.position(|tab| tab.path() == Some(&path)) {
            if let Some(OpenTab::Unloaded(file)) = self.tabs.get_mut(at) {
                // 読み終えてから見せる。
                if !matches!(arrival, Arrival::Front) {
                    file.arrival = arrival;
                }
                self.bring_to_front(at, focus, window, cx);
            } else {
                self.present(at, arrival, focus, window, cx);
            }
            return;
        }
        if let Some(loading) = self.loading.iter_mut().find(|file| file.path == path) {
            // ダブルクリックの 2 度目は、1 度目で読んでいる間に届く。
            loading.focus |= focus;
            if tenure == Tenure::Kept {
                loading.tenure = tenure;
            }
            return;
        }
        let pane = self.tabs.active_pane();
        if tenure.is_tentative(cx) {
            // 読んでいる途中の仮のファイルは、もう見せない（後から読み終えて、これを置き換える）。
            self.loading
                .retain(|loading| loading.pane != pane || !loading.tenure.is_tentative(cx));
        }
        self.loading.push(Loading {
            path: path.clone(),
            pane,
            arrival,
            focus,
            tenure,
        });
        cx.spawn_in(window, async move |this, cx| {
            let loaded = cx
                .background_spawn({
                    let path = path.clone();
                    async move { content::load(&path) }
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let Some(ix) = this.loading.iter().position(|file| file.path == path) else {
                    return;
                };
                let Loading {
                    pane,
                    arrival,
                    focus,
                    tenure,
                    ..
                } = this.loading.remove(ix);
                // 読んでいる間に、前の状態から戻したタブができていた。
                if this
                    .tabs
                    .position(|tab| tab.path() == Some(&path))
                    .is_some()
                {
                    this.arrive(path, arrival, focus, tenure, window, cx);
                    return;
                }
                match loaded {
                    Ok(content) => {
                        let tab = this.tab_for(path.clone(), content, window, cx);
                        let at = this.tabs.insert_in(pane, tab);
                        this.present(at, arrival, focus, window, cx);
                        // 前の仮のタブにあったフォーカスを移してから、それを閉じる。
                        if tenure.is_tentative(cx) {
                            this.replace_tentative(path, cx);
                        }
                    }
                    Err(error) => Self::report_failure(&path, error, window, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// `path` を開けなかったことを知らせる。読めても見せられないファイルには、ほかの開き方を出す。
    fn report_failure(path: &Path, error: OpenError, window: &mut Window, cx: &mut Context<Self>) {
        match error {
            OpenError::Unreadable(error) => {
                let name = display_name(path);
                cx.emit(Notice::error(error.to_string()).title(tr_format!(
                    "{name} を開けません",
                    "Couldn't open {name}",
                    "{name}을(를) 열 수 없습니다"
                )));
            }
            OpenError::Unopenable(reason) => {
                unopenable::show(path.to_path_buf(), reason, window, cx);
            }
        }
    }

    /// 定義などへ移動する。`open_at` と同じく開き、いまの場所を戻る先として覚える。
    pub fn jump_to(
        &mut self,
        path: PathBuf,
        placement: Placement,
        tenure: Tenure,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(from) = self.current_place(cx) {
            self.history.record(from);
        }
        self.arrive(path, Arrival::At(placement), true, tenure, window, cx);
        cx.notify();
    }

    /// `state` のファイルの中で、`from` から定義へ移動した。`from` を戻る先として覚える。
    pub fn jumped_within(
        &mut self,
        state: &Entity<EditorState>,
        from: Position,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.file_of(state) else {
            return;
        };
        let path = file.path.clone();
        self.history.record(Place { path, cursor: from });
        cx.notify();
    }

    /// 前面のエディタの中で `position` へ移動し、いまの場所を戻る先として覚える。
    pub fn go_to(&mut self, position: Position, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(at), Some(from)) = (self.tabs.active(), self.current_place(cx)) else {
            return;
        };
        self.history.record(from);
        self.place_cursor(at, Box::new(move |_| position), window, cx);
        cx.notify();
    }

    pub fn can_go_back(&self) -> bool {
        self.history.can_go_back()
    }

    pub fn can_go_forward(&self) -> bool {
        self.history.can_go_forward()
    }

    /// 定義へ移動する前の場所に戻る。離れるファイルのタブは、仮のものでなければ開いたままにする。
    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.travel(History::go_back, window, cx);
    }

    /// 戻る前の場所に進む。
    pub fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.travel(History::go_forward, window, cx);
    }

    fn travel(
        &mut self,
        step: impl FnOnce(&mut History, Option<Place>) -> Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // ファイルを読んでいる間は、いまの場所が決まらない。続けて動くと、後から読み終えた
        // ファイルが前面に出てしまう。
        if !self.loading.is_empty() || matches!(self.tabs.active_item(), Some(OpenTab::Unloaded(_)))
        {
            return;
        }
        let current = self.current_place(cx);
        if let Some(Place { path, cursor }) = step(&mut self.history, current) {
            let arrival = Arrival::At(Box::new(move |_| cursor));
            self.arrive(path, arrival, true, Tenure::Tentative, window, cx);
        }
        cx.notify();
    }

    /// 前面のエディタのカーソルの場所。
    fn current_place(&self, cx: &App) -> Option<Place> {
        let file = self.tabs.active_item()?.file()?;
        Some(Place {
            path: file.path.clone(),
            cursor: file.state.read(cx).cursor_position(),
        })
    }

    /// `comparison` の新旧の比較を開いて前面に出す。開いていればそのタブを前面に出す。
    pub fn open_diff(
        &mut self,
        comparison: Comparison,
        git: &Entity<GitState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.tabs.position(|tab| match tab {
            OpenTab::Diff(view) => view.read(cx).comparison().is_same_target(&comparison),
            _ => false,
        });
        let at = open.unwrap_or_else(|| {
            let view = cx.new(|cx| DiffView::new(comparison, git, window, cx));
            self.tabs.insert(OpenTab::Diff(view))
        });
        self.activate(at, window, cx);
    }

    /// `path`（リポジトリの最上位からの相対パス）の競合を解決するタブを開いて前面に出す。
    pub fn open_conflict(
        &mut self,
        path: String,
        git: &Entity<GitState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self
            .tabs
            .position(|tab| matches!(tab, OpenTab::Conflict(view) if view.read(cx).path() == path));
        let at = open.unwrap_or_else(|| {
            let editor = cx.entity().downgrade();
            let view = cx.new(|cx| ConflictView::new(path, git, editor, window, cx));
            self.tabs.insert(OpenTab::Conflict(view))
        });
        self.activate(at, window, cx);
    }

    /// 前面の、競合を解決するタブのファイル。
    pub fn active_conflict<'a>(&self, cx: &'a App) -> Option<&'a str> {
        match self.tabs.active_item()? {
            OpenTab::Conflict(view) => Some(view.read(cx).path()),
            _ => None,
        }
    }

    /// 比較と、競合を解決するタブをすべて閉じる。
    pub fn close_diffs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remove_where(
            |tab| matches!(tab, OpenTab::Diff(_) | OpenTab::Conflict(_)),
            cx,
        ) {
            self.show_active(true, window, cx);
        }
    }

    /// GitHub の `key` の画面を開いて前面に出す。開いていればそのタブを前面に出す。
    pub fn open_github(
        &mut self,
        key: &PageKey,
        github: &Entity<Github>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self
            .tabs
            .position(|tab| matches!(tab, OpenTab::Github(page) if page.key() == key));
        let at = open.unwrap_or_else(|| {
            let page = Page::new(key, github, window, cx);
            self.tabs.insert(OpenTab::Github(page))
        });
        self.activate(at, window, cx);
    }

    /// GitHub の `key` の画面を、確かめずに閉じる。
    pub fn close_github_page(
        &mut self,
        key: &PageKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.remove_where(
            |tab| matches!(tab, OpenTab::Github(page) if page.key() == key),
            cx,
        ) {
            self.show_active(true, window, cx);
        }
    }

    /// 閉じると失う、GitHub に送っていない書きかけがあるか。
    pub fn has_drafts(&self, cx: &App) -> bool {
        self.tabs
            .iter()
            .any(|tab| matches!(tab, OpenTab::Github(page) if page.has_draft(cx)))
    }

    /// GitHub のタブをすべて閉じる。
    pub fn close_github(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remove_where(|tab| matches!(tab, OpenTab::Github(_)), cx) {
            self.show_active(true, window, cx);
        }
    }

    /// `at` のタブで編集しているファイル。
    fn file(&self, at: TabAt) -> Option<&OpenFile> {
        self.tabs.get(at)?.file()
    }

    /// `state` で編集しているファイル。
    fn file_of(&mut self, state: &Entity<EditorState>) -> Option<&mut OpenFile> {
        let at = self.position_of(state)?;
        self.tabs.get_mut(at)?.file_mut()
    }

    /// `state` で編集しているファイルのタブの位置。
    fn position_of(&self, state: &Entity<EditorState>) -> Option<TabAt> {
        self.tabs
            .position(|tab| tab.file().is_some_and(|file| file.state == *state))
    }

    /// `placement` の位置にカーソルを置き、その行を中央に寄せる。
    fn place_cursor(
        &mut self,
        at: TabAt,
        placement: Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.tabs.get_mut(at).and_then(OpenTab::file_mut) else {
            return;
        };
        let centered = file.state.update(cx, |state, cx| {
            let position = placement(state.text());
            state.set_cursor_position(position, window, cx);
            center_cursor(state, cx)
        });
        // 開いたばかりのエディタは、一度描かれて大きさが決まってから寄せる。
        file.centering = (!centered).then(|| {
            cx.observe(&file.state, |this, state, cx| {
                if state.update(cx, center_cursor)
                    && let Some(file) = this.file_of(&state)
                {
                    file.centering = None;
                }
            })
        });
    }

    /// 開いているファイルと、そのエディタ。
    pub fn editors(&self) -> impl Iterator<Item = (&Path, &Entity<EditorState>)> {
        self.tabs
            .iter()
            .filter_map(OpenTab::file)
            .map(|file| (file.path.as_path(), &file.state))
    }

    /// 読み終えたタブ `at` を、`arrival` に合わせて前面に出す。
    fn present(
        &mut self,
        at: TabAt,
        arrival: Arrival,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let layout = self
            .tabs
            .get(at)
            .and_then(OpenTab::file)
            .map_or(Layout::Editor, OpenFile::layout);
        self.set_layout_at(at, arrival.layout(layout), window, cx);
        self.bring_to_front(at, focus, window, cx);
        self.settle(at, arrival, window, cx);
    }

    /// 見せ方を決めたタブ `at` の、`arrival` の指す場所に移る。
    fn settle(&mut self, at: TabAt, arrival: Arrival, window: &mut Window, cx: &mut Context<Self>) {
        match arrival {
            Arrival::Front => {}
            Arrival::At(placement) => self.place_cursor(at, placement, window, cx),
            Arrival::Linked { anchor, .. } => {
                if let Some(anchor) = anchor
                    && let Some(file) = self.tabs.get_mut(at).and_then(OpenTab::file_mut)
                    && let Some(shown) = &file.preview
                {
                    shown.view.show_heading(anchor, cx);
                }
            }
        }
    }

    /// 読んだ中身を見せるタブを作る。
    fn tab_for(
        &self,
        path: PathBuf,
        content: Content,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> OpenTab {
        match content {
            Content::Text(text) => OpenTab::File(self.edit(path, text, window, cx)),
            Content::Image(image) => OpenTab::Image(ImageFile {
                name: display_name(&path).into(),
                path,
                view: cx.new(|cx| ImageView::new(image, cx)),
            }),
        }
    }

    /// 読んだ中身 `text` を編集するエディタを作る。
    fn edit(
        &self,
        path: PathBuf,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> OpenFile {
        let language = file_types::language_of(self.root.as_deref(), &path, cx);
        let tab_size = TabSize {
            tab_size: languages::indent_width(language),
            hard_tabs: document::uses_hard_tabs(&text),
        };
        let on_disk = fingerprint(&text);
        let light = text.len() > document::light_bytes(&path, language);
        let wrapped = document::needs_wrap(&text);
        let readonly =
            external_files::contains(&path, cx) || open_source_licenses::is_bundled(&path, cx);
        let state = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language(if light { PLAIN_TEXT } else { language })
                .tab_size(tab_size)
                .soft_wrap(wrapped)
                .default_value(text);
            state.set_readonly(readonly, cx);
            state
        });
        let changes = cx.subscribe_in(
            &state,
            window,
            |this, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(file) = this.file_of(state)
                {
                    let was_dirty = file.revision.is_dirty();
                    file.revision.edited();
                    file.expansions.clear();
                    if file.annotations.take().is_some() {
                        cx.notify();
                    }
                    // 止めている間も待たせる（手動の保存で再開したとき、保存中の編集を残さない）。
                    file.auto_save
                        .replace(Self::auto_save_later(state.clone(), window, cx));
                    if !was_dirty {
                        cx.notify();
                    }
                    this.keep_if_edited(state, cx);
                }
            },
        );
        let edits = cx.subscribe(&state, |this, state, event: &InputEditsEvent, cx| {
            if let Some(file) = this.file_of(&state) {
                file.vim_text_edited(event, cx);
                file.note_completed_call(event, cx);
            }
            this.move_breakpoints(&state, event, cx);
            this.move_bookmarks(&state, event, cx);
            this.changes_edited(&state, cx);
            this.answers_outdated(&state, cx);
            this.move_tests(&state, event, cx);
        });
        let selections = cx.observe(&state, |this, state, cx| {
            if let Some(file) = this.file_of(&state)
                && !file.expansions.is_empty()
            {
                file.expansions
                    .selections_changed(&state.read(cx).selections());
            }
            this.see_selection(&state, cx);
            this.close_left_change_popup(&state, cx);
            this.answers_moved(&state, cx);
        });
        cx.emit(EditorTabsEvent::Opened {
            path: path.clone(),
            editor: state.clone(),
        });
        Self::connect_links(state.clone(), cx);
        let gutter = self.gutter_for(&path, language, readonly, &state, cx);
        OpenFile {
            name: display_name(&path).into(),
            path,
            state,
            language,
            tab_size,
            light,
            readonly,
            wrapped,
            revision: Revision::default(),
            on_disk,
            disk: Arc::default(),
            auto_save_paused: false,
            auto_save: None,
            centering: None,
            preview: None,
            expansions: Box::default(),
            completed_call: None,
            vim: Box::default(),
            links: None,
            annotations: None,
            gutter,
            changes: None,
            answers: Box::default(),
            _changes: changes,
            _edits: edits,
            _selections: selections,
        }
    }

    /// `at` のファイルをまだ読んでいなければ読み、エディタか画像に替える。
    fn load_unloaded(&mut self, at: TabAt, window: &mut Window, cx: &mut Context<Self>) {
        let Some(OpenTab::Unloaded(file)) = self.tabs.get_mut(at) else {
            return;
        };
        if std::mem::replace(&mut file.loading, true) {
            return;
        }
        let id = file.id;
        let path = file.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let loaded = cx
                .background_spawn(async move { content::load(&path) })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.finish_loading(id, loaded, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn finish_loading(
        &mut self,
        id: u64,
        loaded: Result<Content, OpenError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 読んでいる間に閉じていれば、結果は要らない。
        let Some(at) = self
            .tabs
            .position(|tab| matches!(tab, OpenTab::Unloaded(file) if file.id == id))
        else {
            return;
        };
        let Some(OpenTab::Unloaded(unloaded)) = self.tabs.get_mut(at) else {
            return;
        };
        let path = unloaded.path.clone();
        let view = unloaded.view;
        let arrival = std::mem::replace(&mut unloaded.arrival, Arrival::Front);
        // 開いただけなら、フォーカスを奪わない。
        let focused = self.blank_focus().is_focused(window);
        match loaded {
            Ok(content) => {
                let loaded = self.tab_for(path, content, window, cx);
                if let Some(file) = loaded.file() {
                    file.state.update(cx, |state, cx| {
                        let offset = state.text().position_to_offset(&view.cursor);
                        state.set_selected_range(offset..offset, cx);
                        // 置き場所の指定があれば、前の位置には戻さず、そこを見せる。
                        if !matches!(arrival, Arrival::At(_)) {
                            state.set_scroll_offset(view.scroll_offset(), cx);
                        }
                    });
                }
                if let Some(tab) = self.tabs.get_mut(at) {
                    *tab = loaded;
                }
                self.set_layout_at(at, arrival.layout(view.layout), window, cx);
                let front = self.tabs.active() == Some(at);
                self.settle(at, arrival, window, cx);
                self.show_active(front && focused, window, cx);
            }
            Err(error) => {
                self.remove(at, cx);
                self.show_active(focused, window, cx);
                Self::report_failure(&path, error, window, cx);
            }
        }
    }

    fn activate(&mut self, at: TabAt, window: &mut Window, cx: &mut Context<Self>) {
        self.bring_to_front(at, true, window, cx);
    }

    /// `at` のタブを前面に出す。`focus` でなくても、隠れるタブにあったフォーカスは移す。
    fn bring_to_front(
        &mut self,
        at: TabAt,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = focus || self.focus_handle.contains_focused(window, cx);
        self.tabs.activate(at);
        self.show_active(focus, window, cx);
    }

    /// 前面のタブを見せる。まだ読んでいなければ読む。`focus` なら、フォーカスも移す。
    /// タブや分割が増減した後に、必ず呼ぶ。
    fn show_active(&mut self, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.watch_panes(window, cx);
        self.consult_servers(cx);
        // CLI などから開くと、信頼の確認などのダイアログが出ていることがある。その裏のエディタに、
        // 打った文字を届けない。
        let focus = focus && !window.has_active_dialog(cx);
        match self.tabs.active_item() {
            Some(OpenTab::File(file)) if focus => {
                if file.shows_editor() {
                    file.state.update(cx, |state, cx| state.focus(window, cx));
                } else {
                    file.focus_target(cx).focus(window, cx);
                }
            }
            Some(OpenTab::Diff(view)) if focus => {
                view.update(cx, |view, cx| view.focus(window, cx));
            }
            Some(OpenTab::Conflict(view)) if focus => {
                view.update(cx, |view, cx| view.focus(window, cx));
            }
            Some(OpenTab::LocalHistory(view)) if focus => {
                view.update(cx, |view, cx| view.focus(window, cx));
            }
            Some(OpenTab::Github(page)) if focus => page.focus(window, cx),
            // 画像には、フォーカスを受けるものがない。読んでいないファイルは、読み終えたら
            // ここからエディタに移す。
            Some(OpenTab::Image(_) | OpenTab::Unloaded(_)) | None if focus => {
                self.blank_focus().focus(window, cx);
            }
            _ => {}
        }
        self.note_recent(cx);
        self.load_fronts(window, cx);
        self.refresh_changes(cx);
        cx.notify();
    }

    /// 前面のファイルを、最近のファイルの先頭にする。
    fn note_recent(&mut self, cx: &mut App) {
        if let Some(path) = self.active_path().map(Path::to_path_buf) {
            self.recent.used(path);
            self.remember_recent(cx);
        }
    }

    /// 開いているファイルのタブのパス。
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.tabs.iter().filter_map(OpenTab::path)
    }

    /// 前面のほかの、最近前面に出したファイル。新しい順。まだ前面に出していないタブを後ろに並べる。
    pub fn recent_files(&self) -> Vec<PathBuf> {
        let active = self.active_path();
        let mut files: Vec<PathBuf> = self.recent.iter().cloned().collect();
        for path in self.paths() {
            if !files.iter().any(|file| file == path) {
                files.push(path.to_path_buf());
            }
        }
        files.retain(|file| Some(file.as_path()) != active);
        files
    }

    /// 最近のファイルを覚える。単体のファイルのウィンドウには出すところがないので、覚えない。
    fn remember_recent(&self, cx: &mut App) {
        if let Some(root) = &self.root {
            self.recent.remember(root, cx);
        }
    }

    /// 開いているファイルのタブを、後で `restore` で戻せる形にしたもの。
    pub fn saved_tabs(&self, cx: &App) -> SavedTabs {
        let tabs = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let view = match tab {
                    OpenTab::File(file) => EditorView::of(file.state.read(cx), file.layout()),
                    OpenTab::Image(_) => EditorView::default(),
                    OpenTab::Unloaded(file) => file.view,
                    OpenTab::Diff(_)
                    | OpenTab::Conflict(_)
                    | OpenTab::LocalHistory(_)
                    | OpenTab::Github(_) => return None,
                };
                Some(SavedTab {
                    path: tab.path()?.to_path_buf(),
                    view,
                })
            })
            .collect();
        SavedTabs {
            tabs,
            active: self.active_path().map(Path::to_path_buf),
            tentative: self.tentative.clone(),
            panes: self.tabs.saved(OpenTab::path),
        }
    }

    /// `saved` のファイルを、その順のタブに並べる。すでに開いているものは、そのまま使う。
    ///
    /// ほかのタブは後ろに残し、そのうち `stale` のファイルは閉じる（未保存の変更があれば残す）。
    /// 前面のタブが `front` から変わっていれば、利用者が選んだものなので変えない。
    pub fn restore(
        &mut self,
        saved: SavedTabs,
        stale: &HashSet<PathBuf>,
        front: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused = self.focus_handle.contains_focused(window, cx);
        // 分割は作り直すので、分割そのものにあったフォーカスは移し直す。
        let on_blank = self.blank_focus().is_focused(window);
        let keep_front =
            self.tabs.active().is_some() && (saved.active.is_none() || self.active_path() != front);
        let is_stale =
            |tab: &OpenTab| !tab.is_dirty() && tab.path().is_some_and(|path| stale.contains(path));
        let front_removed = self.tabs.active_item().is_some_and(is_stale);
        self.remove_where(is_stale, cx);
        let (tabs, active) = self.tabs.take();
        let mut rest: Vec<(bool, OpenTab)> = tabs
            .into_iter()
            .enumerate()
            .map(|(ix, tab)| (active == Some(ix), tab))
            .collect();
        // 残るタブとして覚えていたものは、残す。
        self.tentative.retain(|path| {
            saved.tentative.contains(path) || !saved.tabs.iter().any(|tab| tab.path == *path)
        });
        let mut restored = Vec::new();
        let mut tabs = Vec::with_capacity(rest.len() + saved.tabs.len());
        for SavedTab { path, view } in saved.tabs {
            let open = rest
                .iter()
                .position(|(_, tab)| tab.path() == Some(path.as_path()));
            tabs.push(open.map_or_else(
                || {
                    if saved.tentative.contains(&path) && Settings::opens_preview_tabs(cx) {
                        restored.push(path.clone());
                    }
                    self.next_unloaded += 1;
                    let file = UnloadedFile {
                        id: self.next_unloaded,
                        name: display_name(&path).into(),
                        path,
                        view,
                        arrival: Arrival::Front,
                        loading: false,
                    };
                    (false, OpenTab::Unloaded(file))
                },
                |ix| rest.remove(ix),
            ));
        }
        tabs.extend(rest);
        // 前面のタブを閉じたときは、隣に移った前面を引き継がず、先頭を前面に出す。
        let current = tabs.iter().position(|(front, _)| *front && !front_removed);
        let wanted = saved
            .active
            .and_then(|path| tabs.iter().position(|(_, tab)| tab.path() == Some(&path)));
        let active = if keep_front {
            current.or(wanted)
        } else {
            wanted.or(current)
        };
        let changed = active.is_none() || active != current;
        let tabs = tabs.into_iter().map(|(_, tab)| tab).collect();
        self.tabs.arrange(
            tabs,
            active.unwrap_or(0),
            saved.panes.as_ref(),
            OpenTab::path,
        );
        self.settle_tentative(restored);
        // 前面のタブが同じなら、その中のどこにフォーカスがあるかも変えない。
        self.show_active(focused && (changed || on_blank), window, cx);
    }

    /// 前面のタブを `step` だけ右（負なら左）へ移す。端では反対の端へ回る。
    /// 前面を、`step` だけ右（負なら左）のタブに移す。
    pub fn cycle(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate_by(step);
        if let Some(at) = self.tabs.active() {
            self.activate(at, window, cx);
        }
    }

    /// 未保存の変更があるファイルの数。
    pub fn unsaved_count(&self) -> usize {
        self.tabs.iter().filter(|tab| tab.is_dirty()).count()
    }

    /// `path` のファイルに未保存の変更があるか。
    pub fn is_unsaved(&self, path: &Path) -> bool {
        self.tabs
            .iter()
            .any(|tab| tab.is_dirty() && tab.path() == Some(path))
    }

    /// 編集が止まったまま `AUTO_SAVE_DELAY` が過ぎたら、`state` のファイルを自動で保存する。
    fn auto_save_later(
        state: Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(AUTO_SAVE_DELAY).await;
            this.update_in(cx, |this, window, cx| {
                if let Some(at) = this.position_of(&state) {
                    // 始めた保存は、次の編集でこの待ちが捨てられても終わらせる。
                    this.save_at(at, SaveMode::Auto, window, cx).detach();
                }
            })
            .ok();
        })
    }

    /// `at` のファイルを保存する。終わると、保存できたか（書くものがなかったときも含む）を返す。
    /// 失敗は通知に出す。
    fn save_at(
        &mut self,
        at: TabAt,
        mode: SaveMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let Some(file) = self.file(at) else {
            return Task::ready(false);
        };
        if file.readonly {
            return Task::ready(true);
        }
        let state = file.state.clone();
        let disk = file.disk.clone();
        if mode == SaveMode::Explicit {
            self.keep_at(at, cx);
        }
        cx.spawn_in(window, async move |this, cx| {
            let _turn = disk.lock().await;
            // 順番を待つ間に、編集・名前の変更・ほかの保存がありうるので、ここで中身とパスを決める。
            let Ok(Some((path, text, at, on_disk, writing))) = this.update(cx, |this, cx| {
                let file = this.file_of(&state)?;
                if mode == SaveMode::Auto && (file.auto_save_paused || !file.revision.is_dirty()) {
                    return None;
                }
                let text = state.read(cx).value();
                Some((
                    file.path.clone(),
                    text,
                    file.revision.start_save(),
                    file.on_disk,
                    shutdown::of(cx).hold(),
                ))
            }) else {
                return true;
            };
            let written = fingerprint(&text);
            let history = this
                .read_with(cx, |this, _| this.local_history.clone())
                .ok()
                .flatten();
            let result = cx
                .background_spawn(async move {
                    let _writing = writing;
                    local_history::save(history.as_ref(), mode, &path, &text, on_disk)
                })
                .await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(()) => {
                    // 保存している間にタブを閉じていたら、記録するものはない。
                    if let Some(file) = this.file_of(&state) {
                        file.revision.saved(at);
                        file.on_disk = written;
                        file.auto_save_paused = false;
                        cx.emit(EditorTabsEvent::Saved(state.clone()));
                        cx.notify();
                    }
                    true
                }
                Err(SaveOverError::Changed(text)) => {
                    this.sync_with_disk(&state, &text, window, cx);
                    false
                }
                Err(SaveOverError::Failed(error)) => {
                    if let Some(file) = this.file_of(&state) {
                        // 編集のたびに同じ失敗を知らせない。
                        file.auto_save_paused = true;
                        let name = file.name.clone();
                        cx.emit(
                            Notice::error(tr_format!(
                                "{error}。手動で保存できるまで、自動保存を止めます。",
                                "{error}. Auto-save is paused until you save the file manually.",
                                "{error}. 직접 저장할 때까지 자동 저장을 중지합니다."
                            ))
                            .title(tr_format!(
                                "{name} を保存できません",
                                "Couldn't save {name}",
                                "{name}을(를) 저장할 수 없습니다"
                            )),
                        );
                    }
                    false
                }
            })
            .unwrap_or(false)
        })
    }

    /// 前面のタブのファイル。比較のタブなら `None`。
    pub fn active_path(&self) -> Option<&Path> {
        self.tabs.active_item()?.path()
    }

    /// 前面の比較のタブで比べているもの。
    pub fn active_comparison<'a>(&self, cx: &'a App) -> Option<&'a Comparison> {
        match self.tabs.active_item()? {
            OpenTab::Diff(view) => Some(view.read(cx).comparison()),
            _ => None,
        }
    }

    /// 前面の比較。
    pub fn active_diff(&self) -> Option<&Entity<DiffView>> {
        match self.tabs.active_item()? {
            OpenTab::Diff(view) => Some(view),
            _ => None,
        }
    }

    /// 前面のタブで編集しているファイル。
    fn active_file(&self) -> Option<&OpenFile> {
        self.tabs.active_item()?.file()
    }

    /// 前面のエディタの字下げの書き方。
    pub fn active_tab_size(&self) -> Option<TabSize> {
        Some(self.active_file()?.tab_size)
    }

    /// 前面に見えているエディタのファイルの種類と、名前から自動で決まる種類。
    pub fn active_file_type(&self) -> Option<(&'static str, &'static str)> {
        let file = self.active_file().filter(|file| file.shows_editor())?;
        Some((file.language, languages::language_for(&file.path)))
    }

    /// 前面に見えているエディタのファイルの種類を `language` にして、覚える。`None` なら、
    /// 自動の判定に戻す。
    pub fn set_file_type(&mut self, language: Option<&'static str>, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor().cloned() else {
            return;
        };
        let root = self.root.clone();
        let Some(file) = self.file_of(&editor) else {
            return;
        };
        let path = file.path.clone();
        file_types::choose(root.as_deref(), &path, language, cx);
        file.set_language(
            language.unwrap_or_else(|| languages::language_for(&path)),
            cx,
        );
        cx.emit(EditorTabsEvent::TypeChanged {
            path,
            editor: editor.clone(),
        });
        self.refresh_links(&editor, cx);
        self.refresh_gutter(&editor, cx);
        cx.notify();
    }

    /// 前面に見えているエディタ。まだ読んでいないファイルと、画像・比較のタブなら `None`。
    /// プレビューだけを出している間も、見えない本文を操作しないように `None`。
    pub fn active_editor(&self) -> Option<&Entity<EditorState>> {
        let file = self.active_file()?;
        file.shows_editor().then_some(&file.state)
    }

    /// 前面のファイルのエディタかプレビューの、フォーカスを受けるところ。
    pub fn active_focus(&self, cx: &App) -> Option<FocusHandle> {
        match self.active_file() {
            Some(file) => Some(file.focus_target(cx)),
            // 分割していれば、ほかの分割でなく、最後に使ったところに戻す。
            None => self.tabs.is_split().then(|| self.blank_focus().clone()),
        }
    }

    fn render_editor(&self, file: &OpenFile, cx: &Context<Self>) -> AnyElement {
        let blame = match file.annotations.as_deref() {
            Some(Annotations::Shown { blame, .. }) => Some(blame.clone()),
            Some(Annotations::Reading { .. }) | None => None,
        };
        div()
            .relative()
            .size_full()
            .when(blame.is_some(), |this| this.pl(annotations::WIDTH))
            .capture_action(cx.listener(Self::follow_link))
            .capture_action(cx.listener(Self::break_line))
            .capture_action(cx.listener(Self::escape_change_popup))
            .capture_any_mouse_down({
                let state = file.state.clone();
                let this = cx.entity().downgrade();
                move |event, window, cx| {
                    // 定義への移動はこのビューを更新するので、更新の外で行う。
                    go_to_clicked_definition(&state, event, window, cx);
                    this.update(cx, |this, cx| this.click_gutter(&state, event, window, cx))
                        .ok();
                }
            })
            .child(
                Editor::new(&file.state)
                    .bordered(false)
                    .readonly(file.readonly)
                    .context_menu({
                        // 部品はこれをエディタ自身に持たせるので、強く参照すると閉じても解放されない。
                        let state = file.state.downgrade();
                        let in_project = self.root.is_some();
                        move |menu, _, cx| {
                            let menu = if in_project {
                                with_project_items(menu)
                            } else {
                                menu
                            };
                            let Some(state) = state.upgrade() else {
                                return menu;
                            };
                            default_context_menu(menu, state.read(cx).context_menu_capabilities())
                        }
                    })
                    .size_full(),
            )
            .children(
                self.versions
                    .as_ref()
                    .and_then(|(versions, _)| versions.read(cx).hints(&file.state))
                    .map(|hints| dependencies::overlay(&file.state, hints)),
            )
            .children(blame.map(|blame| annotations::column(&file.state, blame)))
            .children(self.render_vim_matches(file, cx))
            .children(file.render_vim_cursor(cx))
            .children(self.render_change_popup(file, cx))
            .into_any_element()
    }

    /// 大きいファイルで、使えるはずのハイライトと言語サーバーを使っていないことを知らせる帯。
    fn render_light_banner(file: &OpenFile, cx: &Context<Self>) -> impl IntoElement {
        let limit = document::light_bytes(&file.path, file.language) / 1024 / 1024;
        div()
            .id("light-file-banner")
            .test_support()
            .flex_none()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .truncate()
            .child(tr_format!(
                "{limit} MB を超えるファイルなので、ハイライトと言語サーバーを使わずに開いています",
                "This file is over {limit} MB, so highlighting and language servers are off",
                "{limit} MB를 넘는 파일이므로 구문 강조와 언어 서버를 사용하지 않습니다"
            ))
    }

    /// 前面のファイルを書き換えられないか。
    pub fn is_active_readonly(&self) -> bool {
        self.active_file().is_some_and(|file| file.readonly)
    }

    /// `file` を書き換えられないことを知らせる帯。
    fn render_readonly_banner(file: &OpenFile, cx: &Context<Self>) -> impl IntoElement {
        let text = if open_source_licenses::is_bundled(&file.path, cx) {
            tr!(
                "アプリに同梱したファイルなので、読み取り専用です",
                "This file comes bundled with the app, so it's read-only",
                "앱에 포함된 파일이므로 읽기 전용입니다"
            )
        } else {
            tr!(
                "外部ファイルは読み取り専用です。中身を変えるには、同じ名前のファイルを追加して置き換えます",
                "External files are read-only. To change one, add a file with the same name to replace it",
                "외부 파일은 읽기 전용입니다. 내용을 바꾸려면 같은 이름의 파일을 추가해 바꾸세요"
            )
        };
        div()
            .id("readonly-file-banner")
            .test_support()
            .flex_none()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .truncate()
            .child(text)
    }

    /// 見えているエディタの、語に重ねて出た説明のカードを閉じ、出そうとしているものも取りやめる。
    /// カードはマウスで出るので、使っていない分割にも出ている。
    pub fn close_hover(&mut self, cx: &mut Context<Self>) {
        for file in self.tabs.fronts().filter_map(|at| self.file(at)) {
            if file.shows_editor() {
                file.state.update(cx, EditorState::clear_hover_state);
            }
        }
    }

    /// `from` が `to` に移った。`from` か、その中のファイルのタブを新しいパスに合わせる。
    pub fn path_renamed(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let renamed = |path: &Path| rebase(path, from, to);
        self.history.rename(renamed);
        self.recent.rename(from, to);
        for tentative in &mut self.tentative {
            if let Some(path) = renamed(tentative) {
                *tentative = path;
            }
        }
        self.remember_recent(cx);
        let root = self.root.clone();
        file_types::renamed(root.as_deref(), from, to, cx);
        self.breakpoints_renamed(from, to, cx);
        self.bookmarks_renamed(from, to, cx);
        self.local_history_renamed(from, to, cx);
        let mut moved = Vec::new();
        for tab in self.tabs.iter_mut() {
            let Some(path) = tab.path().and_then(renamed) else {
                continue;
            };
            let file = match tab {
                OpenTab::File(file) => file,
                OpenTab::Image(file) => {
                    // 前のパスが消えたと分かった（か、確かめている途中の）ことがある。
                    file.view
                        .update(cx, |view, cx| view.reload(path.clone(), cx));
                    file.name = display_name(&path).into();
                    file.path = path;
                    continue;
                }
                OpenTab::Unloaded(file) => {
                    file.name = display_name(&path).into();
                    file.path = path;
                    continue;
                }
                OpenTab::Diff(_)
                | OpenTab::Conflict(_)
                | OpenTab::LocalHistory(_)
                | OpenTab::Github(_) => continue,
            };
            file.path = path;
            file.name = display_name(&file.path).into();
            file.preview
                .take_if(|shown| !shown.view.supports(&file.path));
            if let Some(shown) = &file.preview {
                shown.view.set_path(file.path.clone(), cx);
            }
            let language = file_types::language_of(root.as_deref(), &file.path, cx);
            file.set_language(language, cx);
            cx.emit(EditorTabsEvent::Renamed {
                path: file.path.clone(),
                editor: file.state.clone(),
            });
            moved.push(file.state.clone());
        }
        for editor in moved {
            self.refresh_links(&editor, cx);
            self.refresh_gutter(&editor, cx);
        }
        self.refresh_changes(cx);
        cx.notify();
    }

    /// `path` がなくなった。そのファイルか、中のファイルのタブを閉じる。未保存の変更がある
    /// タブは、内容を失わないように残す。
    pub fn path_removed(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let removed = |tab: &OpenTab| {
            !tab.is_dirty() && tab.path().is_some_and(|open| open.starts_with(path))
        };
        // ツリーで消したときに、フォーカスをツリーから奪わない。
        let focused = self.focus_handle.contains_focused(window, cx);
        if self.remove_where(removed, cx) {
            self.show_active(focused, window, cx);
        }
        // 残したタブには、戻れるようにしておく。
        let tabs = &self.tabs;
        let gone = |place: &Path| {
            place.starts_with(path) && tabs.position(|tab| tab.path() == Some(place)).is_none()
        };
        self.history.forget(gone);
        self.recent.forget(gone);
        file_types::forget(self.root.as_deref(), gone, cx);
        self.forget_breakpoints(path, cx);
        self.forget_bookmarks(path, cx);
        self.remember_recent(cx);
        cx.notify();
    }

    /// 開いているファイルが外で変えられていたら読み直す。未保存の変更があるファイルは、
    /// 書き換えずに知らせる。
    pub fn files_changed(
        &mut self,
        changes: &FileChanges,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for tab in self.tabs.iter() {
            match tab {
                OpenTab::Image(file) if is_touched(changes, &file.path) => {
                    file.view
                        .update(cx, |view, cx| view.reload(file.path.clone(), cx));
                }
                OpenTab::File(OpenFile {
                    preview: Some(shown),
                    ..
                }) => shown
                    .view
                    .files_changed(|path| is_touched(changes, path), cx),
                _ => {}
            }
        }
        for reload in self.reload(changes, window, cx) {
            reload.detach();
        }
        self.local_history_files_changed(changes, cx);
    }

    /// `changes` の、エディタで開いているファイルを読み直す。それぞれ、反映し終えると終わる。
    pub fn reload(
        &self,
        changes: &FileChanges,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Task<()>> {
        let touched: Vec<_> = self
            .tabs
            .iter()
            .filter_map(OpenTab::file)
            .filter(|file| is_touched(changes, &file.path))
            .map(|file| (file.state.clone(), file.disk.clone()))
            .collect();
        touched
            .into_iter()
            .map(|(state, disk)| {
                cx.spawn_in(window, async move |this, cx| {
                    let _turn = disk.lock().await;
                    let Ok(Some(path)) = this.update(cx, |this, _| {
                        this.file_of(&state).map(|file| file.path.clone())
                    }) else {
                        return;
                    };
                    // 消えたり、開けない中身になったりしていたら、開いている内容を残す。
                    let text = match cx
                        .background_spawn(async move { document::load(&path) })
                        .await
                    {
                        Ok(text) => text,
                        Err(error) => {
                            if matches!(&error, LoadError::Io(error) if error.kind() == std::io::ErrorKind::NotFound) {
                                this.update(cx, |this, cx| this.keep_vanished(&state, cx)).ok();
                            }
                            return;
                        }
                    };
                    this.update_in(cx, |this, window, cx| {
                        this.sync_with_disk(&state, &text, window, cx);
                    })
                    .ok();
                })
            })
            .collect()
    }

    /// ディスク上の中身が `text` だと分かったので、エディタを合わせる。読み始めてから
    /// ここまで、`OpenFile::disk` のロックを持っていること。
    fn sync_with_disk(
        &mut self,
        state: &Entity<EditorState>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.file_of(state) else {
            return;
        };
        let on_disk = fingerprint(text);
        if file.on_disk == on_disk {
            return;
        }
        file.on_disk = on_disk;
        let before = state.read(cx).value();
        // 変わったところだけを置き換える。全体を置き換えると、書き足され続けるログで、読み直すたびに
        // 前後の全文が取り消しの履歴に残る。
        let Some(change) = TextChange::between(&before, text, 0) else {
            // 同じ編集が外でも行われた。
            file.revision.saved(file.revision.start_save());
            file.auto_save_paused = false;
            cx.notify();
            return;
        };
        if file.revision.is_dirty() {
            file.auto_save_paused = true;
            let name = file.name.clone();
            cx.emit(
                Notice::warning(tr!(
                    "未保存の変更があるため、読み直さず、自動保存も止めています。\
                         保存すると、外での変更を上書きします。",
                    "The file has unsaved changes, so it was not reloaded and auto-save \
                         is paused. Saving will overwrite the external changes.",
                    "저장하지 않은 변경 사항이 있어 다시 불러오지 않았고 자동 저장도 \
                         중지했습니다. 저장하면 외부에서 변경한 내용을 덮어씁니다."
                ))
                .title(tr_format!(
                    "{name} がほかのアプリで変更されました",
                    "{name} was changed by another app",
                    "다른 앱에서 {name}을(를) 변경했습니다"
                )),
            );
            return;
        }
        let wrap = !file.wrapped && document::needs_wrap(text);
        file.wrapped |= wrap;
        let path = file.path.clone();
        if let Some(history) = &self.local_history {
            history.before_reload(path, &before, cx);
        }
        self.set_bookmarks_reloading(state, true, cx);
        state.update(cx, |state, cx| {
            let cursor = state.cursor_position();
            let scroll = state.scroll_offset();
            if wrap {
                state.set_soft_wrap(true, window, cx);
            }
            commands::rewrite(state, change, window, cx);
            // フォーカスを奪わないよう、`set_cursor_position` は使わない。
            let offset = state.text().position_to_offset(&cursor);
            state.set_selected_range(offset..offset, cx);
            state.set_scroll_offset(scroll, cx);
        });
        // 置き換えは編集として届く（言語サーバーに伝わり、取り消しもできる）。届いた後に、
        // 保存済みとして扱う。
        let state = state.clone();
        let this = cx.entity().downgrade();
        cx.defer(move |cx| {
            this.update(cx, |this, cx| {
                this.set_bookmarks_reloading(&state, false, cx);
                if let Some(file) = this.file_of(&state) {
                    file.revision.saved(file.revision.start_save());
                    file.auto_save_paused = false;
                    cx.notify();
                }
            })
            .ok();
        });
    }

    /// 未保存のファイルをすべて保存する。終わると、すべて保存できたかを返す。
    pub fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Task<bool> {
        self.save_dirty(SaveMode::Explicit, window, cx)
    }

    /// 編集が止まるのを待っている自動保存を、すぐに行う。自動では保存できない変更は、
    /// 終わった後も未保存のまま残る。
    pub fn flush(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let saves = self.save_dirty(SaveMode::Auto, window, cx);
        cx.background_spawn(async move {
            saves.await;
        })
    }

    /// 待っている自動保存を、返るまでに済ませる。保存するかを確かめることも、画面の更新を待つことも
    /// できない、OS からの終了で使う。自動で保存できない変更は書かない。
    pub fn flush_now(&self, cx: &App) {
        for file in self.tabs.iter().filter_map(OpenTab::file) {
            if file.readonly || !file.revision.is_dirty() || file.auto_save_paused {
                continue;
            }
            // 保存している途中なら、それに任せる。
            let Some(_turn) = file.disk.try_lock() else {
                continue;
            };
            let text = file.state.read(cx).value();
            let history = self.local_history.as_ref();
            let saved =
                local_history::save(history, SaveMode::Auto, &file.path, &text, file.on_disk);
            if let Err(error) = saved {
                eprintln!("{} を保存できません: {error:?}", file.path.display());
            }
        }
    }

    fn save_dirty(
        &mut self,
        mode: SaveMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let dirty: Vec<TabAt> = self
            .tabs
            .iter_at()
            .filter(|(_, tab)| tab.is_dirty())
            .map(|(at, _)| at)
            .collect();
        let saves: Vec<Task<bool>> = dirty
            .into_iter()
            .map(|at| self.save_at(at, mode, window, cx))
            .collect();
        cx.background_spawn(async move {
            let mut all = true;
            for save in saves {
                all &= save.await;
            }
            all
        })
    }

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.tabs.active() {
            self.save_at(at, SaveMode::Explicit, window, cx).detach();
        }
    }

    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.close_active(window, cx) {
            // 閉じるタブがなければ、外側（`Workbench`）に任せる。
            cx.propagate();
        }
    }

    /// 前面のタブを閉じる（未保存の変更があれば保存する）。タブのない分割なら、その分割を閉じる。
    /// 閉じるものがなければ `false`。
    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(at) = self.tabs.active() else {
            return self.close_empty_split(window, cx);
        };
        self.request_close(at, window, cx);
        true
    }

    /// `at` のタブを閉じる。未保存の変更があれば保存してから閉じ、自動では保存できなければ、
    /// 保存するかを確かめる。
    fn request_close(&mut self, at: TabAt, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(OpenTab::Github(page)) = self.tabs.get(at)
            && page.has_draft(cx)
        {
            let key = page.key().clone();
            let this = cx.entity().downgrade();
            unsaved_dialog::confirm_discard(
                move |window, cx| {
                    this.update(cx, |this, cx| this.close_github_page(&key, window, cx))
                        .ok();
                },
                window,
                cx,
            );
            return;
        }
        // 未保存の変更がなければ、確かめずに閉じる。
        let Some(file) = self.file(at).filter(|file| file.revision.is_dirty()) else {
            self.close(at, window, cx);
            return;
        };
        let state = file.state.clone();
        if !file.auto_save_paused {
            let save = self.save_at(at, SaveMode::Auto, window, cx);
            cx.spawn_in(window, async move |this, cx| {
                save.await;
                this.update_in(cx, |this, window, cx| {
                    // 保存できていれば閉じる。できなければ自動保存が止まっているので、確かめる。
                    if let Some(at) = this.position_of(&state) {
                        this.request_close(at, window, cx);
                    }
                })
                .ok();
            })
            .detach();
            return;
        }
        let this = cx.entity().downgrade();
        let on_save = {
            let this = this.clone();
            let state = state.clone();
            move |window: &mut Window, cx: &mut App| {
                let state = state.clone();
                this.update(cx, |this, cx| {
                    let Some(at) = this.position_of(&state) else {
                        return;
                    };
                    let save = this.save_at(at, SaveMode::Explicit, window, cx);
                    cx.spawn_in(window, async move |this, cx| {
                        if save.await {
                            this.update_in(cx, |this, window, cx| {
                                this.close_editor(&state, window, cx);
                            })
                            .ok();
                        }
                    })
                    .detach();
                })
                .ok();
            }
        };
        let on_discard = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.close_editor(&state, window, cx))
                .ok();
        };
        let name = &file.name;
        unsaved_dialog::confirm(
            tr_format!(
                "{name} の変更を保存しますか？",
                "Save changes to {name}?",
                "{name}의 변경 사항을 저장하시겠습니까?"
            ),
            tr!(
                "保存しないと、変更は失われます。",
                "Your changes will be lost if you don't save them.",
                "저장하지 않으면 변경 사항이 사라집니다."
            ),
            on_save,
            on_discard,
            window,
            cx,
        );
    }

    fn close_editor(
        &mut self,
        state: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(at) = self.position_of(state) {
            self.close(at, window, cx);
        }
    }

    fn close(&mut self, at: TabAt, window: &mut Window, cx: &mut Context<Self>) {
        self.remove(at, cx);
        self.show_active(true, window, cx);
    }

    /// `at` のタブを外す。その分割の最後のタブなら、分割も閉じる。続けて `show_active` を呼ぶこと。
    fn remove(&mut self, at: TabAt, cx: &mut Context<Self>) {
        let removed = self.tabs.remove(at);
        if let Some(path) = removed.as_ref().and_then(OpenTab::path) {
            self.tentative.retain(|tentative| tentative != path);
        }
        if let Some(OpenTab::File(file)) = removed {
            cx.emit(EditorTabsEvent::Closed(file.state));
        }
    }

    /// `predicate` を満たすタブをすべて外し、外したものがあったかを返す。
    /// 続けて `show_active` を呼ぶこと。
    fn remove_where(
        &mut self,
        predicate: impl Fn(&OpenTab) -> bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut removed = false;
        while let Some(at) = self.tabs.position(&predicate) {
            self.remove(at, cx);
            removed = true;
        }
        removed
    }

    /// 分割 `pane` のタブの列と、前面のタブの中身を、`element` の中に描く。
    fn render_pane<E: ParentElement + Styled>(
        &self,
        element: E,
        pane: PaneId,
        cx: &Context<Self>,
    ) -> E {
        let is_used = pane == self.tabs.active_pane();
        let Some((tabs, active)) = self
            .tabs
            .pane(pane)
            .and_then(|tabs| Some((tabs, tabs.active_item()?)))
        else {
            return element
                .relative()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(tr!(
                    "開いているファイルはありません",
                    "No open files",
                    "열려 있는 파일이 없습니다"
                ))
                .children(self.render_drop_zone(pane, cx));
        };
        let switch = active
            .file()
            .filter(|file| preview::is_supported(&file.path))
            .map(|file| self.render_layout_switch(file, cx));
        // エディタが見えない間と、もともとどちらもない CSV やログでは出さない。
        let light = active
            .file()
            .filter(|file| file.light && file.shows_editor() && file.language != PLAIN_TEXT)
            .map(|file| Self::render_light_banner(file, cx));
        let readonly = active
            .file()
            .filter(|file| file.readonly && file.shows_editor())
            .map(|file| Self::render_readonly_banner(file, cx));
        let schemas = active
            .file()
            .filter(|file| file.shows_editor())
            .zip(self.schemas.as_ref())
            .and_then(|(file, (schemas, _))| GraphqlSchemas::bar(schemas, &file.state, cx));
        let body = match active {
            OpenTab::File(file) => self.render_file(file, cx),
            // 読み終えるまでは、何も描かない。
            OpenTab::Unloaded(_) => div().size_full().into_any_element(),
            OpenTab::Image(file) => file.view.clone().into_any_element(),
            OpenTab::Diff(view) => view.clone().into_any_element(),
            OpenTab::Conflict(view) => view.clone().into_any_element(),
            OpenTab::LocalHistory(view) => view.clone().into_any_element(),
            OpenTab::Github(github) => github.render(),
        };
        let bar = TabBar::new("editor-tab-bar")
                    .selected_index(tabs.active().unwrap_or_default())
                    // どの分割に開くかが分かるように、使っていないほうを薄くする。
                    .when(!is_used, |this| this.opacity(0.7))
                    .on_click(cx.listener(move |this, ix: &usize, window, cx| {
                        this.activate(TabAt { pane, ix: *ix }, window, cx);
                    }))
                    .context_menu(Self::tab_menu(pane, cx))
                    .children(
                        tabs.iter()
                            .enumerate()
                            .map(|(ix, tab)| self.render_tab(TabAt { pane, ix }, tab, cx)),
                    );
        element
            .child(Self::tab_strip(pane, tabs.len(), bar, cx))
            .children(switch)
            .children(light)
            .children(readonly)
            .children(schemas)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .children(self.render_drop_zone(pane, cx)),
            )
            .children(is_used.then(|| self.render_vim_bar(cx)).flatten())
    }

    fn render_tab(&self, at: TabAt, tab: &OpenTab, cx: &Context<Self>) -> Tab {
        let dirty = tab.is_dirty();
        let label = tab.label(cx);
        let key = tab.key(cx);
        let close = Button::new(ElementId::Name(format!("close:{key}").into()))
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .tooltip(tr!("閉じる", "Close", "닫기"))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.request_close(at, window, cx);
            }));
        let tentative = self.is_tentative(tab).then(|| {
            tr_format!(
                "{label}、仮のタブ",
                "{label}, preview tab",
                "{label}, 임시 탭"
            )
        });
        self.draggable(Tab::new(), at, key, label.clone(), cx)
            .label(label)
            .when_some(tentative, |this, description| {
                this.italic()
                    .aria_label(description)
                    .capture_any_mouse_down(
                        // 部品のタブは押したことをそこで止めるので、先に受ける。
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if event.button == MouseButton::Left && event.click_count > 1 {
                                this.keep_at(at, cx);
                            }
                        }),
                    )
            })
            .suffix(
                h_flex()
                    .relative()
                    .gap_1()
                    .when(dirty, |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("●"),
                        )
                    })
                    .child(close)
                    .children(self.drop_line(at, true, cx)),
            )
    }
}

/// エディタの右クリックのメニューに、プロジェクトのウィンドウだけが受ける操作を足す。
fn with_project_items(menu: NativeMenu) -> NativeMenu {
    menu.menu(
        tr!("実装へ移動", "Go to implementation", "구현으로 이동"),
        Box::new(GoToImplementation),
    )
    .menu(
        tr!("型定義へ移動", "Go to type definition", "타입 정의로 이동"),
        Box::new(GoToTypeDefinition),
    )
    .menu(
        tr!("使用箇所を検索", "Find usages", "사용 위치 찾기"),
        Box::new(FindUsages),
    )
    .menu(
        tr!("呼び出し階層", "Call hierarchy", "호출 계층 구조"),
        Box::new(ShowCallHierarchy),
    )
    .menu(
        tr!("名前を変更…", "Rename…", "이름 바꾸기…"),
        Box::new(RenameSymbol),
    )
    .menu(
        tr!("ブックマークを切り替え", "Toggle bookmark", "북마크 전환"),
        Box::new(ToggleBookmark),
    )
    .menu(
        tr!("ローカル履歴", "Local history", "로컬 기록"),
        Box::new(ShowLocalHistory),
    )
    .separator()
}

/// ⌘（macOS 以外は Ctrl）を押したクリックで、その位置の定義へ移動する。
///
/// 部品は、マウスを重ねて尋ねた定義が届くまで、クリックを受けても移動しない。ここで先に受けて
/// キーでの移動と同じ処理に渡し、応答が後から届いても移動するようにする。待っている間に
/// カーソルを動かす・編集する・フォーカスを移すと、部品が移動を取りやめる。
fn go_to_clicked_definition(
    state: &Entity<EditorState>,
    event: &MouseDownEvent,
    window: &mut Window,
    cx: &mut App,
) {
    let modifiers = event.modifiers;
    if event.button != MouseButton::Left
        || !modifiers.secondary(cx)
        || modifiers.alt
        || modifiers.shift
    {
        return;
    }
    let editor = state.read(cx);
    if editor.lsp().definition_provider.is_none() {
        return;
    }
    let Some(InputHitArea::Text { offset, .. }) =
        editor.hit_test(event.position).map(|hit| hit.area)
    else {
        return;
    };
    cx.stop_propagation();
    state.update(cx, |state, cx| {
        let position = state.text().offset_to_position(offset);
        state.set_cursor_position(position, window, cx);
    });
    state
        .focus_handle(cx)
        .dispatch_action(&GoToDefinition, window, cx);
}

impl Focusable for EditorTabs {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for EditorTabs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = Self::on_vim_clipboard(
            Self::on_change_actions(
                Self::on_edit_actions(v_flex().id("editor-tabs").test_support(), cx),
                cx,
            ),
            cx,
        )
        .key_context(CONTEXT)
        .track_focus(&self.focus_handle)
        .capture_key_down(cx.listener(Self::skip_typed_parenthesis))
        .on_action(cx.listener(Self::run_marked_test))
        .on_action(cx.listener(Self::debug_marked_test))
        .on_action(cx.listener(Self::break_on_marked_test))
        .on_action(cx.listener(Self::toggle_bookmark))
        .on_action(cx.listener(Self::save))
        .on_action(cx.listener(Self::close_tab))
        .on_action(cx.listener(Self::toggle_preview))
        .on_action(cx.listener(Self::toggle_split))
        .on_action(cx.listener(|this, _: &ToggleBreakpoint, _, cx| {
            this.toggle_breakpoint(cx);
        }))
        .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle(1, window, cx)))
        .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
            this.cycle(-1, window, cx);
        }))
        .on_action(cx.listener(Self::split_right))
        .on_action(cx.listener(Self::split_down))
        .on_action(cx.listener(|this, _: &FocusNextSplit, window, cx| {
            this.focus_split(1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &FocusPreviousSplit, window, cx| {
            this.focus_split(-1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &MoveTabToNextSplit, window, cx| {
            this.move_to_next_split(window, cx);
        }))
        .size_full();
        if self.tabs.is_split() {
            content.child(self.render_shape(self.tabs.shape(), cx))
        } else {
            self.render_pane(content, self.tabs.active_pane(), cx)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::Duration;

    use gpui_kit::component::input::{
        DefinitionProvider, EditorState, InputEditsEvent, Position, Rope,
    };
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, App, AppContext as _, Bounds, ElementId, Entity, InputEvent as _,
        KeyBinding, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, RenderImage, Task,
        TestAppContext, Window, WindowBounds, WindowOptions, point, px, size,
    };
    use image::ImageFormat;
    use lsp_types::LocationLink;

    use super::{AUTO_SAVE_DELAY, EditorTabs, EditorView, SavedTab, SavedTabs, Tenure};
    use crate::document::{LIGHT_BYTES, fingerprint};
    use crate::editor_scroll::tests::assert_centered;
    use crate::file_types::{self, FileTypeStore};
    use crate::file_watcher::FileChanges;
    use crate::git::test_repo::{git, init};
    use crate::git::{Comparison, Repository, Revisions};
    use crate::git_state::GitState;
    use crate::image_file::tests::write_image;
    use crate::notifications::record_notices;
    use crate::test_wait::wait_until;

    const SAVE_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-s"
    } else {
        "ctrl-s"
    };
    const CLOSE_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-w"
    } else {
        "ctrl-w"
    };

    pub(crate) async fn setup(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<EditorTabs>) {
        cx.update(gpui_kit::init);
        cx.update(crate::keymap::init);
        // windows::init と同じ、コンテキストなしのウィンドウを閉じるキー。
        cx.update(|cx| {
            cx.bind_keys([KeyBinding::new(
                CLOSE_KEY,
                crate::windows::CloseWindow,
                None,
            )]);
        });
        let (handle, tabs) = cx
            .update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(900.), px(600.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    |_, cx| cx.new(EditorTabs::new),
                )
            })
            .await
            .expect("open test window");
        (handle, tabs)
    }

    pub(crate) fn render(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    /// 読み込みはバックグラウンドで行うので、終わるまで待つ（開けなくても終わる）。
    pub(crate) fn open_file(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        tabs: &Entity<EditorTabs>,
        path: &Path,
    ) {
        let path: PathBuf = path.to_path_buf();
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| tabs.open(path, window, cx));
        })
        .unwrap();
        wait_until(cx, |cx| cx.read(|cx| tabs.read(cx).loading.is_empty()));
        render(cx, handle);
    }

    fn tab_count(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> usize {
        cx.read(|cx| tabs.read(cx).tabs.len())
    }

    fn unsaved(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> usize {
        cx.read(|cx| tabs.read(cx).unsaved_count())
    }

    /// 前面のタブの名前とエディタの内容。
    fn active(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> Option<(String, String)> {
        cx.read(|cx| {
            let tabs = tabs.read(cx);
            tabs.tabs
                .active_item()
                .and_then(super::OpenTab::file)
                .map(|file| {
                    (
                        file.name.to_string(),
                        file.state.read(cx).value().to_string(),
                    )
                })
        })
    }

    fn close_button(path: &Path) -> ElementId {
        ElementId::Name(format!("close:{}", path.display()).into())
    }

    pub(crate) fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
        cx.update_window(handle, |_, window, cx| window.press(key, cx))
            .unwrap();
        cx.run_until_parked();
        render(cx, handle);
    }

    pub(crate) fn type_text(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
        cx.update_window(handle, |_, window, cx| window.input(text, cx))
            .unwrap();
        cx.run_until_parked();
        render(cx, handle);
    }

    pub(crate) fn has(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) -> bool {
        cx.update_window(handle, |_, window, _| window.try_find(id).is_some())
            .unwrap()
    }

    pub(crate) fn click(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        id: impl Into<ElementId>,
    ) {
        let id = id.into();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, handle);
    }

    /// プロジェクトのディレクトリを決める。`None` なら、単体のファイルのウィンドウと同じ。
    pub(crate) fn set_root(
        cx: &mut TestAppContext,
        tabs: &Entity<EditorTabs>,
        root: Option<&Path>,
    ) {
        cx.update(|cx| tabs.update(cx, |tabs, _| tabs.root = root.map(Path::to_path_buf)));
    }

    /// 前面のファイルのプレビュー。エディタを出していれば `None`。
    pub(crate) fn preview(
        cx: &TestAppContext,
        tabs: &Entity<EditorTabs>,
    ) -> Option<Entity<crate::markdown_preview::MarkdownPreview>> {
        cx.read(
            |cx| match &tabs.read(cx).active_file()?.preview.as_ref()?.view {
                super::preview::Preview::Markdown(view) => Some(view.clone()),
                super::preview::Preview::Svg(_) => None,
            },
        )
    }

    /// 前面の SVG のプレビュー。
    pub(crate) fn svg_preview(
        cx: &TestAppContext,
        tabs: &Entity<EditorTabs>,
    ) -> Option<Entity<crate::svg_preview::SvgPreview>> {
        cx.read(
            |cx| match &tabs.read(cx).active_file()?.preview.as_ref()?.view {
                super::preview::Preview::Svg(view) => Some(view.clone()),
                super::preview::Preview::Markdown(_) => None,
            },
        )
    }

    /// 1 つのファイルを開き、1 文字打って未保存にした状態を作る。
    async fn dirty_file(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        PathBuf,
        AnyWindowHandle,
        Entity<EditorTabs>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        fs::write(&path, "hello").unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        type_text(cx, handle, "X");
        assert_eq!(unsaved(cx, &tabs), 1);
        (dir, path, handle, tabs)
    }

    #[gpui_kit::test]
    async fn opening_a_file_shows_a_tab_with_its_content(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        fs::write(&path, "hello\nworld").unwrap();
        let (handle, tabs) = setup(cx).await;

        open_file(cx, handle, &tabs, &path);

        assert_eq!(tab_count(cx, &tabs), 1);
        assert_eq!(
            active(cx, &tabs),
            Some(("note.txt".to_owned(), "hello\nworld".to_owned()))
        );
        assert_eq!(unsaved(cx, &tabs), 0);
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find(close_button(&path)).is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    async fn opening_the_same_path_twice_keeps_one_tab(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        fs::write(&path, "hello").unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);

        open_file(cx, handle, &tabs, &path);

        assert_eq!(tab_count(cx, &tabs), 1);
    }

    #[gpui_kit::test]
    async fn a_binary_file_does_not_add_a_tab(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blob.bin");
        fs::write(&path, [0xff, 0xfe, 0x00, 0x01, 0xc3, 0x28]).unwrap();
        let (handle, tabs) = setup(cx).await;

        open_file(cx, handle, &tabs, &path);

        assert_eq!(tab_count(cx, &tabs), 0);
        assert_eq!(active(cx, &tabs), None);
        assert!(has(cx, handle, "reveal"));
    }

    fn label(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) -> Option<String> {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window
                .try_find(id)
                .and_then(|element| element.label().map(str::to_owned))
        })
        .unwrap()
    }

    /// 前面の画像。
    fn shown_image(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> std::sync::Arc<RenderImage> {
        cx.read(|cx| match tabs.read(cx).tabs.active_item() {
            Some(super::OpenTab::Image(file)) => file.view.read(cx).image().clone(),
            _ => panic!("前面が画像ではありません"),
        })
    }

    pub(crate) fn in_atlas(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        image: &RenderImage,
    ) -> bool {
        cx.update_window(handle, |_, window, _| window.has_image_atlas_entry(image))
            .unwrap()
    }

    #[gpui_kit::test]
    async fn an_image_opens_in_a_tab_and_releases_its_memory_when_closed(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        // 種類は中身で決める。
        let path = dir.path().join("photo.dat");
        write_image(&path, 30, 20, ImageFormat::Png);
        let bytes = fs::metadata(&path).unwrap().len();
        let (handle, tabs) = setup(cx).await;

        open_file(cx, handle, &tabs, &path);

        assert_eq!(tab_count(cx, &tabs), 1);
        assert_eq!(
            label(cx, handle, "image-info"),
            Some(format!("30 × 20 ピクセル、{bytes} バイト"))
        );
        cx.read(|cx| {
            let tabs = tabs.read(cx);
            assert_eq!(tabs.active_path(), Some(path.as_path()));
            assert!(tabs.active_editor().is_none());
            assert_eq!(tabs.editors().count(), 0);
        });
        let image = shown_image(cx, &tabs);
        assert!(in_atlas(cx, handle, &image));

        // 保存しても、書き換えない。
        let before = fs::read(&path).unwrap();
        press(cx, handle, SAVE_KEY);
        assert_eq!(fs::read(&path).unwrap(), before);

        press(cx, handle, CLOSE_KEY);
        assert_eq!(tab_count(cx, &tabs), 0);
        render(cx, handle);
        render(cx, handle);
        assert!(!in_atlas(cx, handle, &image));
        // 残っているのは、このテストが持つものだけ。
        assert_eq!(std::sync::Arc::strong_count(&image), 1);
    }

    #[gpui_kit::test]
    async fn an_image_larger_than_the_pane_keeps_the_info_visible(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.png");
        write_image(&path, 3000, 2000, ImageFormat::Png);
        let (handle, tabs) = setup(cx).await;

        open_file(cx, handle, &tabs, &path);

        // 画像の領域はウィンドウ（900 × 600）に収まり、その下に大きさが出る。
        cx.update_window(handle, |_, window, _| {
            let image = window.find("image").bounds();
            let info = window.find("image-info").bounds();
            assert!(image.right() <= px(900.), "{image:?}");
            assert!(image.bottom() <= info.top(), "{image:?} {info:?}");
            assert!(info.bottom() <= px(600.), "{info:?}");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    async fn an_svg_opens_in_the_editor(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.svg");
        fs::write(&path, "<svg/>").unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        assert_eq!(
            active(cx, &tabs),
            Some(("a.svg".to_owned(), "<svg/>".to_owned()))
        );
    }

    #[gpui_kit::test]
    async fn an_image_follows_the_changes_on_disk(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        write_image(&path, 30, 20, ImageFormat::Png);
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        let old = shown_image(cx, &tabs);
        let changed = |cx: &mut TestAppContext| {
            let changes = FileChanges::of([path.clone()]);
            cx.update_window(handle, |_, window, cx| {
                tabs.update(cx, |tabs, cx| tabs.files_changed(&changes, window, cx));
            })
            .unwrap();
        };
        let info_starts = |cx: &mut TestAppContext, size: &str| {
            label(cx, handle, "image-info").is_some_and(|info| info.starts_with(size))
        };

        write_image(&path, 64, 48, ImageFormat::Png);
        changed(cx);
        wait_until(cx, |cx| info_starts(cx, "64 × 48 "));
        render(cx, handle);
        render(cx, handle);
        assert!(!in_atlas(cx, handle, &old));

        // 消えたら、最後の画像を残して知らせる。
        fs::remove_file(&path).unwrap();
        changed(cx);
        wait_until(cx, |cx| {
            label(cx, handle, "image-problem")
                .is_some_and(|problem| problem.starts_with("ファイルが見つかりません"))
        });
        assert!(info_starts(cx, "64 × 48 "));
        assert_eq!(tab_count(cx, &tabs), 1);

        write_image(&path, 10, 10, ImageFormat::Png);
        changed(cx);
        wait_until(cx, |cx| info_starts(cx, "10 × 10 "));
        assert!(!has(cx, handle, "image-problem"));
    }

    #[gpui_kit::test]
    async fn image_tabs_can_be_switched_renamed_and_restored(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (text, image) = (dir.path().join("a.txt"), dir.path().join("b.png"));
        fs::write(&text, "hello").unwrap();
        write_image(&image, 4, 4, ImageFormat::Png);
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &text);
        open_file(cx, handle, &tabs, &image);
        let front =
            |cx: &TestAppContext| cx.read(|cx| tabs.read(cx).active_path().map(Path::to_path_buf));
        let next = if cfg!(target_os = "macos") {
            "cmd-shift-]"
        } else {
            "ctrl-pagedown"
        };
        press(cx, handle, next);
        assert_eq!(front(cx), Some(text.clone()));
        press(cx, handle, next);
        assert_eq!(front(cx), Some(image.clone()));

        let renamed = dir.path().join("c.png");
        fs::rename(&image, &renamed).unwrap();
        // 見張りの知らせが、名前の変更より先に届いた。
        let changes = FileChanges::of([image.clone()]);
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| tabs.files_changed(&changes, window, cx));
        })
        .unwrap();
        wait_until(cx, |cx| {
            render(cx, handle);
            has(cx, handle, "image-problem")
        });
        cx.update(|cx| tabs.update(cx, |tabs, cx| tabs.path_renamed(&image, &renamed, cx)));
        wait_until(cx, |cx| {
            render(cx, handle);
            !has(cx, handle, "image-problem")
        });
        let saved = cx.read(|cx| tabs.read(cx).saved_tabs(cx));
        assert_eq!(saved.active, Some(renamed.clone()));

        press(cx, handle, CLOSE_KEY);
        press(cx, handle, CLOSE_KEY);
        assert_eq!(tab_count(cx, &tabs), 0);
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| {
                tabs.restore(saved, &HashSet::new(), None, window, cx);
            });
        })
        .unwrap();
        wait_until(cx, |cx| {
            render(cx, handle);
            has(cx, handle, "image")
        });
        assert_eq!(tab_count(cx, &tabs), 2);
        assert_eq!(front(cx), Some(renamed));
    }

    #[gpui_kit::test]
    async fn editing_makes_the_file_unsaved_and_saving_writes_it(cx: &mut TestAppContext) {
        let (dir, path, handle, tabs) = dirty_file(cx).await;

        // 保存前のディスクは元のまま。
        assert_eq!(fs::read_to_string(&path).unwrap(), "hello");

        press(cx, handle, SAVE_KEY);
        wait_until(cx, |cx| unsaved(cx, &tabs) == 0);

        let content = active(cx, &tabs).unwrap().1;
        assert!(content.contains('X'), "{content:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
        drop(dir);
    }

    #[gpui_kit::test]
    async fn enter_after_a_method_chain_returns_to_the_indent_of_the_statement(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::Focusable as _;
        use gpui_kit::component::input::Undo;

        const CHAIN: &str = "<?php\n$parentPosts = Post::query()\n    ->with('comments')\n    \
                             ->orderBy('position')\n    ->published()\n    \
                             ->whereIn('id', $ids->keys())\n    ->get();";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.php");
        let text = format!("{CHAIN}\n");
        fs::write(&path, &text).unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        let editor = cx.read(|cx| tabs.read(cx).active_file().unwrap().state.clone());
        cx.update_window(handle, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.focus(window, cx);
                editor.set_selections(vec![(CHAIN.len()..CHAIN.len(), false)], cx);
            });
        })
        .unwrap();
        render(cx, handle);

        press(cx, handle, "enter");

        assert_eq!(active(cx, &tabs).unwrap().1, format!("{CHAIN}\n\n"));
        // 字下げのない新しい行の先頭に、カーソルがある。
        let cursors: Vec<_> = cx.read(|cx| {
            let selections = editor.read(cx).selections().into_iter();
            selections.map(|(range, _)| range).collect()
        });
        let cursor = CHAIN.len() + 1;
        assert_eq!(cursors, vec![cursor..cursor; 1]);

        cx.update_window(handle, |_, window, cx| {
            editor.focus_handle(cx).dispatch_action(&Undo, window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, handle);
        assert_eq!(active(cx, &tabs).unwrap().1, text);
    }

    #[gpui_kit::test]
    async fn closing_a_clean_tab_removes_it(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        fs::write(&path, "hello").unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);

        press(cx, handle, CLOSE_KEY);

        assert_eq!(tab_count(cx, &tabs), 0);
        assert!(!has(cx, handle, "discard"));
    }

    /// 未保存のファイルを外でも書き換えて、自動では保存できない状態を作る。見張りの知らせは
    /// 届いていないので、閉じるときの保存で初めて気づく。
    async fn conflicting_file(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        PathBuf,
        AnyWindowHandle,
        Entity<EditorTabs>,
    ) {
        let (dir, path, handle, tabs) = dirty_file(cx).await;
        fs::write(&path, "outside").unwrap();
        (dir, path, handle, tabs)
    }

    #[gpui_kit::test]
    async fn closing_a_dirty_tab_saves_it_at_once_without_asking(cx: &mut TestAppContext) {
        let (_dir, path, handle, tabs) = dirty_file(cx).await;
        let edited = active(cx, &tabs).unwrap().1;

        // テストの時計は進めないので、自動保存の待ちは過ぎない。
        press(cx, handle, CLOSE_KEY);
        wait_until(cx, |cx| tab_count(cx, &tabs) == 0);

        assert_eq!(fs::read_to_string(&path).unwrap(), edited);
        assert!(!has(cx, handle, "discard"));
    }

    #[gpui_kit::test]
    async fn closing_a_conflicting_tab_asks_and_discard_removes_it_without_writing(
        cx: &mut TestAppContext,
    ) {
        let (_dir, path, handle, tabs) = conflicting_file(cx).await;

        press(cx, handle, CLOSE_KEY);

        assert_eq!(tab_count(cx, &tabs), 1);
        assert!(has(cx, handle, "discard"));
        assert!(has(cx, handle, "cancel"));
        assert!(has(cx, handle, "save"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "outside");

        click(cx, handle, "discard");

        assert_eq!(tab_count(cx, &tabs), 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), "outside");
        assert!(!has(cx, handle, "discard"));
    }

    #[gpui_kit::test]
    async fn cancelling_the_close_dialog_keeps_the_dirty_tab(cx: &mut TestAppContext) {
        let (_dir, path, handle, tabs) = conflicting_file(cx).await;

        press(cx, handle, CLOSE_KEY);
        click(cx, handle, "cancel");

        assert_eq!(tab_count(cx, &tabs), 1);
        assert_eq!(unsaved(cx, &tabs), 1);
        assert_eq!(fs::read_to_string(&path).unwrap(), "outside");
        assert!(!has(cx, handle, "discard"));
    }

    #[gpui_kit::test]
    async fn the_close_button_of_a_conflicting_tab_asks_and_save_overwrites(
        cx: &mut TestAppContext,
    ) {
        let (_dir, path, handle, tabs) = conflicting_file(cx).await;
        let edited = active(cx, &tabs).unwrap().1;

        click(cx, handle, close_button(&path));

        assert_eq!(tab_count(cx, &tabs), 1);
        click(cx, handle, "save");
        wait_until(cx, |cx| tab_count(cx, &tabs) == 0);

        assert_eq!(fs::read_to_string(&path).unwrap(), edited);
    }

    #[gpui_kit::test]
    async fn the_close_key_in_the_editor_closes_the_tab_not_the_window(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        fs::write(&path, "hello").unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);

        press(cx, handle, CLOSE_KEY);

        assert_eq!(tab_count(cx, &tabs), 0);
        assert!(cx.update(|cx| cx.windows()).contains(&handle));
    }

    // ---- 自動保存 ----

    /// テストの時計を進め、その間に始まる処理を終わらせる。
    fn advance(cx: &mut TestAppContext, duration: Duration) {
        cx.executor().advance_clock(duration);
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    async fn an_edit_is_saved_after_typing_stops_for_the_delay(cx: &mut TestAppContext) {
        let (_dir, path, handle, tabs) = dirty_file(cx).await;
        // 待ちの 6 割で打ち足すと、最初の編集から待ち以上が過ぎても保存しない。
        let part = AUTO_SAVE_DELAY * 3 / 5;
        advance(cx, part);
        type_text(cx, handle, "Y");
        advance(cx, part);
        assert_eq!(fs::read_to_string(&path).unwrap(), "hello");
        assert_eq!(unsaved(cx, &tabs), 1);

        advance(cx, AUTO_SAVE_DELAY * 2 / 5);
        wait_until(cx, |cx| unsaved(cx, &tabs) == 0);

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            active(cx, &tabs).unwrap().1
        );
    }

    #[gpui_kit::test]
    async fn auto_save_stops_on_an_outside_change_until_saved_explicitly(cx: &mut TestAppContext) {
        let (_dir, path, handle, tabs) = dirty_file(cx).await;
        let notices = record_notices(&tabs, cx);
        // 見張りが知らせる前に、自動保存の時間が来る。
        fs::write(&path, "outside").unwrap();

        advance(cx, AUTO_SAVE_DELAY);
        wait_until(cx, |_| notices.borrow().len() == 1);
        assert_eq!(fs::read_to_string(&path).unwrap(), "outside");
        assert_eq!(unsaved(cx, &tabs), 1);

        // 後から届く通知でも、次の編集でも、警告を重ねず、上書きしない。
        files_changed(cx, handle, &tabs, &path);
        type_text(cx, handle, "Y");
        advance(cx, AUTO_SAVE_DELAY);
        assert_eq!(fs::read_to_string(&path).unwrap(), "outside");
        assert_eq!(unsaved(cx, &tabs), 1);
        assert_eq!(notices.borrow().len(), 1);

        press(cx, handle, SAVE_KEY);
        wait_until(cx, |cx| unsaved(cx, &tabs) == 0);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            active(cx, &tabs).unwrap().1
        );

        type_text(cx, handle, "Z");
        advance(cx, AUTO_SAVE_DELAY);
        wait_until(cx, |cx| unsaved(cx, &tabs) == 0);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            active(cx, &tabs).unwrap().1
        );
    }

    #[gpui_kit::test]
    async fn auto_save_does_not_recreate_a_deleted_file_until_saved_explicitly(
        cx: &mut TestAppContext,
    ) {
        let (_dir, path, handle, tabs) = dirty_file(cx).await;
        let notices = record_notices(&tabs, cx);
        fs::remove_file(&path).unwrap();

        advance(cx, AUTO_SAVE_DELAY);
        wait_until(cx, |_| notices.borrow().len() == 1);
        type_text(cx, handle, "Y");
        advance(cx, AUTO_SAVE_DELAY);
        assert!(!path.exists());
        assert_eq!(unsaved(cx, &tabs), 1);
        assert_eq!(notices.borrow().len(), 1);

        press(cx, handle, SAVE_KEY);
        wait_until(cx, |cx| unsaved(cx, &tabs) == 0);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            active(cx, &tabs).unwrap().1
        );

        type_text(cx, handle, "Z");
        advance(cx, AUTO_SAVE_DELAY);
        wait_until(cx, |cx| unsaved(cx, &tabs) == 0);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            active(cx, &tabs).unwrap().1
        );
    }

    #[gpui_kit::test]
    async fn auto_save_after_a_rename_writes_to_the_new_path(cx: &mut TestAppContext) {
        let (dir, path, _handle, tabs) = dirty_file(cx).await;
        let renamed = dir.path().join("renamed.txt");
        // 自動保存を待っている間に、名前が変わる。
        fs::rename(&path, &renamed).unwrap();
        cx.update(|cx| tabs.update(cx, |tabs, cx| tabs.path_renamed(&path, &renamed, cx)));

        advance(cx, AUTO_SAVE_DELAY);
        wait_until(cx, |cx| unsaved(cx, &tabs) == 0);

        assert_eq!(
            fs::read_to_string(&renamed).unwrap(),
            active(cx, &tabs).unwrap().1
        );
        assert!(!path.exists());
    }

    // ---- ファイルの新旧の比較 ----

    /// `README.md` をステージした後にさらに書き換えたリポジトリと、そのステージ済み・未ステージの比較。
    fn changed_repo(
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, Entity<GitState>, Comparison, Comparison) {
        let dir = init();
        let readme = dir.path().join("README.md");
        fs::write(&readme, "staged\n").unwrap();
        git(dir.path(), &["add", "README.md"]);
        fs::write(&readme, "work\n").unwrap();
        let repository = Repository::discover(dir.path()).unwrap();
        let snapshot = repository.snapshot(10).unwrap();
        let staged = Comparison::new(Revisions::Staged, snapshot.changes().staged()[0].clone());
        let unstaged = Comparison::new(
            Revisions::Unstaged,
            snapshot.changes().unstaged()[0].clone(),
        );
        let state = cx.new(|cx| GitState::new(repository, cx));
        cx.run_until_parked();
        (dir, state, staged, unstaged)
    }

    fn open_diff(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        tabs: &Entity<EditorTabs>,
        state: &Entity<GitState>,
        comparison: &Comparison,
    ) {
        let comparison = comparison.clone();
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| {
                tabs.open_diff(comparison, state, window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, handle);
    }

    /// 前面の比較のタブの比較。
    fn active_diff(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> Option<Comparison> {
        cx.read(|cx| tabs.read(cx).active_comparison(cx).cloned())
    }

    #[gpui_kit::test]
    async fn opening_the_same_comparison_twice_keeps_one_tab(cx: &mut TestAppContext) {
        let (handle, tabs) = setup(cx).await;
        let (_dir, state, staged, _) = changed_repo(cx);

        open_diff(cx, handle, &tabs, &state, &staged);
        open_diff(cx, handle, &tabs, &state, &staged);

        assert_eq!(tab_count(cx, &tabs), 1);
        assert_eq!(active_diff(cx, &tabs), Some(staged));
    }

    #[gpui_kit::test]
    async fn staged_and_unstaged_comparisons_have_their_own_tabs(cx: &mut TestAppContext) {
        let (handle, tabs) = setup(cx).await;
        let (_dir, state, staged, unstaged) = changed_repo(cx);

        open_diff(cx, handle, &tabs, &state, &staged);
        open_diff(cx, handle, &tabs, &state, &unstaged);
        assert_eq!(tab_count(cx, &tabs), 2);
        assert_eq!(active_diff(cx, &tabs), Some(unstaged));

        // 開いている比較は、そのタブを前面に出す。
        open_diff(cx, handle, &tabs, &state, &staged);
        assert_eq!(tab_count(cx, &tabs), 2);
        assert_eq!(active_diff(cx, &tabs), Some(staged));
    }

    #[gpui_kit::test]
    async fn the_close_key_closes_a_comparison_without_asking(cx: &mut TestAppContext) {
        let (handle, tabs) = setup(cx).await;
        let (_dir, state, _, unstaged) = changed_repo(cx);
        open_diff(cx, handle, &tabs, &state, &unstaged);

        press(cx, handle, CLOSE_KEY);

        assert_eq!(tab_count(cx, &tabs), 0);
        assert!(!has(cx, handle, "discard"));
        assert!(cx.update(|cx| cx.windows()).contains(&handle));
    }

    #[gpui_kit::test]
    async fn a_comparison_is_not_counted_as_unsaved(cx: &mut TestAppContext) {
        let (handle, tabs) = setup(cx).await;
        let (_dir, state, _, unstaged) = changed_repo(cx);

        open_diff(cx, handle, &tabs, &state, &unstaged);

        assert_eq!(unsaved(cx, &tabs), 0);
    }

    #[gpui_kit::test]
    async fn a_file_and_its_comparison_have_their_own_tabs_and_close_diffs_keeps_the_file(
        cx: &mut TestAppContext,
    ) {
        let (handle, tabs) = setup(cx).await;
        let (dir, state, staged, unstaged) = changed_repo(cx);
        let path = dir.path().join("README.md");
        open_diff(cx, handle, &tabs, &state, &staged);
        open_file(cx, handle, &tabs, &path);
        open_diff(cx, handle, &tabs, &state, &unstaged);
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| {
                let pane = tabs.tabs.active_pane();
                tabs.activate(super::TabAt { pane, ix: 1 }, window, cx);
            });
        })
        .unwrap();
        type_text(cx, handle, "X");
        assert_eq!(unsaved(cx, &tabs), 1);

        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| tabs.close_diffs(window, cx));
        })
        .unwrap();
        cx.run_until_parked();

        assert_eq!(tab_count(cx, &tabs), 1);
        assert_eq!(unsaved(cx, &tabs), 1);
        assert_eq!(
            active(cx, &tabs).map(|(name, _)| name).as_deref(),
            Some("README.md")
        );
    }

    // ---- 外で起きた変更の反映 ----

    /// `path` が外で変わったと知らせ、読み直しが終わるまで進める。
    pub(crate) fn files_changed(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        tabs: &Entity<EditorTabs>,
        path: &Path,
    ) {
        let changes = FileChanges::of([path.to_path_buf()]);
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| tabs.files_changed(&changes, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, handle);
    }

    /// 前面のファイルのエディタ。
    pub(crate) fn active_editor(
        cx: &TestAppContext,
        tabs: &Entity<EditorTabs>,
    ) -> Entity<EditorState> {
        cx.read(|cx| {
            tabs.read(cx)
                .tabs
                .active_item()
                .and_then(super::OpenTab::file)
                .map(|file| file.state.clone())
                .expect("active file")
        })
    }

    #[gpui_kit::test]
    async fn a_clean_file_changed_outside_is_reloaded_and_keeps_the_cursor(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        fs::write(&path, "one\ntwo\nthree").unwrap();
        let (handle, tabs) = setup(cx).await;
        let notices = record_notices(&tabs, cx);
        open_file(cx, handle, &tabs, &path);
        let editor = active_editor(cx, &tabs);
        cx.update_window(handle, |_, window, cx| {
            editor.update(cx, |state, cx| {
                state.set_cursor_position(Position::new(1, 2), window, cx);
            });
        })
        .unwrap();
        fs::write(&path, "ONE\nTWO\nTHREE\nFOUR").unwrap();

        files_changed(cx, handle, &tabs, &path);

        assert_eq!(active(cx, &tabs).unwrap().1, "ONE\nTWO\nTHREE\nFOUR");
        assert_eq!(unsaved(cx, &tabs), 0);
        assert_eq!(
            cx.read(|cx| editor.read(cx).cursor_position()),
            Position::new(1, 2)
        );
        assert_eq!(notices.borrow().len(), 0);
    }

    #[gpui_kit::test]
    async fn an_unsaved_file_changed_outside_is_not_overwritten_and_warns_once(
        cx: &mut TestAppContext,
    ) {
        let (_dir, path, handle, tabs) = dirty_file(cx).await;
        let notices = record_notices(&tabs, cx);
        let edited = active(cx, &tabs).unwrap().1;
        fs::write(&path, "outside").unwrap();

        files_changed(cx, handle, &tabs, &path);
        // 中身が変わっていない通知では、もう一度知らせない。
        files_changed(cx, handle, &tabs, &path);

        assert_eq!(active(cx, &tabs).unwrap().1, edited);
        assert_eq!(unsaved(cx, &tabs), 1);
        assert_eq!(fs::read_to_string(&path).unwrap(), "outside");
        assert_eq!(notices.borrow().len(), 1);
    }

    #[gpui_kit::test]
    async fn the_change_made_by_saving_is_not_treated_as_an_outside_change(
        cx: &mut TestAppContext,
    ) {
        let (_dir, path, handle, tabs) = dirty_file(cx).await;
        let notices = record_notices(&tabs, cx);
        press(cx, handle, SAVE_KEY);
        assert_eq!(unsaved(cx, &tabs), 0);
        // 保存の通知が届く前に、続きを打っている。
        type_text(cx, handle, "Y");
        let edited = active(cx, &tabs).unwrap().1;

        files_changed(cx, handle, &tabs, &path);

        assert_eq!(active(cx, &tabs).unwrap().1, edited);
        assert_eq!(unsaved(cx, &tabs), 1);
        assert_eq!(notices.borrow().len(), 0);
    }

    #[gpui_kit::test]
    async fn the_tab_of_a_deleted_file_stays_with_its_content(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        fs::write(&path, "hello").unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        fs::remove_file(&path).unwrap();

        files_changed(cx, handle, &tabs, &path);

        assert_eq!(tab_count(cx, &tabs), 1);
        assert_eq!(
            active(cx, &tabs),
            Some(("note.txt".to_owned(), "hello".to_owned()))
        );
        assert_eq!(unsaved(cx, &tabs), 0);
    }

    #[gpui_kit::test]
    async fn reloading_replaces_only_the_changed_part(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        fs::write(&path, "one\ntwo\n").unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        let editor = active_editor(cx, &tabs);
        let edits = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let edits = edits.clone();
            cx.subscribe(&editor, move |_, event: &InputEditsEvent, _| {
                for (edit, _) in event.edits() {
                    edits
                        .borrow_mut()
                        .push((edit.start_byte, edit.new_end_byte));
                }
            })
            .detach();
        });
        fs::write(&path, "one\ntwo\nthree\n").unwrap();

        files_changed(cx, handle, &tabs, &path);

        assert_eq!(active(cx, &tabs).unwrap().1, "one\ntwo\nthree\n");
        assert_eq!(unsaved(cx, &tabs), 0);
        assert_eq!(*edits.borrow(), [(8, 14)]);
    }

    // ---- 大きいファイル ----

    const LIGHT_BANNER: &str = "light-file-banner";

    /// `name` に、`line` を繰り返した、軽くして開く大きさのファイルを作る。
    fn large_file(name: &str, line: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        fs::write(&path, line.repeat(LIGHT_BYTES / line.len() + 1)).unwrap();
        (dir, path)
    }

    fn highlighter(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> String {
        let editor = active_editor(cx, tabs);
        cx.read(|cx| editor.read(cx).language_name().to_string())
    }

    #[gpui_kit::test]
    async fn a_large_source_file_opens_without_highlighting_and_says_so(cx: &mut TestAppContext) {
        let (dir, path) = large_file("big.json", "{\"a\": 1}\n");
        let small = dir.path().join("small.json");
        fs::write(&small, "{}").unwrap();
        let (handle, tabs) = setup(cx).await;

        open_file(cx, handle, &tabs, &path);
        assert_eq!(highlighter(cx, &tabs), "text");
        assert!(has(cx, handle, LIGHT_BANNER));

        open_file(cx, handle, &tabs, &small);
        assert_eq!(highlighter(cx, &tabs), "json");
        assert!(!has(cx, handle, LIGHT_BANNER));
    }

    #[gpui_kit::test]
    async fn renaming_a_large_file_does_not_turn_highlighting_on(cx: &mut TestAppContext) {
        let (dir, path) = large_file("big.csv", "1,2,3\n");
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        // CSV には、もともとハイライトも言語サーバーもない。
        assert!(!has(cx, handle, LIGHT_BANNER));

        let renamed = dir.path().join("big.json");
        cx.update(|cx| tabs.update(cx, |tabs, cx| tabs.path_renamed(&path, &renamed, cx)));
        render(cx, handle);

        assert_eq!(highlighter(cx, &tabs), "text");
        assert!(has(cx, handle, LIGHT_BANNER));
    }

    #[gpui_kit::test]
    async fn a_large_swift_interface_is_highlighted_until_renamed(cx: &mut TestAppContext) {
        let (dir, path) = large_file(
            "Swift.Math.Integers.swiftinterface",
            "public struct Int {}\n",
        );
        let (handle, tabs) = setup(cx).await;

        open_file(cx, handle, &tabs, &path);
        assert_eq!(highlighter(cx, &tabs), "swift");
        assert!(!has(cx, handle, LIGHT_BANNER));

        // 普通の Swift のファイルになれば、上限は 2 MB に戻る。
        let renamed = dir.path().join("Swift.Math.Integers.swift");
        cx.update(|cx| tabs.update(cx, |tabs, cx| tabs.path_renamed(&path, &renamed, cx)));
        render(cx, handle);

        assert_eq!(highlighter(cx, &tabs), "text");
        assert!(has(cx, handle, LIGHT_BANNER));
    }

    #[gpui_kit::test]
    async fn a_swift_interface_over_3_mb_opens_without_highlighting(cx: &mut TestAppContext) {
        const LINE: &str = "public struct Int {}\n";
        let (_dir, path) = large_file("Huge.swiftinterface", LINE);
        // `.swiftinterface` の上限（3 MB）も超える大きさに書き直す。
        fs::write(&path, LINE.repeat(3 * 1024 * 1024 / LINE.len() + 1)).unwrap();
        let (handle, tabs) = setup(cx).await;

        open_file(cx, handle, &tabs, &path);

        assert_eq!(highlighter(cx, &tabs), "text");
        assert!(has(cx, handle, LIGHT_BANNER));
    }

    #[gpui_kit::test]
    async fn a_heavy_long_line_is_wrapped_and_others_are_not(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dump.sql");
        fs::write(&path, "a".repeat(100_000)).unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        let wrapped = |cx: &mut TestAppContext| {
            let editor = active_editor(cx, &tabs);
            cx.read(|cx| editor.read(cx).display_map().display_row_count() > 1)
        };
        assert!(!wrapped(cx));

        fs::write(&path, "日本語".repeat(10_000)).unwrap();
        files_changed(cx, handle, &tabs, &path);
        render(cx, handle);
        assert!(wrapped(cx));

        let other = dir.path().join("other.sql");
        fs::copy(&path, &other).unwrap();
        open_file(cx, handle, &tabs, &other);
        assert!(wrapped(cx));
    }

    #[gpui_kit::test]
    async fn a_large_file_is_saved_in_full(cx: &mut TestAppContext) {
        let (_dir, path) = large_file("big.csv", "1,2,3\n");
        let before = fs::read_to_string(&path).unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        type_text(cx, handle, "0,");
        advance(cx, AUTO_SAVE_DELAY);
        wait_until(cx, |cx| unsaved(cx, &tabs) == 0);
        // 違っていても、2 MB の中身は出さない。
        let saved = fs::read_to_string(&path).unwrap();
        assert_eq!(saved.len(), before.len() + 2);
        assert_eq!(
            saved.strip_prefix("0,").map(fingerprint),
            Some(fingerprint(&before))
        );
    }

    // ---- ファイルツリーでの名前の変更と削除 ----

    fn open_paths(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> Vec<PathBuf> {
        cx.read(|cx| {
            let tabs = tabs.read(cx);
            tabs.editors().map(|(path, _)| path.to_path_buf()).collect()
        })
    }

    fn active_path(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> Option<PathBuf> {
        cx.read(|cx| tabs.read(cx).active_path().map(Path::to_path_buf))
    }

    /// `dir/a.txt`・`dir/b.txt`・`keep.txt` をこの順に開く。
    async fn three_files(
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, AnyWindowHandle, Entity<EditorTabs>) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dir")).unwrap();
        let (handle, tabs) = setup(cx).await;
        for name in ["dir/a.txt", "dir/b.txt", "keep.txt"] {
            let path = dir.path().join(name);
            fs::write(&path, "x").unwrap();
            open_file(cx, handle, &tabs, &path);
        }
        (dir, handle, tabs)
    }

    #[gpui_kit::test]
    async fn the_active_path_is_that_of_the_front_file(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        fs::write(&path, "hello").unwrap();
        let (handle, tabs) = setup(cx).await;
        assert_eq!(active_path(cx, &tabs), None);

        open_file(cx, handle, &tabs, &path);

        assert_eq!(active_path(cx, &tabs), Some(path));
    }

    #[gpui_kit::test]
    async fn renaming_a_file_moves_its_tab_to_the_new_path(cx: &mut TestAppContext) {
        let (dir, _handle, tabs) = three_files(cx).await;
        let from = dir.path().join("keep.txt");
        let to = dir.path().join("renamed.rs");

        cx.update(|cx| tabs.update(cx, |tabs, cx| tabs.path_renamed(&from, &to, cx)));

        assert_eq!(active_path(cx, &tabs), Some(to));
        assert_eq!(active(cx, &tabs).unwrap().0, "renamed.rs");
        assert_eq!(open_paths(cx, &tabs)[0], dir.path().join("dir/a.txt"));
    }

    #[gpui_kit::test]
    async fn renaming_a_directory_moves_the_tabs_inside_it(cx: &mut TestAppContext) {
        let (dir, _handle, tabs) = three_files(cx).await;
        let root = dir.path().to_path_buf();

        cx.update(|cx| {
            tabs.update(cx, |tabs, cx| {
                tabs.path_renamed(&root.join("dir"), &root.join("moved"), cx);
            });
        });

        assert_eq!(
            open_paths(cx, &tabs),
            [
                root.join("moved/a.txt"),
                root.join("moved/b.txt"),
                root.join("keep.txt")
            ]
        );
    }

    #[gpui_kit::test]
    async fn removing_a_directory_closes_its_tabs_but_keeps_unsaved_ones(cx: &mut TestAppContext) {
        let (dir, handle, tabs) = three_files(cx).await;
        let root = dir.path().to_path_buf();
        // `dir/b.txt` を前面に出して、未保存にする。
        open_file(cx, handle, &tabs, &root.join("dir/b.txt"));
        type_text(cx, handle, "Y");
        assert_eq!(unsaved(cx, &tabs), 1);

        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| {
                tabs.path_removed(&root.join("dir"), window, cx);
            });
        })
        .unwrap();

        assert_eq!(
            open_paths(cx, &tabs),
            [root.join("dir/b.txt"), root.join("keep.txt")]
        );
        assert_eq!(unsaved(cx, &tabs), 1);
    }

    /// 少し待ってから、同じファイルの 3 行目を定義として答える。
    struct SlowDefinition;

    const DEFINITION_DELAY: Duration = Duration::from_millis(500);

    impl DefinitionProvider for SlowDefinition {
        fn definitions(
            &self,
            _: &Rope,
            _: usize,
            _: &mut Window,
            cx: &mut App,
        ) -> Task<anyhow::Result<Vec<LocationLink>>> {
            let delay = cx.background_executor().timer(DEFINITION_DELAY);
            cx.background_spawn(async move {
                delay.await;
                let range = lsp_types::Range::new(Position::new(2, 0), Position::new(2, 0));
                Ok(vec![LocationLink {
                    origin_selection_range: None,
                    target_uri: "file:///a.txt".parse()?,
                    target_range: range,
                    target_selection_range: range,
                }])
            })
        }
    }

    /// 定義の答えが遅いエディタの 1 行目の文字を、マウスを重ねておかずに `modifiers` で押す。
    async fn press_first_line(
        cx: &mut TestAppContext,
        modifiers: Modifiers,
    ) -> (tempfile::TempDir, AnyWindowHandle, Entity<EditorState>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "abcdef\n\nghi\n").unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        let editor = active_editor(cx, &tabs);
        cx.update_window(handle, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.lsp_mut().definition_provider = Some(Rc::new(SlowDefinition));
                editor.set_cursor_position(Position::new(1, 0), window, cx);
            });
            window.render_frame(cx);
            let position = editor.read(cx).range_to_bounds(&(2..3)).unwrap().center();
            let press = MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count: 1,
                first_mouse: false,
            };
            window.dispatch_event(press.to_platform_input(), cx);
            let release = MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count: 1,
            };
            window.dispatch_event(release.to_platform_input(), cx);
        })
        .unwrap();
        cx.run_until_parked();
        (dir, handle, editor)
    }

    fn cursor_line(cx: &TestAppContext, editor: &Entity<EditorState>) -> u32 {
        cx.read_entity(editor, |editor, _| editor.cursor_position().line)
    }

    #[gpui_kit::test]
    async fn a_definition_click_jumps_even_if_the_answer_arrives_later(cx: &mut TestAppContext) {
        let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
        let (_dir, _, editor) = press_first_line(cx, secondary).await;
        assert_eq!(cursor_line(cx, &editor), 0);

        cx.executor().advance_clock(DEFINITION_DELAY);
        cx.run_until_parked();
        assert_eq!(cursor_line(cx, &editor), 2);
    }

    #[gpui_kit::test]
    async fn moving_the_cursor_while_waiting_gives_up_the_jump(cx: &mut TestAppContext) {
        let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
        let (_dir, handle, editor) = press_first_line(cx, secondary).await;
        cx.update_window(handle, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(1, 0), window, cx);
            });
        })
        .unwrap();

        cx.executor().advance_clock(DEFINITION_DELAY);
        cx.run_until_parked();
        assert_eq!(cursor_line(cx, &editor), 1);
    }

    #[gpui_kit::test]
    async fn a_plain_click_only_places_the_cursor(cx: &mut TestAppContext) {
        let (_dir, _, editor) = press_first_line(cx, Modifiers::default()).await;
        cx.executor().advance_clock(DEFINITION_DELAY);
        cx.run_until_parked();
        assert_eq!(cursor_line(cx, &editor), 0);
    }

    // ---- 開いていたタブの保存と復元 ----

    /// `dir` に `names` を、行が並ぶ中身で置く。
    fn files(names: &[&str]) -> (tempfile::TempDir, Vec<PathBuf>) {
        let dir = tempfile::tempdir().unwrap();
        let paths = names
            .iter()
            .map(|name| {
                let path = dir.path().join(name);
                fs::write(&path, "one\ntwo\nthree\n").unwrap();
                path
            })
            .collect();
        (dir, paths)
    }

    fn saved(paths: &[&PathBuf], active: Option<&PathBuf>) -> SavedTabs {
        SavedTabs {
            tabs: paths
                .iter()
                .map(|path| SavedTab {
                    path: (*path).clone(),
                    view: EditorView::default(),
                })
                .collect(),
            active: active.cloned(),
            ..SavedTabs::default()
        }
    }

    /// `Workbench` と同じく、切り替える直前の前面のタブを `front` に渡して戻す。
    fn restore(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        tabs: &Entity<EditorTabs>,
        saved: SavedTabs,
        stale: &[&PathBuf],
    ) {
        let stale: HashSet<PathBuf> = stale.iter().map(|path| (*path).clone()).collect();
        let front = active_path(cx, tabs);
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| {
                tabs.restore(saved, &stale, front.as_deref(), window, cx);
            });
        })
        .unwrap();
        render(cx, handle);
    }

    /// 前面のタブが読み終わるまで待つ。
    fn wait_front_loaded(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        tabs: &Entity<EditorTabs>,
    ) {
        wait_until(cx, |cx| {
            cx.read(|cx| tabs.read(cx).active_editor().is_some())
        });
        render(cx, handle);
    }

    fn all_paths(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> Vec<PathBuf> {
        cx.read(|cx| tabs.read(cx).paths().map(Path::to_path_buf).collect())
    }

    fn saved_tabs(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> SavedTabs {
        cx.read(|cx| tabs.read(cx).saved_tabs(cx))
    }

    #[gpui_kit::test]
    async fn restored_tabs_keep_their_order_and_only_the_front_one_is_read(
        cx: &mut TestAppContext,
    ) {
        let (_dir, paths) = files(&["a", "b", "c"]);
        let (handle, tabs) = setup(cx).await;
        let wanted = saved(&[&paths[0], &paths[1], &paths[2]], Some(&paths[1]));

        restore(cx, handle, &tabs, wanted.clone(), &[]);
        wait_front_loaded(cx, handle, &tabs);

        assert_eq!(all_paths(cx, &tabs), paths);
        assert_eq!(active_path(cx, &tabs), Some(paths[1].clone()));
        assert_eq!(open_paths(cx, &tabs), [paths[1].clone()]);
        // まだ読んでいないタブも、そのまま覚え直せる。
        assert_eq!(saved_tabs(cx, &tabs), wanted);
        for path in &paths {
            cx.update_window(handle, |_, window, _| {
                assert!(window.try_find(close_button(path)).is_some());
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    async fn a_restored_tab_is_read_when_it_comes_to_the_front(cx: &mut TestAppContext) {
        let (_dir, paths) = files(&["a", "b"]);
        let (handle, tabs) = setup(cx).await;
        restore(cx, handle, &tabs, saved(&[&paths[0], &paths[1]], None), &[]);
        wait_front_loaded(cx, handle, &tabs);
        // 戻した後の中身が出るなら、戻したときには読んでいない。
        fs::write(&paths[1], "changed later").unwrap();

        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| tabs.open(paths[1].clone(), window, cx));
        })
        .unwrap();
        wait_front_loaded(cx, handle, &tabs);

        assert_eq!(
            active(cx, &tabs),
            Some(("b".to_owned(), "changed later".to_owned()))
        );
        assert_eq!(all_paths(cx, &tabs), paths);
    }

    #[gpui_kit::test]
    async fn restoring_does_not_take_the_focus(cx: &mut TestAppContext) {
        let (_dir, paths) = files(&["a"]);
        let (handle, tabs) = setup(cx).await;

        restore(cx, handle, &tabs, saved(&[&paths[0]], Some(&paths[0])), &[]);
        wait_front_loaded(cx, handle, &tabs);

        cx.update_window(handle, |_, window, cx| {
            assert!(!tabs.read(cx).focus_handle.contains_focused(window, cx));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    async fn the_first_tab_comes_to_the_front_when_the_saved_front_file_is_gone_at_startup(
        cx: &mut TestAppContext,
    ) {
        let (dir, paths) = files(&["a", "b"]);
        let gone = dir.path().join("gone");
        let (handle, tabs) = setup(cx).await;

        restore(
            cx,
            handle,
            &tabs,
            saved(&[&paths[0], &paths[1]], Some(&gone)),
            &[],
        );

        assert_eq!(active_path(cx, &tabs), Some(paths[0].clone()));
    }

    #[gpui_kit::test]
    async fn the_first_tab_comes_to_the_front_when_the_front_file_is_gone_after_a_switch(
        cx: &mut TestAppContext,
    ) {
        let (_dir, paths) = files(&["a", "b", "gone"]);
        let (handle, tabs) = setup(cx).await;
        for path in &paths {
            open_file(cx, handle, &tabs, path);
        }
        fs::remove_file(&paths[2]).unwrap();

        // 覚えていないブランチへの切り替え: 直前の状態から、なくなったファイルを除いて渡される。
        restore(
            cx,
            handle,
            &tabs,
            saved(&[&paths[0], &paths[1]], Some(&paths[2])),
            &[&paths[2]],
        );

        assert_eq!(all_paths(cx, &tabs), paths[..2]);
        assert_eq!(active_path(cx, &tabs), Some(paths[0].clone()));
    }

    #[gpui_kit::test]
    async fn switching_closes_stale_tabs_but_keeps_unsaved_and_other_ones(cx: &mut TestAppContext) {
        let (_dir, paths) = files(&["clean", "dirty", "other", "target"]);
        let [clean, dirty, other, target] = [&paths[0], &paths[1], &paths[2], &paths[3]];
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, clean);
        open_file(cx, handle, &tabs, other);
        open_file(cx, handle, &tabs, dirty);
        type_text(cx, handle, "X");

        restore(
            cx,
            handle,
            &tabs,
            saved(&[target], Some(target)),
            &[clean, dirty],
        );
        wait_front_loaded(cx, handle, &tabs);

        // 戻したものを先頭に並べ、残すものは後ろ。
        assert_eq!(
            all_paths(cx, &tabs),
            [target.clone(), other.clone(), dirty.clone()]
        );
        assert_eq!(active_path(cx, &tabs), Some(target.clone()));
        assert_eq!(unsaved(cx, &tabs), 1);
    }

    #[gpui_kit::test]
    async fn the_tab_the_user_chose_while_restoring_stays_in_front(cx: &mut TestAppContext) {
        let (_dir, paths) = files(&["mine", "saved"]);
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &paths[0]);

        // 戻し始めたときは何も前面になかった（`front` が `None`）。
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| {
                tabs.restore(
                    saved(&[&paths[1]], Some(&paths[1])),
                    &HashSet::new(),
                    None,
                    window,
                    cx,
                );
            });
        })
        .unwrap();

        assert_eq!(all_paths(cx, &tabs), [paths[1].clone(), paths[0].clone()]);
        assert_eq!(active_path(cx, &tabs), Some(paths[0].clone()));
    }

    #[gpui_kit::test]
    async fn the_cursor_is_restored(cx: &mut TestAppContext) {
        let (_dir, paths) = files(&["a"]);
        let (handle, tabs) = setup(cx).await;
        let mut wanted = saved(&[&paths[0]], Some(&paths[0]));
        wanted.tabs[0].view.cursor = Position::new(1, 2);

        restore(cx, handle, &tabs, wanted.clone(), &[]);
        wait_front_loaded(cx, handle, &tabs);

        let editor = active_editor(cx, &tabs);
        assert_eq!(
            cx.read(|cx| editor.read(cx).cursor_position()),
            Position::new(1, 2)
        );
        assert_eq!(saved_tabs(cx, &tabs), wanted);
    }

    /// 長いファイルを `view` で戻して、描いた後の位置を返す。
    async fn restored_view(cx: &mut TestAppContext, view: EditorView) -> EditorView {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.txt");
        fs::write(&path, "line\n".repeat(300)).unwrap();
        let (handle, tabs) = setup(cx).await;
        let mut wanted = saved(&[&path], Some(&path));
        wanted.tabs[0].view = view;

        restore(cx, handle, &tabs, wanted, &[]);
        wait_front_loaded(cx, handle, &tabs);
        for _ in 0..3 {
            cx.run_until_parked();
            render(cx, handle);
        }

        saved_tabs(cx, &tabs).tabs[0].view
    }

    #[gpui_kit::test]
    async fn the_scroll_position_is_restored(cx: &mut TestAppContext) {
        let view = EditorView {
            cursor: Position::new(100, 0),
            scroll: (0., -1800.),
            ..EditorView::default()
        };
        assert_eq!(restored_view(cx, view).await, view);
    }

    #[gpui_kit::test]
    async fn a_scroll_position_away_from_the_cursor_is_restored(cx: &mut TestAppContext) {
        let view = EditorView {
            cursor: Position::new(0, 0),
            scroll: (0., -1800.),
            ..EditorView::default()
        };
        assert_eq!(restored_view(cx, view).await, view);
    }

    #[gpui_kit::test]
    async fn comparisons_are_not_saved(cx: &mut TestAppContext) {
        let (handle, tabs) = setup(cx).await;
        let (dir, state, staged, _) = changed_repo(cx);
        let path = dir.path().join("README.md");
        open_file(cx, handle, &tabs, &path);
        open_diff(cx, handle, &tabs, &state, &staged);

        let saved = saved_tabs(cx, &tabs);

        assert_eq!(
            saved.tabs.iter().map(|tab| &tab.path).collect::<Vec<_>>(),
            [&path]
        );
        assert_eq!(saved.active, None);
    }

    #[gpui_kit::test]
    async fn renaming_and_removing_apply_to_tabs_that_are_not_read_yet(cx: &mut TestAppContext) {
        let (dir, paths) = files(&["front", "renamed", "removed"]);
        let (handle, tabs) = setup(cx).await;
        restore(
            cx,
            handle,
            &tabs,
            saved(&[&paths[0], &paths[1], &paths[2]], Some(&paths[0])),
            &[],
        );
        wait_front_loaded(cx, handle, &tabs);
        let to = dir.path().join("new-name");
        fs::rename(&paths[1], &to).unwrap();

        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| {
                tabs.path_renamed(&paths[1], &to, cx);
                tabs.path_removed(&paths[2], window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();

        assert_eq!(all_paths(cx, &tabs), [paths[0].clone(), to.clone()]);
        open_file(cx, handle, &tabs, &to);
        wait_front_loaded(cx, handle, &tabs);
        assert_eq!(active(cx, &tabs).unwrap().0, "new-name");
    }

    // ---- 指定した位置を開いたときのスクロール ----

    /// 1 画面に収まらない、300 行のファイル。
    fn long_file() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.txt");
        fs::write(&path, "line\n".repeat(300)).unwrap();
        (dir, path)
    }

    /// 読み込みと描画の後に寄せる処理まで、進めて描く。
    fn settle(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        for _ in 0..3 {
            cx.run_until_parked();
            render(cx, handle);
        }
    }

    /// `path` の `line`（0 始まり）を指定して開き、そのエディタを返す。
    fn open_at_line(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        tabs: &Entity<EditorTabs>,
        path: &Path,
        line: u32,
    ) -> Entity<EditorState> {
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| {
                let placement = Box::new(move |_: &Rope| Position::new(line, 0));
                tabs.open_at(path.to_path_buf(), Some(placement), window, cx);
            });
        })
        .unwrap();
        wait_until(cx, |cx| {
            cx.read(|cx| {
                let tabs = tabs.read(cx);
                tabs.loading.is_empty()
                    && tabs.active_path() == Some(path)
                    && tabs.active_editor().is_some()
            })
        });
        settle(cx, handle);
        let editor = active_editor(cx, tabs);
        assert_eq!(cursor_line(cx, &editor), line);
        editor
    }

    fn scroll_y(cx: &TestAppContext, editor: &Entity<EditorState>) -> gpui_kit::Pixels {
        cx.read_entity(editor, |editor, _| editor.scroll_offset().y)
    }

    /// 利用者がスクロールしたときと同じく、縦の位置を `y` にして描く。
    fn scroll_to_y(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        editor: &Entity<EditorState>,
        y: gpui_kit::Pixels,
    ) {
        cx.update_entity(editor, |editor, cx| {
            editor.set_scroll_offset(point(px(0.), y), cx);
        });
        settle(cx, handle);
    }

    #[gpui_kit::test]
    async fn opening_a_new_file_at_a_line_centers_that_line(cx: &mut TestAppContext) {
        let (_dir, path) = long_file();
        let (handle, tabs) = setup(cx).await;

        let editor = open_at_line(cx, handle, &tabs, &path, 150);

        assert_centered(cx, &editor);
    }

    #[gpui_kit::test]
    async fn going_to_a_line_of_an_open_file_centers_that_line(cx: &mut TestAppContext) {
        let (_dir, path) = long_file();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);

        let editor = open_at_line(cx, handle, &tabs, &path, 150);

        assert_centered(cx, &editor);
    }

    #[gpui_kit::test]
    async fn the_requested_line_of_a_restored_tab_wins_over_its_saved_scroll_position(
        cx: &mut TestAppContext,
    ) {
        let (dir, path) = long_file();
        let front = dir.path().join("front.txt");
        fs::write(&front, "front").unwrap();
        let (handle, tabs) = setup(cx).await;
        let mut wanted = saved(&[&front, &path], Some(&front));
        wanted.tabs[1].view = EditorView {
            cursor: Position::new(250, 0),
            scroll: (0., -4500.),
            ..EditorView::default()
        };
        restore(cx, handle, &tabs, wanted, &[]);
        wait_front_loaded(cx, handle, &tabs);
        assert_eq!(open_paths(cx, &tabs), [front]);

        let editor = open_at_line(cx, handle, &tabs, &path, 150);

        assert_centered(cx, &editor);
    }

    #[gpui_kit::test]
    async fn going_to_a_line_near_the_top_scrolls_to_the_very_top(cx: &mut TestAppContext) {
        let (_dir, path) = long_file();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        let editor = active_editor(cx, &tabs);
        scroll_to_y(cx, handle, &editor, px(-1800.));
        assert!(scroll_y(cx, &editor) < px(0.));

        open_at_line(cx, handle, &tabs, &path, 1);

        assert_eq!(scroll_y(cx, &editor), px(0.));
    }

    /// 部品は末尾より下へもスクロールできるので、最後の行も中央まで寄せられる。
    #[gpui_kit::test]
    async fn going_to_the_last_line_centers_it_too(cx: &mut TestAppContext) {
        let (_dir, path) = long_file();
        let (handle, tabs) = setup(cx).await;

        let editor = open_at_line(cx, handle, &tabs, &path, 299);

        assert_centered(cx, &editor);
    }

    #[gpui_kit::test]
    async fn scrolling_after_opening_at_a_line_is_not_pulled_back_to_the_cursor(
        cx: &mut TestAppContext,
    ) {
        let (_dir, path) = long_file();
        let (handle, tabs) = setup(cx).await;
        let editor = open_at_line(cx, handle, &tabs, &path, 150);
        assert_centered(cx, &editor);

        scroll_to_y(cx, handle, &editor, px(0.));

        assert_eq!(scroll_y(cx, &editor), px(0.));
    }

    // ---- 定義へ移動した跡を戻る・進む ----

    /// 前面のファイルとカーソルの位置。
    fn front(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> (PathBuf, Position) {
        let editor = active_editor(cx, tabs);
        let cursor = cx.read(|cx| editor.read(cx).cursor_position());
        (active_path(cx, tabs).expect("active file"), cursor)
    }

    fn set_cursor(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        editor: &Entity<EditorState>,
        position: Position,
    ) {
        cx.update_window(handle, |_, window, cx| {
            editor.update(cx, |state, cx| {
                state.set_cursor_position(position, window, cx);
            });
        })
        .unwrap();
        settle(cx, handle);
    }

    /// `path` が読み終わって前面に出るまで待ち、寄せる処理まで進める。
    fn wait_front(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        tabs: &Entity<EditorTabs>,
        path: &Path,
    ) {
        wait_until(cx, |cx| {
            cx.read(|cx| {
                let tabs = tabs.read(cx);
                tabs.loading.is_empty()
                    && tabs.active_path() == Some(path)
                    && tabs.active_editor().is_some()
            })
        });
        settle(cx, handle);
    }

    fn jump(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        tabs: &Entity<EditorTabs>,
        path: &Path,
        position: Position,
    ) {
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| {
                let placement = Box::new(move |_: &Rope| position);
                tabs.jump_to(path.to_path_buf(), placement, Tenure::Tentative, window, cx);
            });
        })
        .unwrap();
        wait_front(cx, handle, tabs, path);
    }

    fn go_back(cx: &mut TestAppContext, handle: AnyWindowHandle, tabs: &Entity<EditorTabs>) {
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| tabs.go_back(window, cx));
        })
        .unwrap();
        settle(cx, handle);
    }

    fn go_forward(cx: &mut TestAppContext, handle: AnyWindowHandle, tabs: &Entity<EditorTabs>) {
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| tabs.go_forward(window, cx));
        })
        .unwrap();
        settle(cx, handle);
    }

    fn can_travel(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> (bool, bool) {
        cx.read(|cx| {
            let tabs = tabs.read(cx);
            (tabs.can_go_back(), tabs.can_go_forward())
        })
    }

    const ORIGIN: Position = Position {
        line: 1,
        character: 2,
    };
    const TARGET: Position = Position {
        line: 2,
        character: 1,
    };

    /// `a.txt` の `ORIGIN` から、`b.txt` の `TARGET` に移動した状態を作る。
    async fn jumped(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        Vec<PathBuf>,
        AnyWindowHandle,
        Entity<EditorTabs>,
    ) {
        let (dir, paths) = files(&["a.txt", "b.txt"]);
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &paths[0]);
        let editor = active_editor(cx, &tabs);
        set_cursor(cx, handle, &editor, ORIGIN);
        jump(cx, handle, &tabs, &paths[1], TARGET);
        (dir, paths, handle, tabs)
    }

    #[gpui_kit::test]
    async fn going_back_and_forward_moves_between_the_files_of_a_jump(cx: &mut TestAppContext) {
        let (_dir, paths, handle, tabs) = jumped(cx).await;
        assert_eq!(can_travel(cx, &tabs), (true, false));

        go_back(cx, handle, &tabs);

        assert_eq!(front(cx, &tabs), (paths[0].clone(), ORIGIN));
        assert_eq!(open_paths(cx, &tabs), paths);
        assert_eq!(can_travel(cx, &tabs), (false, true));

        go_forward(cx, handle, &tabs);

        assert_eq!(front(cx, &tabs), (paths[1].clone(), TARGET));
        assert_eq!(can_travel(cx, &tabs), (true, false));
    }

    #[gpui_kit::test]
    async fn a_jump_within_a_file_can_be_retraced_with_each_line_centered(cx: &mut TestAppContext) {
        let (_dir, path) = long_file();
        let (handle, tabs) = setup(cx).await;
        let editor = open_at_line(cx, handle, &tabs, &path, 100);
        let from = Position::new(100, 0);
        // 言語サーバーの側と同じく、移動してから元の位置を知らせる。
        set_cursor(cx, handle, &editor, Position::new(220, 0));
        cx.update(|cx| {
            tabs.update(cx, |tabs, cx| tabs.jumped_within(&editor, from, cx));
        });

        go_back(cx, handle, &tabs);

        assert_eq!(cursor_line(cx, &editor), 100);
        assert_centered(cx, &editor);

        go_forward(cx, handle, &tabs);

        assert_eq!(cursor_line(cx, &editor), 220);
        assert_centered(cx, &editor);
    }

    #[gpui_kit::test]
    async fn closed_editors_are_released(cx: &mut TestAppContext) {
        let (_dir, paths) = files(&["a.txt", "b.txt"]);
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &paths[0]);
        let closed = active_editor(cx, &tabs).downgrade();
        click(cx, handle, close_button(&paths[0]));
        // 部品は、最後にフォーカスのあったエディタを、次のエディタに移るまで持つ。
        open_file(cx, handle, &tabs, &paths[1]);
        let editor = active_editor(cx, &tabs);
        cx.update_window(handle, |_, window, cx| {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        })
        .unwrap();
        render(cx, handle);
        cx.run_until_parked();

        assert!(closed.upgrade().is_none());
    }

    #[gpui_kit::test]
    async fn going_back_reopens_a_closed_file(cx: &mut TestAppContext) {
        let (_dir, paths, handle, tabs) = jumped(cx).await;
        click(cx, handle, close_button(&paths[0]));
        assert_eq!(open_paths(cx, &tabs), [paths[1].clone()]);

        go_back(cx, handle, &tabs);
        wait_front(cx, handle, &tabs, &paths[0]);

        assert_eq!(front(cx, &tabs), (paths[0].clone(), ORIGIN));
    }

    #[gpui_kit::test]
    async fn going_back_while_a_file_is_loading_does_nothing_and_keeps_the_history(
        cx: &mut TestAppContext,
    ) {
        let (dir, paths, handle, tabs) = jumped(cx).await;
        let slow = dir.path().join("c.txt");
        fs::write(&slow, "c").unwrap();

        // 同じ更新の中で続けて呼び、読み終える前に戻ろうとする。
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| {
                tabs.open(slow.clone(), window, cx);
                assert!(tabs.loading.iter().map(|file| &file.path).eq([&slow]));
                tabs.go_back(window, cx);
                assert_eq!(tabs.active_path(), Some(paths[1].as_path()));
                assert!(tabs.can_go_back());
                assert!(!tabs.can_go_forward());
            });
        })
        .unwrap();
        wait_front(cx, handle, &tabs, &slow);

        go_back(cx, handle, &tabs);

        assert_eq!(front(cx, &tabs), (paths[0].clone(), ORIGIN));
    }

    #[gpui_kit::test]
    async fn going_back_after_a_rename_opens_the_new_path(cx: &mut TestAppContext) {
        let (dir, paths, handle, tabs) = jumped(cx).await;
        // タブが閉じていても、履歴のパスが付け替わる。
        click(cx, handle, close_button(&paths[0]));
        let to = dir.path().join("renamed.txt");
        fs::rename(&paths[0], &to).unwrap();
        cx.update(|cx| tabs.update(cx, |tabs, cx| tabs.path_renamed(&paths[0], &to, cx)));

        go_back(cx, handle, &tabs);
        wait_front(cx, handle, &tabs, &to);

        assert_eq!(front(cx, &tabs), (to, ORIGIN));
    }

    #[gpui_kit::test]
    async fn a_removed_file_is_no_longer_a_place_to_go_back_to(cx: &mut TestAppContext) {
        let (_dir, paths, handle, tabs) = jumped(cx).await;
        fs::remove_file(&paths[0]).unwrap();

        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| tabs.path_removed(&paths[0], window, cx));
        })
        .unwrap();

        assert_eq!(can_travel(cx, &tabs), (false, false));
    }

    #[gpui_kit::test]
    async fn a_removed_file_kept_for_its_unsaved_changes_can_be_gone_back_to(
        cx: &mut TestAppContext,
    ) {
        let (_dir, paths) = files(&["a.txt", "b.txt"]);
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &paths[0]);
        type_text(cx, handle, "X");
        let edited = front(cx, &tabs);
        jump(cx, handle, &tabs, &paths[1], TARGET);
        assert_eq!(unsaved(cx, &tabs), 1);
        fs::remove_file(&paths[0]).unwrap();

        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| tabs.path_removed(&paths[0], window, cx));
        })
        .unwrap();
        go_back(cx, handle, &tabs);

        assert_eq!(front(cx, &tabs), edited);
    }

    #[gpui_kit::test]
    async fn without_history_going_back_and_forward_does_nothing(cx: &mut TestAppContext) {
        let (_dir, paths) = files(&["a.txt"]);
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &paths[0]);
        let editor = active_editor(cx, &tabs);
        set_cursor(cx, handle, &editor, ORIGIN);

        go_back(cx, handle, &tabs);
        go_forward(cx, handle, &tabs);

        assert_eq!(front(cx, &tabs), (paths[0].clone(), ORIGIN));
        assert_eq!(can_travel(cx, &tabs), (false, false));
    }

    fn file_type(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> Option<&'static str> {
        cx.read(|cx| Some(tabs.read(cx).active_file_type()?.0))
    }

    fn indent_width(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> usize {
        cx.read(|cx| tabs.read(cx).active_tab_size().unwrap().tab_size)
    }

    fn choose_type(
        cx: &mut TestAppContext,
        tabs: &Entity<EditorTabs>,
        language: Option<&'static str>,
    ) {
        cx.update(|cx| tabs.update(cx, |tabs, cx| tabs.set_file_type(language, cx)));
    }

    #[gpui_kit::test]
    async fn a_chosen_file_type_changes_the_open_file_and_is_remembered(cx: &mut TestAppContext) {
        let (dir, paths) = files(&["a.txt", "b.txt"]);
        let (handle, tabs) = setup(cx).await;
        cx.update(|cx| FileTypeStore::init_with_file(None, cx));
        open_file(cx, handle, &tabs, &paths[0]);
        assert_eq!(file_type(cx, &tabs), Some("text"));
        assert_eq!(indent_width(cx, &tabs), 2);

        choose_type(cx, &tabs, Some("rust"));
        assert_eq!(file_type(cx, &tabs), Some("rust"));
        assert_eq!(indent_width(cx, &tabs), 4);
        // 部品の側も、新しい種類の字下げになっている。
        let editor = cx.read(|cx| tabs.read(cx).active_editor().cloned().unwrap());
        assert_eq!(cx.read(|cx| editor.read(cx).indent_tab_size().tab_size), 4);
        // コメントの記号も、選んだ種類のもの。
        cx.update_window(handle, |_, window, cx| {
            let focus = gpui_kit::Focusable::focus_handle(editor.read(cx), cx);
            window.focus(&focus, cx);
            window.dispatch_action(Box::new(super::ToggleLineComment), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(active(cx, &tabs).unwrap().1.starts_with("// "));

        // ほかのファイルは変わらず、開き直しても、移しても、選んだ種類のまま。
        open_file(cx, handle, &tabs, &paths[1]);
        assert_eq!(file_type(cx, &tabs), Some("text"));
        let moved = dir.path().join("moved.log");
        cx.update(|cx| tabs.update(cx, |tabs, cx| tabs.path_renamed(&paths[0], &moved, cx)));
        cx.update(|cx| {
            assert_eq!(file_types::language_of(None, &moved, cx), "rust");
            assert_eq!(file_types::language_of(None, &paths[0], cx), "text");
        });
        fs::rename(&paths[0], &moved).unwrap();
        let reopened = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                    cx.new(EditorTabs::new)
                })
            })
            .await
            .unwrap();
        open_file(cx, reopened.0, &reopened.1, &moved);
        assert_eq!(file_type(cx, &reopened.1), Some("rust"));

        choose_type(cx, &reopened.1, None);
        assert_eq!(file_type(cx, &reopened.1), Some("text"));
        cx.update(|cx| assert_eq!(file_types::language_of(None, &moved, cx), "text"));
    }

    #[gpui_kit::test]
    async fn the_chosen_type_of_a_removed_file_is_forgotten(cx: &mut TestAppContext) {
        let (dir, paths) = files(&["a.txt"]);
        let (handle, tabs) = setup(cx).await;
        cx.update(|cx| FileTypeStore::init_with_file(None, cx));
        open_file(cx, handle, &tabs, &paths[0]);
        choose_type(cx, &tabs, Some("json"));

        fs::remove_file(&paths[0]).unwrap();
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| tabs.path_removed(dir.path(), window, cx));
        })
        .unwrap();

        cx.update(|cx| assert_eq!(file_types::language_of(None, &paths[0], cx), "text"));
    }

    // ---- 外部ファイル（読み取り専用） ----

    const LINES: &str = "const a = 1\nconst b = 2\n";

    /// 置き場所の中の `note.ts` と、ふつうの `note.ts`。
    async fn external_and_ordinary(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        PathBuf,
        PathBuf,
        AnyWindowHandle,
        Entity<EditorTabs>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let external = data.join("external-files/hash/files/note.ts");
        let ordinary = dir.path().join("note.ts");
        fs::create_dir_all(external.parent().unwrap()).unwrap();
        fs::write(&external, LINES).unwrap();
        fs::write(&ordinary, LINES).unwrap();
        let (handle, tabs) = setup(cx).await;
        cx.update(|cx| crate::app_data::init(Some(data), cx));
        (dir, external, ordinary, handle, tabs)
    }

    /// エディタに行う操作。
    type Edit = Box<dyn Fn(&mut Window, &mut App)>;

    /// 利用者の行う編集。2 行目の先頭の語を選んでから行う。
    fn user_edits() -> Vec<(&'static str, Edit)> {
        use gpui_kit::component::input::{Backspace, Cut, Enter, Paste};

        fn act(action: impl gpui_kit::Action + Clone) -> Edit {
            Box::new(move |window, cx| window.dispatch_action(Box::new(action.clone()), cx))
        }
        vec![
            ("文字入力", Box::new(|window, cx| window.input("x", cx))),
            (
                "改行",
                act(Enter {
                    secondary: false,
                    shift: false,
                }),
            ),
            ("後ろを消す", act(Backspace)),
            ("切り取り", act(Cut)),
            ("貼り付け", act(Paste)),
            ("行の複製", act(super::DuplicateLine)),
            ("行の削除", act(super::DeleteLine)),
            ("行を上へ", act(super::commands::MoveLineUp)),
            ("行を下へ", act(super::commands::MoveLineDown)),
            ("行の結合", act(super::commands::JoinLines)),
            ("下に行を足す", act(super::commands::StartNewLine)),
            ("上に行を足す", act(super::commands::StartNewLineBefore)),
            ("大文字と小文字", act(super::commands::ToggleCase)),
            ("行のコメント", act(super::commands::ToggleLineComment)),
            ("範囲のコメント", act(super::commands::ToggleBlockComment)),
            ("文の補完", act(super::CompleteStatement)),
        ]
    }

    /// 前面のエディタで `edit` を行い、その後の中身を返す。
    fn edited(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        tabs: &Entity<EditorTabs>,
        edit: &dyn Fn(&mut Window, &mut App),
    ) -> String {
        let editor = active_editor(cx, tabs);
        cx.update_window(handle, |_, window, cx| {
            editor.update(cx, |state, cx| {
                state.focus(window, cx);
                state.set_selected_range(12..17, cx);
            });
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("pasted".into()));
            window.render_frame(cx);
            edit(window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.read(|cx| editor.read(cx).value().to_string())
    }

    #[gpui_kit::test]
    async fn an_external_file_is_not_changed_by_any_edit(cx: &mut TestAppContext) {
        let (_dir, external, ordinary, handle, tabs) = external_and_ordinary(cx).await;

        // 同じ操作は、ふつうのファイルでは中身を変える。
        open_file(cx, handle, &tabs, &ordinary);
        assert!(!has(cx, handle, "readonly-file-banner"));
        for (name, edit) in user_edits() {
            let editor = active_editor(cx, &tabs);
            cx.update_window(handle, |_, window, cx| {
                editor.update(cx, |state, cx| state.set_value(LINES, window, cx));
            })
            .unwrap();
            assert_ne!(edited(cx, handle, &tabs, &edit), LINES, "{name}");
        }

        open_file(cx, handle, &tabs, &external);
        assert!(has(cx, handle, "readonly-file-banner"));
        for (name, edit) in user_edits() {
            assert_eq!(edited(cx, handle, &tabs, &edit), LINES, "{name}");
        }
        press(cx, handle, SAVE_KEY);
        advance(cx, AUTO_SAVE_DELAY * 2);
        cx.update(|cx| tabs.read(cx).flush_now(cx));
        assert_eq!(fs::read_to_string(&external).unwrap(), LINES);
    }

    #[gpui_kit::test]
    async fn saving_an_external_file_does_not_write_over_the_disk(cx: &mut TestAppContext) {
        let (_dir, external, _ordinary, handle, tabs) = external_and_ordinary(cx).await;
        open_file(cx, handle, &tabs, &external);
        // 読み直しを知らせる前なので、エディタは前の中身のまま。
        fs::write(&external, "replaced\n").unwrap();

        press(cx, handle, SAVE_KEY);
        cx.update(|cx| tabs.read(cx).flush_now(cx));

        assert_eq!(fs::read_to_string(&external).unwrap(), "replaced\n");
    }

    #[gpui_kit::test]
    async fn a_replaced_external_file_is_reloaded_as_saved_and_cannot_be_undone(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::component::input::Undo;

        let (_dir, external, _ordinary, handle, tabs) = external_and_ordinary(cx).await;
        open_file(cx, handle, &tabs, &external);

        fs::write(&external, "const a = 100\n").unwrap();
        files_changed(cx, handle, &tabs, &external);

        wait_until(cx, |cx| active(cx, &tabs).unwrap().1 == "const a = 100\n");
        assert_eq!(unsaved(cx, &tabs), 0);
        let undo: &dyn Fn(&mut Window, &mut App) =
            &|window, cx| window.dispatch_action(Box::new(Undo), cx);
        assert_eq!(edited(cx, handle, &tabs, undo), "const a = 100\n");
        assert_eq!(unsaved(cx, &tabs), 0);
        assert!(has(cx, handle, "readonly-file-banner"));
    }
}
