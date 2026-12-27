//! どこでも検索と、最近のファイル。画面の上に重ねて出し、選んだものを `Workbench` に知らせる。

mod commands;
mod matcher;
pub mod project_files;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::input::{Escape, Position};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ActiveTheme as _, Icon, IndexPath, h_flex};
use gpui_kit::{
    Action, AppContext as _, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, px, rems,
};

use crate::editor_tabs::parse_position;
use crate::exclusions::ExcludedDirs;
use crate::file_ops::display_name;
use crate::file_tree::file_icon::file_icon;
use crate::git::Repository;
use crate::localization::{self, tr};
use crate::lsp::{LanguageServers, SymbolLocation};

/// 出すファイルの数の上限。
const MAX_FILES: usize = 50;

/// 打つのが止まってから、言語サーバーにシンボルを尋ねるまでの時間。
const SYMBOL_DELAY: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// 最近のファイルだけ。
    Recent,
    /// ファイル・シンボル・操作。
    Everywhere,
}

/// 検索するもの。
pub struct Sources {
    pub root: PathBuf,
    /// ファイルを探さないディレクトリ。
    pub excluded: Task<ExcludedDirs>,
    /// 最近のファイル。新しい順。
    pub recent: Vec<PathBuf>,
    pub repository: Option<Repository>,
    pub servers: Option<Entity<LanguageServers>>,
    /// 操作のキーを調べるのに使う、エディタのフォーカス。
    pub editor: Option<FocusHandle>,
}

pub enum QuickSearchEvent {
    /// ファイルを開く。位置を打っていれば、そこに移る。
    OpenFile(PathBuf, Option<Position>),
    OpenSymbol(SymbolLocation),
    Run(Box<dyn Action>),
    Dismiss,
}

impl EventEmitter<QuickSearchEvent> for QuickSearch {}

enum Hit {
    File(PathBuf),
    Symbol(SymbolLocation),
    /// `commands` の番号。
    Command(usize),
}

pub struct QuickSearch {
    scope: Scope,
    sources: Sources,
    commands: Vec<(&'static str, Box<dyn Action>)>,
    /// `root` からのパス。読み終えるまでは空。
    files: Arc<Vec<String>>,
    state: Entity<CommandState>,
    query: String,
    files_found: Vec<Hit>,
    symbols_found: Vec<Hit>,
    commands_found: Vec<Hit>,
    /// ファイルを探している。終わるまで `files_found` は前の検索の結果。
    searching: Option<Task<()>>,
    asking_symbols: Option<Task<()>>,
    /// 探し終えたら、先頭のものを開く（結果が出る前に Enter を押した）。
    confirm_when_found: bool,
    _listing: Task<()>,
}

impl QuickSearch {
    pub fn new(
        scope: Scope,
        mut sources: Sources,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        sources.recent.retain(|path| path.is_file());
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.update(cx, |state, cx| state.focus(window, cx));
        let listing = if scope == Scope::Everywhere {
            let root = sources.root.clone();
            let repository = sources.repository.clone();
            let excluded =
                std::mem::replace(&mut sources.excluded, Task::ready(ExcludedDirs::default()));
            cx.spawn_in(window, async move |this, cx| {
                let excluded = excluded.await;
                let files = cx
                    .background_spawn(async move {
                        project_files::list(&root, repository.as_ref(), &excluded)
                    })
                    .await;
                this.update_in(cx, |this, window, cx| {
                    this.files = Arc::new(files);
                    if !this.query.is_empty() {
                        this.search_files(window, cx);
                    }
                })
                .ok();
            })
        } else {
            Task::ready(())
        };
        // 並びは変わらないので、見つけた操作の番号はそのまま使える。
        cx.observe_global::<localization::Shown>(|this, cx| {
            this.commands = commands::commands();
            cx.notify();
        })
        .detach();
        let mut this = Self {
            scope,
            sources,
            commands: commands::commands(),
            files: Arc::default(),
            state,
            query: String::new(),
            files_found: Vec::new(),
            symbols_found: Vec::new(),
            commands_found: Vec::new(),
            searching: None,
            asking_symbols: None,
            confirm_when_found: false,
            _listing: listing,
        };
        this.files_found = this.recent_files();
        this
    }

    fn recent_files(&self) -> Vec<Hit> {
        self.sources.recent.iter().cloned().map(Hit::File).collect()
    }

    fn query_changed(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        query.trim().clone_into(&mut self.query);
        self.confirm_when_found = false;
        self.asking_symbols = None;
        self.symbols_found.clear();
        self.commands_found.clear();
        if self.query.is_empty() {
            self.searching = None;
            self.files_found = self.recent_files();
            cx.notify();
            return;
        }
        if self.scope == Scope::Everywhere {
            let query = self.query.to_lowercase();
            self.commands_found = self
                .commands
                .iter()
                .enumerate()
                .filter(|(_, (name, _))| name.to_lowercase().contains(&query))
                .map(|(ix, _)| Hit::Command(ix))
                .collect();
            self.ask_symbols(window, cx);
        }
        self.search_files(window, cx);
        cx.notify();
    }

    /// 打った文字のうち、名前の部分と、`:行` か `:行:列` の位置。
    fn target(&self) -> (&str, Option<Position>) {
        match self.query.split_once(':') {
            Some((name, position)) => (name, parse_position(position)),
            None => (&self.query, None),
        }
    }

    fn search_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.target().0.to_owned();
        let root = self.sources.root.clone();
        let recent = (self.scope == Scope::Recent).then(|| self.sources.recent.clone());
        let files = self.files.clone();
        self.searching = Some(cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    if let Some(recent) = recent {
                        let paths: Vec<_> = recent.iter().map(|path| shown(path, &root)).collect();
                        return matcher::rank(&query, paths.iter().map(String::as_str))
                            .into_iter()
                            .map(|ix| Hit::File(recent[ix].clone()))
                            .collect();
                    }
                    matcher::rank(&query, files.iter().map(String::as_str))
                        .into_iter()
                        .map(|ix| root.join(&files[ix]))
                        // Git の一覧には、消したばかりのファイルやサブモジュールも入っている。
                        .filter(|path| path.is_file())
                        .take(MAX_FILES)
                        .map(Hit::File)
                        .collect::<Vec<_>>()
                })
                .await;
            this.update_in(cx, |this, _, cx| {
                this.searching = None;
                this.files_found = found;
                if std::mem::take(&mut this.confirm_when_found) {
                    this.confirm(IndexPath::default(), cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn ask_symbols(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(servers) = self.sources.servers.clone() else {
            return;
        };
        let query = self.query.clone();
        self.asking_symbols = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SYMBOL_DELAY).await;
            let found = servers
                .update(cx, |servers, cx| servers.find_symbols(&query, cx))
                .await;
            this.update(cx, |this, cx| {
                this.symbols_found = found.into_iter().map(Hit::Symbol).collect();
                cx.notify();
            })
            .ok();
        }));
    }

    /// 結果のある組の、見出しと中身。画面の並びと同じ順。
    fn groups(&self) -> impl Iterator<Item = (&'static str, &Vec<Hit>)> {
        let files = if self.query.is_empty() || self.scope == Scope::Recent {
            tr!("最近のファイル", "Recent files", "최근 파일")
        } else {
            tr!("ファイル", "Files", "파일")
        };
        [
            (files, &self.files_found),
            (tr!("シンボル", "Symbols", "기호"), &self.symbols_found),
            (tr!("操作", "Actions", "작업"), &self.commands_found),
        ]
        .into_iter()
        .filter(|(_, hits)| !hits.is_empty())
    }

    fn confirm(&mut self, index: IndexPath, cx: &mut Context<Self>) {
        // 前の検索の結果を開かない。
        if self.searching.is_some() {
            self.confirm_when_found = true;
            return;
        }
        let Some(hit) = self
            .groups()
            .nth(index.section)
            .and_then(|(_, hits)| hits.get(index.row))
        else {
            return;
        };
        let event = match hit {
            Hit::File(path) => QuickSearchEvent::OpenFile(path.clone(), self.target().1),
            Hit::Symbol(symbol) => QuickSearchEvent::OpenSymbol(symbol.clone()),
            Hit::Command(ix) => QuickSearchEvent::Run(self.commands[*ix].1.boxed_clone()),
        };
        cx.emit(event);
    }

    fn item(&self, hit: &Hit, window: &Window) -> CommandItem {
        let root = &self.sources.root;
        let (icon, name, detail, key) = match hit {
            Hit::File(path) => {
                let name = display_name(path);
                let icon = file_icon(&name);
                (Some(icon), name, shown_dir(path, root), None)
            }
            Hit::Symbol(symbol) => (None, symbol.name.clone(), shown(&symbol.path, root), None),
            Hit::Command(ix) => {
                let (name, action) = &self.commands[*ix];
                let key = self.sources.editor.as_ref().and_then(|editor| {
                    window.highest_precedence_binding_for_action_in(action.as_ref(), editor)
                });
                (None, (*name).to_owned(), String::new(), key)
            }
        };
        let (name, detail) = (SharedString::from(name), SharedString::from(detail));
        CommandItem::new().label(name.clone()).child(move |_, cx| {
            h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .when_some(icon, |this, icon| {
                    this.child(
                        Icon::new(icon)
                            .size_4()
                            .flex_none()
                            .text_color(cx.theme().muted_foreground),
                    )
                })
                .child(div().flex_none().child(name.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(detail.clone()),
                )
                .children(key.iter().flat_map(|key| {
                    // 続けて押すキーは、すべて並べる。
                    key.keystrokes()
                        .iter()
                        .map(|stroke| Kbd::new(stroke.inner().clone()))
                }))
        })
    }
}

/// `root` からのパス。外のファイルなら、そのまま。
fn shown(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn shown_dir(path: &Path, root: &Path) -> String {
    path.parent()
        .map_or_else(String::new, |dir| shown(dir, root))
}

impl Render for QuickSearch {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let groups: Vec<_> = self
            .groups()
            .map(|(heading, hits)| {
                CommandGroup::new()
                    .label(heading)
                    .items(hits.iter().map(|hit| self.item(hit, window)))
            })
            .collect();
        let placeholder = match self.scope {
            Scope::Recent => tr!("最近のファイル", "Recent files", "최근 파일"),
            Scope::Everywhere => tr!(
                "ファイル・シンボル・操作を検索",
                "Search files, symbols, and actions",
                "파일, 기호, 작업 검색"
            ),
        };
        let empty = if self.query.is_empty() {
            tr!(
                "最近開いたファイルはありません",
                "No recently opened files",
                "최근에 연 파일이 없습니다"
            )
        } else {
            tr!("見つかりません", "Nothing found", "찾을 수 없습니다")
        };
        let this = cx.entity().downgrade();
        let mut command = Command::new(&self.state)
            .filterable(false)
            .placeholder(placeholder)
            .bordered(false)
            .max_h(rems(24.))
            .empty(move |_, _, cx| {
                div()
                    .py_6()
                    .text_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(empty)
            })
            .on_query({
                let this = this.clone();
                move |query, window, cx| {
                    this.update(cx, |this, cx| this.query_changed(query, window, cx))
                        .ok();
                }
            })
            .on_confirm(move |index, _, cx| {
                this.update(cx, |this, cx| this.confirm(index, cx)).ok();
            });
        for group in groups {
            command = command.group(group);
        }
        // 下の画面に、クリックもスクロールも届かないようにする。
        div()
            .id("quick-search-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .child(
                div()
                    .id("quick-search")
                    .absolute()
                    .top(px(80.))
                    .left_0()
                    .right_0()
                    .mx_auto()
                    .w(px(640.))
                    .max_w_full()
                    .bg(cx.theme().popover)
                    .text_color(cx.theme().popover_foreground)
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius_lg)
                    .shadow_lg()
                    .overflow_hidden()
                    // 部品は、打った文字があると 1 度目の Esc で消すだけにする。
                    .capture_action(cx.listener(|_, _: &Escape, _, cx| {
                        cx.stop_propagation();
                        cx.emit(QuickSearchEvent::Dismiss);
                    }))
                    .on_mouse_down_out(cx.listener(|_, _, _, cx| {
                        cx.emit(QuickSearchEvent::Dismiss);
                    }))
                    .child(command),
            )
    }
}
