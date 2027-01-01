//! 設定の画面。変えた項目は、その場で効かせて保存する。

mod categories;
pub mod choices;
mod colors;
mod formatting;

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window,
    actions, div, prelude::FluentBuilder as _, px,
};

use self::categories::{Category, title};
use self::colors::ColorsView;
use super::keymap_view::KeymapView;
use super::{Item, KeymapScheme, MAX_FONT_SIZE, MIN_FONT_SIZE, Settings, fonts};
use crate::app_data::home_dir;
use crate::appearance::default_font_family;
use crate::keymap;
use crate::localization::{self, tr, tr_format};
use crate::lsp::LanguageServers;
use crate::notifications::Notice;
use crate::vim::mappings::Mappings;
use crate::welcome::display_path;
use crate::windows::{self, CloseWindow};

/// 設定の画面のキーの文脈。
pub const CONTEXT: &str = "Settings";
/// 分類の一覧のキーの文脈。
pub const CATEGORIES: &str = "SettingsCategories";

/// 分類の一覧の幅。
const SIDEBAR_WIDTH: f32 = 176.;
/// 中身の最大の幅。広いウィンドウで、名前と操作が離れすぎないようにする。
const CONTENT_WIDTH: f32 = 720.;

actions!(settings, [SelectPrevious, SelectNext]);

pub struct SettingsView {
    focus_handle: FocusHandle,
    /// 選んだ分類。検索している間は、一致するものだけを見せる（[`shown`](Self::shown)）。
    category: Category,
    categories_focus: FocusHandle,
    search: Entity<InputState>,
    font_size: Entity<InputState>,
    colors: Entity<ColorsView>,
    keymap: Entity<KeymapView>,
    /// 選べるフォント。調べ終わるまでは `None`。
    families: Option<Vec<SharedString>>,
    home: Option<PathBuf>,
    /// 整形の設定を直している言語。`None` なら、すべての言語の既定。
    formatting_language: Option<&'static str>,
    _loading_families: Task<()>,
    _subscriptions: [Subscription; 3],
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // ウィンドウを閉じるアクションは、フォーカスがこのビューの中にあるときに届く。
        let focus_handle = cx.focus_handle();
        let categories_focus = cx.focus_handle().tab_stop(true);
        categories_focus.focus(window, cx);
        let search = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            localization::set_placeholder(&mut input, search_label, window, cx);
            input
        });
        let searched = cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
            InputEvent::Change => {
                this.stop_waiting_for_keys(cx);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.categories_focus.focus(window, cx),
            _ => {}
        });
        let font_size = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(Settings::font_size(cx).to_string())
                .step(1.)
                .min(MIN_FONT_SIZE.into())
                .max(MAX_FONT_SIZE.into())
        });
        let typed = cx.subscribe_in(&font_size, window, Self::font_size_typed);
        let changed = cx.observe_global_in::<Settings>(window, |this, window, cx| {
            // 打ちかけの文字は、同じ大きさを表している間は書き換えない。
            if this.typed_font_size(cx) != Some(Settings::font_size(cx)) {
                this.show_font_size(window, cx);
            }
            cx.notify();
        });
        // すべてのフォントを調べるのは時間がかかるので、画面を開いてから行う。
        let families = fonts::monospace_families(cx);
        let loading_families = cx.spawn(async move |this, cx| {
            let families = families.await;
            this.update(cx, |this, cx| {
                this.families = Some(families);
                cx.notify();
            })
            .ok();
        });
        Self {
            colors: cx.new(|cx| ColorsView::new(focus_handle.clone(), window, cx)),
            focus_handle,
            category: Category::General,
            categories_focus,
            search,
            font_size,
            keymap: cx.new(|cx| KeymapView::new(window, cx)),
            families: None,
            home: home_dir(),
            formatting_language: None,
            _loading_families: loading_families,
            _subscriptions: [typed, changed, searched],
        }
    }

    /// 検索に一致する分類と項目。
    fn found(&self, cx: &App) -> Vec<(Category, Vec<&'static str>)> {
        categories::search(&self.search.read(cx).value())
    }

    /// 中身を見せる分類。選んだものが検索に一致しなければ、一致する最初のもの。
    fn shown(&self, found: &[(Category, Vec<&'static str>)]) -> Category {
        let is_found = found.iter().any(|(category, _)| *category == self.category);
        match found.first() {
            Some((first, _)) if !is_found => *first,
            _ => self.category,
        }
    }

    fn show(&mut self, category: Category, cx: &mut Context<Self>) {
        self.category = category;
        self.stop_waiting_for_keys(cx);
        cx.notify();
    }

    /// 割り当てるキーを待ったまま一覧が隠れると、次に打つキーを取られる。
    fn stop_waiting_for_keys(&self, cx: &mut Context<Self>) {
        self.keymap.update(cx, KeymapView::stop);
    }

    /// 一覧で `step` だけ隣の分類を選ぶ。端では動かない。
    fn move_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        let found = self.found(cx);
        let shown = self.shown(&found);
        let next = found
            .iter()
            .position(|(category, _)| *category == shown)
            .and_then(|ix| found.get(ix.checked_add_signed(step)?));
        if let Some((category, _)) = next {
            self.show(*category, cx);
        }
    }

    fn typed_font_size(&self, cx: &App) -> Option<f32> {
        self.font_size.read(cx).value().trim().parse().ok()
    }

    fn show_font_size(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = Settings::font_size(cx).to_string();
        self.font_size
            .update(cx, |input, cx| input.set_value(text, window, cx));
    }

    fn font_size_typed(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typed = self
            .typed_font_size(cx)
            .filter(|size| (MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(size));
        match (event, typed) {
            // 範囲の外は、「14」と打つ途中の「1」かもしれないので、使わずに待つ。
            (InputEvent::Change, Some(size)) => Settings::set_font_size(size, cx),
            (InputEvent::Blur, None) => self.show_font_size(window, cx),
            _ => {}
        }
    }

    /// ディレクトリを選ばせて、探す場所に足す。
    fn add_directories(window: &mut Window, cx: &mut Context<Self>) {
        let selection = windows::choose_paths(
            PathPromptOptions {
                files: false,
                directories: true,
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
                Ok(paths) => {
                    for path in paths.unwrap_or_default() {
                        this.add_directory(&path, window, cx);
                    }
                }
                Err(error) => Notice::error(error.to_string())
                    .title(tr!(
                        "ディレクトリを選ぶダイアログを開けません",
                        "Couldn't open the directory chooser",
                        "디렉터리 선택 대화상자를 열 수 없습니다"
                    ))
                    .show_toast(window, cx),
            })
            .ok();
        })
        .detach();
    }

    fn add_directory(&self, dir: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if !Settings::add_tool_directory(dir, cx) {
            let dir = display_path(dir, self.home.as_deref());
            Notice::warning(tr_format!(
                "{dir} は、名前に PATH で使えない文字があるため追加できません。",
                "{dir} can't be added because its name contains characters that \
                 PATH doesn't allow.",
                "{dir}은(는) 이름에 PATH에서 사용할 수 없는 문자가 있어 추가할 수 \
                 없습니다."
            ))
            .show_toast(window, cx);
        }
    }

    /// `item` を既定に戻すボタン。既定のままなら出さない。
    fn reset_button(item: Item, cx: &mut Context<Self>) -> Option<Button> {
        let title = title(item);
        let label = tr_format!(
            "{title}を既定に戻す",
            "Reset to default: {title}",
            "기본값으로 재설정: {title}"
        );
        Settings::is_changed(item, cx).then(|| {
            Button::new(SharedString::from(format!("reset-{}", item.key())))
                .ghost()
                .small()
                .icon(IconName::Undo2)
                .accessibility_label(label.clone())
                .tooltip(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    Settings::reset(item, cx);
                    // 押したボタンは消えるので、フォーカスを画面に戻す（なくすとキーが届かない）。
                    this.focus_handle.focus(window, cx);
                }))
        })
    }

    /// 名前と操作を 1 行に並べる。
    fn row(item: Item, control: impl IntoElement, cx: &mut Context<Self>) -> impl IntoElement {
        labeled(
            title(item),
            h_flex()
                .min_w_0()
                .gap_1()
                .children(Self::reset_button(item, cx))
                .child(control),
        )
    }

    fn render_display_language(cx: &mut Context<Self>) -> impl IntoElement {
        let control = choices::language(cx);
        Self::row(Item::Language, control, cx)
    }

    fn render_update_check(cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let control = Switch::new("update-check")
            .small()
            .checked(Settings::checks_for_updates(cx))
            .accessibility_label(title(Item::UpdateCheck))
            .on_click(|checks, _, cx| Settings::set_checks_for_updates(*checks, cx));
        v_flex()
            .gap_2()
            .child(Self::row(Item::UpdateCheck, control, cx))
            .child(div().text_sm().text_color(muted).child(tr!(
                "起動したときに、新しい版があるかを GitHub に尋ねて知らせます。ダウンロードと\
                 再起動は、選んだときだけ行います。",
                "Asks GitHub for a new version when the app starts and tells you if there is one. \
                 It is downloaded and installed only when you choose to.",
                "앱을 시작할 때 GitHub에 새 버전이 있는지 확인해 알립니다. 다운로드와 다시 시작은 \
                 선택했을 때만 합니다."
            )))
    }

    fn render_inlay_hints(cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let control = Switch::new("inlay-hints")
            .small()
            .checked(Settings::shows_inlay_hints(cx))
            .accessibility_label(title(Item::InlayHints))
            .on_click(|shows, _, cx| Settings::set_shows_inlay_hints(*shows, cx));
        v_flex()
            .gap_2()
            .child(Self::row(Item::InlayHints, control, cx))
            .child(div().text_sm().text_color(muted).child(tr!(
                "言語サーバーが推論した型や、呼び出しの引数の名前を、コードの間に薄い文字で出します。\
                 ファイルの中身は変わりません。",
                "Shows types inferred by the language server and the names of arguments in calls \
                 as dim text within the code. The file itself isn't changed.",
                "언어 서버가 추론한 타입과 호출의 인수 이름을 코드 사이에 흐린 글자로 표시합니다. \
                 파일 내용은 바뀌지 않습니다."
            )))
    }

    fn render_preview_tabs(cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let control = Switch::new("preview-tabs")
            .small()
            .checked(Settings::opens_preview_tabs(cx))
            .accessibility_label(title(Item::PreviewTabs))
            .on_click(|opens, _, cx| Settings::set_opens_preview_tabs(*opens, cx));
        v_flex()
            .gap_2()
            .child(Self::row(Item::PreviewTabs, control, cx))
            .child(div().text_sm().text_color(muted).child(tr!(
                "ファイルツリーや検索の結果などをクリックして開いたファイルを、名前が斜体の仮の\
                 タブに出し、次に開いたファイルで置き換えます。ファイルかタブをダブルクリック\
                 するか、編集すると、残るタブになります。",
                "Files you click in the file tree, search results, and similar lists open in a \
                 single tab with an italic name, which the next file replaces. Double-click \
                 the file or its tab, or edit the file, to keep the tab.",
                "파일 트리나 검색 결과 등에서 클릭한 파일을 이름이 기울임꼴인 임시 탭 하나에 \
                 열고, 다음에 여는 파일로 바꿉니다. 파일이나 탭을 두 번 클릭하거나 파일을 \
                 편집하면 탭이 유지됩니다."
            )))
    }

    fn render_dependency_versions(cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let control = Switch::new("dependency-versions")
            .small()
            .checked(Settings::shows_dependency_versions(cx))
            .accessibility_label(title(Item::DependencyVersions))
            .on_click(|shows, _, cx| Settings::set_shows_dependency_versions(*shows, cx));
        v_flex()
            .gap_2()
            .child(Self::row(Item::DependencyVersions, control, cx))
            .child(div().text_sm().text_color(muted).child(tr!(
                "package.json と composer.json の行の右に、入っている版・範囲内の最新・最新を\
                 出し、既知の脆弱性を知らせます。信頼したプロジェクトでは、パッケージの名前と\
                 版を npm と Packagist に送って調べます。",
                "Shows the installed, latest in range, and latest versions beside each line of \
                 package.json and composer.json, and warns about known vulnerabilities. In \
                 trusted projects, package names and versions are sent to npm and Packagist.",
                "package.json과 composer.json의 각 줄 오른쪽에 설치된 버전, 범위 내 최신 버전, \
                 최신 버전을 표시하고 알려진 취약점을 알립니다. 신뢰한 프로젝트에서는 패키지 \
                 이름과 버전을 npm과 Packagist에 보내 조회합니다."
            )))
    }

    fn render_theme(cx: &mut Context<Self>) -> impl IntoElement {
        let control = choices::theme(cx);
        Self::row(Item::Theme, control, cx)
    }

    fn render_scheme(dark: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let item = if dark {
            Item::DarkColors
        } else {
            Item::LightColors
        };
        let (menu, sample) = colors::scheme(dark, cx);
        v_flex()
            .gap_2()
            .child(Self::row(item, menu, cx))
            .child(sample)
    }

    fn render_colors(cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .children(
                Settings::color_problem(cx)
                    .map(|problem| message("colors-problem", problem, cx.theme().warning)),
            )
            .child(Self::render_scheme(false, cx))
            .child(Self::render_scheme(true, cx))
    }

    fn render_keymap(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let control = choices::keymap(cx);
        v_flex()
            .gap_3()
            .child(Self::row(
                Item::Keymap,
                control,
                cx,
            ))
            .when(Settings::keymap(cx) == KeymapScheme::Vim, |this| {
                this.child(message(
                    "vim-keymap",
                    tr!(
                        "エディタの中では vim のキーで編集します。ほかの操作のキーは JetBrains と同じで、下で変えられます。",
                        "The editor uses Vim keys. Other shortcuts are the same as JetBrains and can be changed below.",
                        "편집기에서는 Vim 키로 편집합니다. 다른 작업의 단축키는 JetBrains와 같으며 아래에서 변경할 수 있습니다."
                    ).into(),
                    cx.theme().muted_foreground,
                ))
                .child(Self::render_vim_clipboard(cx))
                .child(Self::render_vim_keys(cx))
            })
            .children(
                keymap::problem(cx)
                    .map(|problem| message("keymap-problem", problem, cx.theme().warning)),
            )
            .child(self.keymap.clone())
    }

    fn render_vim_clipboard(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let item = Item::VimClipboard;
        let control = Checkbox::new("vim-clipboard")
            .checked(Settings::vim_clipboard(cx))
            .accessibility_label(title(item))
            .on_click(|synced, _, cx| Settings::set_vim_clipboard(*synced, cx));
        v_flex().gap_1().child(Self::row(item, control, cx)).child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(tr!(
                    "切っていても、「コピー」などの操作と、+ と * のレジスタでは、クリップボードを使えます。",
"Even when off, actions such as Copy and the + and * registers use the clipboard.",
"꺼져 있어도 복사 등의 작업과 +, * 레지스터에서는 클립보드를 사용할 수 있습니다."
                )),
        )
    }

    /// 数が少なく、書き方も自由なので、設定のファイルで変える。
    fn render_vim_keys(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (_, problems) = Mappings::read(Settings::vim_keys(cx));
        let example = r#""vimKeys": {"insert": {"jj": "<Esc>"}}"#;
        v_flex()
            .gap_1()
            .child(title(Item::VimKeys))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr_format!(
                        "settings.json に {example} のように書きます。insert・normal・visual ごとに決められます。",
                        "Write them in settings.json, for example {example}. Each of insert, normal and visual has its own.",
                        "settings.json에 {example}처럼 작성합니다. insert, normal, visual별로 정할 수 있습니다."
                    )),
            )
            .when(!problems.is_empty(), |this| {
                let problems = problems.join(" / ");
                this.child(message(
                    "vim-keys-problem",
                    tr_format!(
                        "読み取れない書き方があります: {problems}",
                        "Some of them can't be read: {problems}",
                        "읽을 수 없는 항목이 있습니다: {problems}"
                    )
                    .into(),
                    cx.theme().warning,
                ))
            })
    }

    fn render_font_family(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = Settings::font_family(cx);
        let label = current.clone().unwrap_or_else(default_font_label);
        let families = self.families.clone();
        let control = Button::new("font-family")
            .outline()
            .small()
            .label(label.clone())
            .accessibility_label(tr_format!(
                "フォント: {label}",
                "Font: {label}",
                "글꼴: {label}"
            ))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                font_menu(menu, families.as_deref(), current.as_ref())
            });
        Self::row(Item::FontFamily, control, cx)
    }

    fn render_font(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let unusable = unusable_font(cx);
        let size = NumberInput::new(&self.font_size)
            .small()
            .w_32()
            .accessibility_label(title(Item::FontSize));
        v_flex()
            .gap_3()
            .child(self.render_font_family(cx))
            .when_some(unusable, |this, family| {
                this.child(message(
                    "font-unusable",
                    tr_format!(
                        "「{family}」は、入っていないか等幅でないため、\
                         既定のフォントで表示しています。",
                        "“{family}” is not installed or not monospaced, so the default \
                         font is used.",
                        "‘{family}’ 글꼴이 설치되어 있지 않거나 고정폭이 아니어서 기본 \
                         글꼴로 표시합니다."
                    )
                    .into(),
                    cx.theme().warning,
                ))
            })
            .child(Self::row(Item::FontSize, size, cx))
    }

    fn render_directory(&self, ix: usize, dir: PathBuf, cx: &mut Context<Self>) -> AnyElement {
        let path = SharedString::from(display_path(&dir, self.home.as_deref()));
        let remove = tr_format!(
            "{path} を探す場所から外す",
            "Remove {path} from the search directories",
            "검색할 디렉터리에서 {path} 제거"
        );
        h_flex()
            .id(("tool-directory", ix))
            .role(Role::ListItem)
            .test_support()
            .aria_label(path.clone())
            .gap_2()
            .justify_between()
            .px_3()
            .py_1()
            .when(ix > 0, |this| {
                this.border_t_1().border_color(cx.theme().border)
            })
            .child(div().min_w_0().text_sm().truncate().child(path))
            .child(
                Button::new(SharedString::from(format!("remove-tool-directory-{ix}")))
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .accessibility_label(remove.clone())
                    .tooltip(remove)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        Settings::remove_tool_directory(&dir, cx);
                        this.focus_handle.focus(window, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_tools(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let dirs = Settings::tool_directories(cx);
        let rows: Vec<_> = dirs
            .into_iter()
            .enumerate()
            .map(|(ix, dir)| self.render_directory(ix, dir, cx))
            .collect();
        let add = Button::new("add-tool-directory")
            .outline()
            .small()
            .label(tr!("追加…", "Add…", "추가…"))
            .on_click(cx.listener(|_, _, window, cx| Self::add_directories(window, cx)));
        v_flex()
            .gap_3()
            .child(Self::row(Item::ToolDirectories, add, cx))
            .child(div().text_sm().text_color(muted).child(tr!(
                "PHP や Node.js などの、言語サーバーとフォーマッタが使うプログラムを、\
                 PATH より先に、上から順に探します。",
                "Programs used by language servers and formatters, such as PHP and Node.js, are \
                 looked up here from top to bottom before PATH.",
                "PHP, Node.js 등 언어 서버와 포매터가 사용하는 프로그램을 PATH보다 먼저 \
                 위에서부터 차례로 찾습니다."
            )))
            .when(!rows.is_empty(), |this| {
                this.child(
                    v_flex()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border)
                        .children(rows),
                )
            })
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_4()
                    .gap_y_2()
                    .justify_between()
                    .child(div().min_w_0().text_sm().text_color(muted).child(tr!(
                        "動いている言語サーバーには、起動し直すと効きます。",
                        "Running language servers pick this up after a restart.",
                        "실행 중인 언어 서버에는 다시 시작한 후 적용됩니다."
                    )))
                    .child(
                        Button::new("restart-language-servers")
                            .outline()
                            .small()
                            .label(tr!(
                                "言語サーバーを起動し直す",
                                "Restart language servers",
                                "언어 서버 다시 시작"
                            ))
                            .on_click(|_, window, cx| restart_language_servers(window, cx)),
                    ),
            )
    }
}

/// 開いているすべてのプロジェクトの言語サーバーを起動し直す。経過は、それぞれのウィンドウに出る。
fn restart_language_servers(window: &mut Window, cx: &mut App) {
    let servers = windows::language_servers(cx);
    let notice = if servers.is_empty() {
        Notice::info(tr!(
            "言語サーバーを使うプロジェクトは開いていません。次に開いたときから効きます。",
            "No open project uses language servers. The change applies the next time you open one.",
            "언어 서버를 사용하는 프로젝트가 열려 있지 않습니다. 다음에 열 때부터 적용됩니다."
        ))
    } else {
        Notice::info(tr!(
            "開いているプロジェクトの言語サーバーを起動し直します。",
            "Restarting the language servers of the open projects.",
            "열려 있는 프로젝트의 언어 서버를 다시 시작합니다."
        ))
    };
    for servers in servers {
        servers.update(cx, LanguageServers::rebuild_indexes);
    }
    notice.show_toast(window, cx);
}

fn default_font_label() -> SharedString {
    let family = default_font_family();
    tr_format!("既定（{family}）", "Default ({family})", "기본값({family})").into()
}

/// フォントを選ぶメニュー。`families` は、調べ終わるまで `None`。
fn font_menu(
    menu: PopupMenu,
    families: Option<&[SharedString]>,
    current: Option<&SharedString>,
) -> PopupMenu {
    let menu = menu.scrollable(true).item(
        PopupMenuItem::new(default_font_label())
            .checked(current.is_none())
            .on_click(|_, _, cx| Settings::set_font_family(None, cx)),
    );
    let Some(families) = families else {
        return menu.item(
            PopupMenuItem::new(tr!(
                "フォントを調べています…",
                "Looking for fonts…",
                "글꼴을 찾는 중…"
            ))
            .disabled(true),
        );
    };
    families.iter().fold(menu, |menu, family| {
        let chosen = family.clone();
        menu.item(
            PopupMenuItem::new(family.clone())
                .checked(current == Some(family))
                .on_click(move |_, _, cx| Settings::set_font_family(Some(chosen.clone()), cx)),
        )
    })
}

fn message(id: &'static str, text: SharedString, color: gpui_kit::Hsla) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Alert)
        .test_support()
        .aria_label(text.clone())
        .text_sm()
        .text_color(color)
        .child(text)
}

/// 名前と操作を 1 行に並べる。幅が足りなければ、操作を次の行に送る。
fn labeled(name: &'static str, control: impl IntoElement) -> impl IntoElement {
    h_flex()
        .flex_wrap()
        .gap_x_4()
        .gap_y_1()
        .justify_between()
        .child(div().min_w_0().text_sm().child(name))
        .child(control)
}

fn section(title: &'static str, content: impl IntoElement) -> impl IntoElement {
    v_flex()
        .gap_3()
        .child(div().text_sm().font_semibold().child(title))
        .child(content)
}

fn search_label() -> &'static str {
    tr!("設定を検索", "Search settings", "설정 검색")
}

/// `category` に、直さないと使われない設定があるか。
fn has_problem(category: Category, cx: &App) -> bool {
    match category {
        Category::Appearance => {
            unusable_font(cx).is_some() || Settings::color_problem(cx).is_some()
        }
        Category::Keymap => {
            keymap::problem(cx).is_some()
                || (Settings::keymap(cx) == KeymapScheme::Vim
                    && !Mappings::read(Settings::vim_keys(cx)).1.is_empty())
        }
        Category::General | Category::Formatting | Category::Tools => false,
    }
}

/// 選んであるのに使えないフォント。
fn unusable_font(cx: &App) -> Option<SharedString> {
    Settings::font_family(cx).filter(|family| !fonts::is_usable(family, cx))
}

impl SettingsView {
    fn render_category(
        category: Category,
        items: &[&'static str],
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let name = category.name();
        let problem = has_problem(category, cx);
        let label = if problem {
            tr_format!(
                "{name}（問題があります）",
                "{name} (needs attention)",
                "{name}(문제 있음)"
            )
        } else {
            name.to_owned()
        };
        v_flex()
            .id(category.id())
            .role(Role::ListBoxOption)
            .test_support()
            .aria_label(label)
            .aria_selected(selected)
            .px_2()
            .py_1()
            .rounded(theme.radius)
            .text_sm()
            .map(|this| {
                if selected {
                    this.bg(theme.sidebar_accent)
                        .text_color(theme.sidebar_accent_foreground)
                } else {
                    this.hover(|this| this.bg(theme.list_hover))
                }
            })
            .child(
                h_flex()
                    .gap_1()
                    .justify_between()
                    .child(div().min_w_0().child(name))
                    .when(problem, |this| {
                        this.child(
                            Icon::new(IconName::TriangleAlert)
                                .small()
                                .text_color(theme.warning),
                        )
                    }),
            )
            .children(items.iter().map(|item| {
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(*item)
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.categories_focus.focus(window, cx);
                this.show(category, cx);
            }))
    }

    fn render_sidebar(
        &self,
        found: &[(Category, Vec<&'static str>)],
        shown: Category,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows: Vec<_> = found
            .iter()
            .map(|(category, items)| {
                Self::render_category(*category, items, *category == shown, cx)
            })
            .collect();
        let theme = cx.theme();
        let is_focused = self.categories_focus.is_focused(window);
        v_flex()
            .flex_none()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .p_2()
            .gap_2()
            .bg(theme.sidebar)
            .text_color(theme.sidebar_foreground)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(
                Input::new(&self.search)
                    .small()
                    .prefix(
                        Icon::new(IconName::Search)
                            .small()
                            .text_color(theme.muted_foreground),
                    )
                    .cleanable(true)
                    .aria_label(search_label()),
            )
            .child(
                v_flex()
                    .id("settings-categories")
                    .key_context(CATEGORIES)
                    .role(Role::ListBox)
                    .test_support()
                    .aria_label(tr!("設定の分類", "Settings categories", "설정 분류"))
                    .track_focus(&self.categories_focus)
                    .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| {
                        this.move_selection(-1, cx);
                    }))
                    .on_action(cx.listener(|this, _: &SelectNext, _, cx| {
                        this.move_selection(1, cx);
                    }))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_px()
                    .p_px()
                    .border_1()
                    .rounded(theme.radius)
                    .border_color(if is_focused {
                        theme.ring
                    } else {
                        theme.transparent
                    })
                    .children(rows)
                    .when(found.is_empty(), |this| {
                        this.child(
                            div()
                                .id("no-settings-found")
                                .test_support()
                                .px_2()
                                .py_1()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(tr!(
                                    "一致する設定はありません",
                                    "No matching settings",
                                    "일치하는 설정이 없습니다"
                                )),
                        )
                    }),
            )
    }

    fn render_category_content(&self, category: Category, cx: &mut Context<Self>) -> AnyElement {
        match category {
            Category::General => v_flex()
                .gap_6()
                .child(Self::render_display_language(cx))
                .child(Self::render_update_check(cx))
                .child(Self::render_preview_tabs(cx))
                .child(Self::render_inlay_hints(cx))
                .child(Self::render_dependency_versions(cx))
                .into_any_element(),
            Category::Appearance => v_flex()
                .gap_6()
                .child(Self::render_theme(cx))
                .child(section(
                    tr!("配色", "Color schemes", "색 구성표"),
                    Self::render_colors(cx),
                ))
                .child(section(
                    tr!(
                        "エディタとターミナルのフォント",
                        "Editor and terminal font",
                        "편집기 및 터미널 글꼴"
                    ),
                    self.render_font(cx),
                ))
                .child(section(title(Item::Colors), self.colors.clone()))
                .into_any_element(),
            Category::Formatting => self.render_formatting(cx).into_any_element(),
            Category::Tools => self.render_tools(cx).into_any_element(),
            Category::Keymap => self.render_keymap(cx).into_any_element(),
        }
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let found = self.found(cx);
        let category = self.shown(&found);
        let sidebar = self.render_sidebar(&found, category, window, cx);
        let content = self.render_category_content(category, cx);
        h_flex()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .size_full()
            .items_start()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(sidebar)
            .child(
                div().flex_1().min_w_0().h_full().child(
                    // スクロールの位置は、分類ごとに持つ。
                    div()
                        .id(SharedString::from(format!("content-of-{}", category.id())))
                        .size_full()
                        .overflow_y_scrollbar()
                        .child(
                            v_flex()
                                .max_w(px(CONTENT_WIDTH))
                                .p_5()
                                .gap_4()
                                .when_some(Settings::problem(cx), |this, problem| {
                                    this.child(message(
                                        "settings-problem",
                                        problem,
                                        cx.theme().warning,
                                    ))
                                })
                                .child(div().text_lg().font_semibold().child(category.name()))
                                .child(content),
                        ),
                ),
            )
    }
}
