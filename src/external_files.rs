//! 外部ファイルのツールウィンドウ。プロジェクトで使うが、リポジトリに入れないファイル（取得した
//! GraphQL のスキーマなど）を、アプリのデータディレクトリに置く。
//!
//! 置くのは、利用者が選んだファイルの写しと、確かめて取得したスキーマ（`graphql_schemas`）
//! だけ。中身は言語サーバーに読ませるが、実行はしないので、制限モードでも使える。

mod storage;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, ElementId, EventEmitter,
    ExternalPaths, FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, PathPromptOptions, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, UniformListScrollHandle, Window, actions,
    div, px, uniform_list,
};

use crate::file_ops::display_name;
use crate::file_tree::file_icon::file_icon;
use crate::file_tree::menu::reveal_label;
use crate::grouped_rows::ROW_HEIGHT;
use crate::image_view::file_size;
use crate::localization::{tr, tr_format};
use crate::notifications::Notice;
use crate::selected_row::highlight;
use crate::windows::choose_paths;
use crate::{app_data, shutdown};
pub use storage::{ExternalFile, MAX_BYTES};
use storage::{ImportError, Imported, Storage};

actions!(
    external_files,
    [SelectPrevious, SelectNext, OpenSelected, DeleteSelected]
);

pub const CONTEXT: &str = "ExternalFiles";

/// データディレクトリの中の、すべてのプロジェクトの外部ファイルを置くディレクトリ。
const DIR: &str = "external-files";

/// 1 つの知らせに並べる、取り込めなかったファイルの数の上限。
const MAX_REPORTED: usize = 5;

/// `path` が外部ファイルか。どのプロジェクトのものでも、エディタでは書き換えない。
pub fn contains(path: &Path, cx: &App) -> bool {
    app_data::file(DIR, cx).is_some_and(|dir| {
        // 正規化したパスで開かれることもある。
        path.starts_with(&dir) || dir.canonicalize().is_ok_and(|dir| path.starts_with(dir))
    })
}

pub enum ExternalFilesEvent {
    /// 一覧を読み直した。
    Listed,
    /// ファイルを置いたか、置き換えた。
    Written(Vec<PathBuf>),
    Removed(PathBuf),
    /// ファイルを開く。`focus` なら、フォーカスもエディタに移す。
    Open {
        path: PathBuf,
        focus: bool,
    },
}

impl EventEmitter<ExternalFilesEvent> for ExternalFiles {}
impl EventEmitter<Notice> for ExternalFiles {}

pub struct ExternalFiles {
    /// データディレクトリがなければ `None`。
    storage: Option<Arc<Storage>>,
    /// 読み終えるまでは `None`。読み直している間は、前のものを出しておく。
    files: Option<Result<Vec<ExternalFile>, SharedString>>,
    /// 選んでいるファイルの名前。
    selected: Option<String>,
    listing: Option<Task<()>>,
    focus_handle: FocusHandle,
    scroll_handle: UniformListScrollHandle,
}

impl ExternalFiles {
    pub fn new(root: &Path, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            storage: app_data::file(DIR, cx).map(|base| Arc::new(Storage::new(base, root))),
            files: None,
            selected: None,
            listing: None,
            focus_handle: cx.focus_handle(),
            scroll_handle: UniformListScrollHandle::default(),
        };
        this.list(cx);
        this
    }

    /// GraphQL のスキーマとして、言語サーバーに渡すファイル。
    pub fn schemas(&self) -> Vec<PathBuf> {
        let schemas = self.files().iter().filter(|file| file.is_schema);
        schemas.map(|file| file.path.clone()).collect()
    }

    fn files(&self) -> &[ExternalFile] {
        match &self.files {
            Some(Ok(files)) => files,
            Some(Err(_)) | None => &[],
        }
    }

    /// 一覧を読み直す。
    fn list(&mut self, cx: &mut Context<Self>) {
        let Some(storage) = self.storage.clone() else {
            return;
        };
        let listed = cx.background_spawn(async move { storage.list() });
        self.listing = Some(cx.spawn(async move |this, cx| {
            let files = listed.await.map_err(|error| error.to_string().into());
            this.update(cx, |this, cx| {
                this.files = Some(files);
                cx.emit(ExternalFilesEvent::Listed);
                cx.notify();
            })
            .ok();
        }));
    }

    /// 取り込むファイルを、利用者に選ばせる。
    pub fn choose(window: &mut Window, cx: &mut Context<Self>) {
        let selection = choose_paths(
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some(tr!("追加", "Add", "추가").into()),
            },
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(selection) = selection.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| match selection {
                Ok(Some(paths)) => this.import(paths, false, window, cx),
                Ok(None) => {}
                Err(error) => cx.emit(Notice::error(error.to_string()).title(tr!(
                    "ファイルを選べません",
                    "Couldn't choose files",
                    "파일을 선택할 수 없습니다"
                ))),
            })
            .ok();
        })
        .detach();
    }

    /// `sources` の写しを置く。同じ名前のファイルがあれば、`overwrite` でない限り確かめる。
    fn import(
        &mut self,
        sources: Vec<PathBuf>,
        overwrite: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(storage) = self.storage.clone() else {
            return;
        };
        let writing = shutdown::of(cx).hold();
        let imported = cx.background_spawn(async move {
            let _writing = writing;
            sources
                .into_iter()
                .map(|source| {
                    let result = storage.import(&source, overwrite);
                    (source, result)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let results = imported.await;
            this.update_in(cx, |this, window, cx| this.imported(results, window, cx))
                .ok();
        })
        .detach();
    }

    fn imported(
        &mut self,
        results: Vec<(PathBuf, Result<Imported, ImportError>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (mut written, mut existing) = (Vec::new(), Vec::new());
        let (mut broken, mut failed) = (Vec::new(), Vec::new());
        for (source, result) in results {
            let name = display_name(&source);
            match result {
                Ok(imported) => {
                    if imported.is_broken_json {
                        broken.push(name);
                    }
                    written.push(imported.path);
                }
                Err(ImportError::Exists) => existing.push(source),
                Err(error) => {
                    let reason = error.message();
                    failed.push(tr_format!(
                        "{name}：{reason}",
                        "{name}: {reason}",
                        "{name}: {reason}"
                    ));
                }
            }
        }
        if let Some(path) = written.last() {
            self.selected = Some(display_name(path));
            cx.emit(ExternalFilesEvent::Written(written));
            self.list(cx);
        }
        if !broken.is_empty() {
            cx.emit(Notice::warning(lines(&broken)).title(tr!(
                "追加しましたが、JSON として読めません",
                "Added, but not valid JSON",
                "추가했지만 JSON으로 읽을 수 없습니다"
            )));
        }
        if !failed.is_empty() {
            cx.emit(Notice::error(lines(&failed)).title(tr!(
                "外部ファイルを追加できません",
                "Couldn't add external files",
                "외부 파일을 추가할 수 없습니다"
            )));
        }
        if !existing.is_empty() {
            Self::confirm_overwrite(existing, window, cx);
        }
    }

    fn confirm_overwrite(sources: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let title = if let [source] = &sources[..] {
                let name = display_name(source);
                tr_format!(
                    "「{name}」を置き換えますか？",
                    "Replace “{name}”?",
                    "‘{name}’을(를) 바꾸시겠습니까?"
                )
            } else {
                let count = sources.len();
                tr_format!(
                    "{count} 個のファイルを置き換えますか？",
                    "Replace {count} files?",
                    "파일 {count}개를 바꾸시겠습니까?"
                )
            };
            let (this, sources) = (this.clone(), sources.clone());
            alert
                .title(title)
                .description(tr!(
                    "同じ名前の外部ファイルがすでにあります。置き換えると、今の中身には戻せません。",
                    "External files with the same name already exist. Their current contents \
                     can't be restored after replacing.",
                    "같은 이름의 외부 파일이 이미 있습니다. 바꾸면 현재 내용으로 되돌릴 수 없습니다."
                ))
                .confirm()
                .ok_text(tr!("置き換える", "Replace", "바꾸기"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(tr!("キャンセル", "Cancel", "취소"))
                .on_ok(move |_, window, cx| {
                    let sources = sources.clone();
                    this.update(cx, |this, cx| this.import(sources, true, window, cx))
                        .ok();
                    true
                })
        });
    }

    fn confirm_delete(name: String, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, target) = (this.clone(), name.clone());
            alert
                .title(tr_format!(
                    "「{name}」を削除しますか？",
                    "Delete “{name}”?",
                    "‘{name}’을(를) 삭제하시겠습니까?"
                ))
                .description(tr!(
                    "ゴミ箱に移さずに消すので、元に戻せません。追加や取得の元には影響しません。",
                    "It isn't moved to the Trash and can't be restored. The original it was \
                     added or fetched from isn't affected.",
                    "휴지통으로 이동하지 않고 삭제하므로 복원할 수 없습니다. 추가하거나 가져온 \
                     원본에는 영향을 주지 않습니다."
                ))
                .confirm()
                .ok_text(tr!("削除", "Delete", "삭제"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(tr!("キャンセル", "Cancel", "취소"))
                .on_ok(move |_, _, cx| {
                    let target = target.clone();
                    this.update(cx, |this, cx| this.delete(target, cx)).ok();
                    true
                })
        });
    }

    fn delete(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(storage) = self.storage.clone() else {
            return;
        };
        let Some(path) = self.file(&name).map(|file| file.path.clone()) else {
            return;
        };
        let writing = shutdown::of(cx).hold();
        let removed = cx.background_spawn({
            let name = name.clone();
            async move {
                let _writing = writing;
                storage.remove(&name)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = removed.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => cx.emit(ExternalFilesEvent::Removed(path)),
                    Err(error) => {
                        cx.emit(Notice::error(error.to_string()).title(tr_format!(
                            "{name} を削除できません",
                            "Couldn't delete {name}",
                            "{name}을(를) 삭제할 수 없습니다"
                        )));
                    }
                }
                this.list(cx);
            })
            .ok();
        })
        .detach();
    }

    /// 取得した `contents` を、`name` のファイルとして置く。あれば置き換える。
    ///
    /// 利用者が取得を確かめたものだけに使う。
    pub fn save(
        &mut self,
        name: String,
        contents: Vec<u8>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let Some(storage) = self.storage.clone() else {
            return Task::ready(Err(tr!(
                "アプリのデータを置くディレクトリがありません",
                "There is no directory for the app's data",
                "앱 데이터를 저장할 디렉터리가 없습니다"
            )
            .to_owned()));
        };
        let writing = shutdown::of(cx).hold();
        let saved = cx.background_spawn(async move {
            let _writing = writing;
            storage.save(&name, &contents)
        });
        cx.spawn(async move |this, cx| {
            let saved = saved.await.map_err(|error| error.message())?;
            this.update(cx, |this, cx| {
                cx.emit(ExternalFilesEvent::Written(vec![saved.path]));
                this.list(cx);
            })
            .ok();
            Ok(())
        })
    }

    pub fn file(&self, name: &str) -> Option<&ExternalFile> {
        self.files().iter().find(|file| file.name == name)
    }

    fn selected_row(&self) -> Option<usize> {
        let selected = self.selected.as_deref()?;
        self.files().iter().position(|file| file.name == selected)
    }

    fn select(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(file) = self.files().get(row) else {
            return;
        };
        self.selected = Some(file.name.clone());
        self.scroll_handle
            .scroll_to_item(row, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        let row = self.selected_row().map_or(0, |row| row.saturating_sub(1));
        self.select(row, cx);
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.files().len().saturating_sub(1);
        let row = self.selected_row().map_or(0, |row| (row + 1).min(last));
        self.select(row, cx);
    }

    fn open_selected(&mut self, _: &OpenSelected, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.selected_row() {
            let path = self.files()[row].path.clone();
            cx.emit(ExternalFilesEvent::Open { path, focus: true });
        }
    }

    fn delete_selected(&mut self, _: &DeleteSelected, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.selected_row() {
            Self::confirm_delete(self.files()[row].name.clone(), window, cx);
        }
    }

    fn render_rows(
        &self,
        range: Range<usize>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let focused = self.focus_handle.is_focused(window);
        range
            .filter_map(|row| Some((row, self.files().get(row)?.clone())))
            .map(|(row, file)| self.render_file(row, file, focused, cx))
            .collect()
    }

    fn render_file(
        &self,
        row: usize,
        file: ExternalFile,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.selected.as_ref() == Some(&file.name);
        let muted = cx.theme().muted_foreground;
        let size = file_size(file.bytes);
        let kind = file
            .is_schema
            .then(|| tr!("GraphQL スキーマ", "GraphQL schema", "GraphQL 스키마"));
        let label = [Some(file.name.as_str()), kind, Some(size.as_str())]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(tr!("、", ", ", ", "));
        let ExternalFile { name, path, .. } = file;
        let item = ListItem::new(ElementId::Name(format!("external-file:{name}").into()))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .px_2()
            .rounded_none()
            .text_sm()
            .role(Role::ListItem)
            .accessibility_label(label)
            .aria_selected(selected)
            .child(
                h_flex()
                    .size_full()
                    .gap_2()
                    .child(Icon::new(file_icon(&name)).small().text_color(muted))
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    // 幅の狭いペインで名前が切れないよう、読み上げより短くする。
                    .children(kind.map(|_| {
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(tr!("スキーマ", "Schema", "스키마"))
                    }))
                    .child(div().flex_none().text_xs().text_color(muted).child(size)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.focus_handle.focus(window, cx);
                    this.select(row, cx);
                }),
            )
            .on_click(cx.listener({
                let path = path.clone();
                move |this, event: &gpui_kit::ClickEvent, window, cx| {
                    this.focus_handle.focus(window, cx);
                    this.select(row, cx);
                    cx.emit(ExternalFilesEvent::Open {
                        path: path.clone(),
                        focus: event.click_count() > 1,
                    });
                }
            }));
        let item = if selected {
            highlight(item, focused, cx)
        } else {
            item
        };
        let this = cx.entity();
        item.context_menu(move |menu, _, _| {
            let (opened, copied, revealed) = (path.clone(), path.clone(), path.clone());
            let (this, deleter, name) = (this.clone(), this.clone(), name.clone());
            menu.item(
                PopupMenuItem::new(tr!("開く", "Open", "열기")).on_click(move |_, _, cx| {
                    let path = opened.clone();
                    this.update(cx, |_, cx| {
                        cx.emit(ExternalFilesEvent::Open { path, focus: true });
                    });
                }),
            )
            .separator()
            .item(
                PopupMenuItem::new(tr!("パスをコピー", "Copy path", "경로 복사")).on_click(
                    move |_, _, cx| {
                        let path = copied.display().to_string();
                        cx.write_to_clipboard(ClipboardItem::new_string(path));
                    },
                ),
            )
            .item(
                PopupMenuItem::new(reveal_label())
                    .on_click(move |_, _, cx| cx.reveal_path(&revealed)),
            )
            .separator()
            .item(
                PopupMenuItem::new(tr!("削除…", "Delete…", "삭제…"))
                    .danger()
                    .on_click(move |_, window, cx| {
                        let name = name.clone();
                        deleter.update(cx, |_, cx| Self::confirm_delete(name, window, cx));
                    }),
            )
        })
        .into_any_element()
    }

    /// 一覧の代わりに出す文と、ファイルを足すボタン。
    fn render_empty(&self, cx: &Context<Self>) -> AnyElement {
        let text: SharedString = match (&self.storage, &self.files) {
            (None, _) => tr!(
                "アプリのデータの置き場所が分からないため、使えません",
                "Unavailable because the app's data directory can't be determined",
                "앱 데이터 디렉터리를 알 수 없어 사용할 수 없습니다"
            )
            .into(),
            (_, None) => return div().into_any_element(),
            (_, Some(Err(error))) => tr_format!(
                "外部ファイルを読めません：{error}",
                "Couldn't read external files: {error}",
                "외부 파일을 읽을 수 없습니다: {error}"
            )
            .into(),
            (_, Some(Ok(_))) => tr!(
                "GraphQL のスキーマなど、リポジトリに入れないファイルを置けます",
                "Keep files here that don't belong in the repository, such as GraphQL schemas",
                "GraphQL 스키마 등 저장소에 넣지 않는 파일을 둘 수 있습니다"
            )
            .into(),
        };
        let can_add = matches!(self.files, Some(Ok(_)));
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p_4()
            .child(
                div()
                    .id("external-files-message")
                    .role(Role::Status)
                    .aria_label(text.clone())
                    .text_sm()
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(text),
            )
            .children(can_add.then(|| {
                Button::new("choose-external-files")
                    .small()
                    .icon(IconName::Plus)
                    .label(tr!("ファイルを追加…", "Add files…", "파일 추가…"))
                    .on_click(cx.listener(|_, _, window, cx| Self::choose(window, cx)))
            }))
            .into_any_element()
    }
}

/// 1 行に 1 つずつ。多ければ、始めの [`MAX_REPORTED`] 個だけ。
fn lines(items: &[String]) -> String {
    let mut text = items[..items.len().min(MAX_REPORTED)].join("\n");
    if items.len() > MAX_REPORTED {
        text.push_str("\n…");
    }
    text
}

impl Focusable for ExternalFiles {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ExternalFiles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = if self.files().is_empty() {
            self.render_empty(cx)
        } else {
            div()
                .size_full()
                .child(
                    uniform_list(
                        "external-file-rows",
                        self.files().len(),
                        cx.processor(|this, range: Range<usize>, window, cx| {
                            this.render_rows(range, window, cx)
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.scroll_handle),
                )
                .vertical_scrollbar(&self.scroll_handle)
                .into_any_element()
        };
        div()
            .id("external-files")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .role(Role::List)
            .aria_label(tr!("外部ファイル", "External files", "외부 파일"))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::open_selected))
            .on_action(cx.listener(Self::delete_selected))
            .size_full()
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.import(paths.paths().to_vec(), false, window, cx);
            }))
            .child(content)
    }
}
