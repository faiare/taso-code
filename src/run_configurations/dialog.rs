//! 実行の構成を編集するダイアログ。
//!
//! 左の一覧で選んだ構成を、右の欄で直す。「保存」を押すまでは写しを変えるだけで、「キャンセル」で
//! すべて捨てる。プロジェクトから見つけたコマンドは、「追加」のメニューと、コマンドの欄の補完に出す。

use std::rc::Rc;

use gpui_kit::base::{POPUP_PRIORITY, layer_priority};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{
    Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, WindowExt as _,
    h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, ElementId, Entity, Hsla,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, WeakEntity, Window, deferred, div, prelude::FluentBuilder as _, px,
};

use super::detection::{Candidate, DebugCandidate, Detected, matching};
use super::language_fields::{self, LanguageField};
use super::{
    DebugTarget, RunConfiguration, RunConfigurationId, RunConfigurations, format_environment,
    parse_environment, unused_name,
};
use crate::debugger::adapters::{self, Field, Language};
use crate::localization::{self, tr, tr_format};

/// コマンドの欄の下に出す候補の数の上限。
const MAX_COMPLETIONS: usize = 8;

type Save = Rc<dyn Fn(RunConfigurations, &mut Window, &mut App)>;

/// 編集中の構成。環境変数は、書きかけでも持てるよう文字列で持つ。
#[derive(Clone)]
struct Draft {
    id: RunConfigurationId,
    name: String,
    command: String,
    directory: String,
    environment: String,
    debug: Option<DebugTarget>,
}

impl Draft {
    fn new(configuration: &RunConfiguration) -> Self {
        Self {
            id: configuration.id,
            name: configuration.name.clone(),
            command: configuration.command.clone(),
            directory: configuration.directory.clone(),
            environment: format_environment(&configuration.environment),
            debug: configuration.debug.clone(),
        }
    }

    /// まだ何も書いていないか。
    fn is_blank(&self) -> bool {
        [
            &self.name,
            &self.command,
            &self.directory,
            &self.environment,
        ]
        .iter()
        .all(|field| field.trim().is_empty())
            && self.debug.is_none()
    }

    fn finish(&self) -> Result<RunConfiguration, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(tr!("名前を入れてください", "Enter a name", "이름을 입력하세요").into());
        }
        let command = self.command.trim();
        if command.is_empty() && self.debug.is_none() {
            return Err(tr!(
                "コマンドを入れてください",
                "Enter a command",
                "명령을 입력하세요"
            )
            .into());
        }
        Ok(RunConfiguration {
            id: self.id,
            name: name.to_owned(),
            command: command.to_owned(),
            directory: self.directory.trim().to_owned(),
            environment: parse_environment(&self.environment)?,
            debug: self.debug.clone(),
        })
    }
}

/// 編集中の構成の並び。
struct Drafts {
    items: Vec<Draft>,
    /// 右の欄に出している構成の位置。並びが空のときだけ `None`。
    selected: Option<usize>,
    next_id: RunConfigurationId,
}

impl Drafts {
    fn new(configurations: &RunConfigurations) -> Self {
        let selected = configurations.selected().map(|item| item.id);
        Self {
            items: configurations.iter().map(Draft::new).collect(),
            selected: configurations
                .iter()
                .position(|item| Some(item.id) == selected),
            next_id: configurations.next_id,
        }
    }

    fn current(&self) -> Option<&Draft> {
        self.items.get(self.selected?)
    }

    fn current_mut(&mut self) -> Option<&mut Draft> {
        self.items.get_mut(self.selected?)
    }

    /// 選んでいるものの次に `draft` を足して選ぶ。番号は新しく振る。
    fn insert(&mut self, mut draft: Draft) {
        draft.id = self.next_id;
        self.next_id += 1;
        let ix = self.selected.map_or(0, |ix| ix + 1);
        self.items.insert(ix, draft);
        self.selected = Some(ix);
    }

    fn add(&mut self) {
        self.insert(Draft {
            id: 0,
            name: String::new(),
            command: String::new(),
            directory: String::new(),
            environment: String::new(),
            debug: None,
        });
    }

    fn duplicate(&mut self) {
        let Some(mut draft) = self.current().cloned() else {
            return;
        };
        let name = draft.name.trim();
        let base = tr_format!("{name} のコピー", "{name} copy", "{name} 복사본");
        draft.name = self.unused_name(&base);
        self.insert(draft);
    }

    fn unused_name(&self, base: &str) -> String {
        unused_name(base, self.items.iter().map(|item| item.name.trim()))
    }

    /// 見つけた `candidate` の構成を足す。選んでいるものにまだ何も書いていなければ、そこに入れる。
    fn add_candidate(&mut self, candidate: &Candidate) {
        if !self.current().is_some_and(Draft::is_blank) {
            self.add();
        }
        self.complete(candidate);
    }

    /// 見つけたデバッグの構成 `candidate` を足す。まだ何も書いていなければ、選んでいるものに入れる。
    fn add_debug_candidate(&mut self, candidate: &DebugCandidate) {
        if !self.current().is_some_and(Draft::is_blank) {
            self.add();
        }
        let name = self.unused_name(&candidate.name);
        if let Some(draft) = self.current_mut() {
            draft.name = name;
            candidate.directory.clone_into(&mut draft.directory);
            draft.debug = Some(candidate.target.clone());
        }
    }

    /// 選んでいる構成の種類を変える。同じディレクトリに案 `found` があれば、その欄の値から始める。
    fn set_kind(&mut self, language: Option<&str>, found: Option<&DebugCandidate>) {
        let name = found.map(|found| self.unused_name(&found.name));
        let Some(draft) = self.current_mut() else {
            return;
        };
        draft.debug = match (language, found) {
            (_, Some(found)) => Some(found.target.clone()),
            (Some(language), None) => Some(DebugTarget {
                language: language.to_owned(),
                ..Default::default()
            }),
            (None, None) => None,
        };
        if let Some(name) = name
            && draft.name.trim().is_empty()
        {
            draft.name = name;
        }
    }

    /// 選んでいる構成のコマンドと作業ディレクトリを `candidate` のものにする。名前は、なければ入れる。
    fn complete(&mut self, candidate: &Candidate) {
        let name = self.unused_name(&candidate.name);
        if let Some(draft) = self.current_mut() {
            draft.debug = None;
            candidate.command.clone_into(&mut draft.command);
            candidate.directory.clone_into(&mut draft.directory);
            if draft.name.trim().is_empty() {
                draft.name = name;
            }
        }
    }

    fn remove(&mut self) {
        let Some(ix) = self.selected else {
            return;
        };
        self.items.remove(ix);
        self.selected = (!self.items.is_empty()).then(|| ix.min(self.items.len() - 1));
    }

    fn can_move(&self, step: isize) -> bool {
        self.moved(step).is_some()
    }

    fn moved(&self, step: isize) -> Option<(usize, usize)> {
        let from = self.selected?;
        let to = from.checked_add_signed(step)?;
        (to < self.items.len()).then_some((from, to))
    }

    fn move_by(&mut self, step: isize) {
        if let Some((from, to)) = self.moved(step) {
            self.items.swap(from, to);
            self.selected = Some(to);
        }
    }

    /// 保存する構成。使えないものがあれば、それを選んで理由を返す。
    fn finish(&mut self) -> Result<RunConfigurations, String> {
        let mut items: Vec<RunConfiguration> = Vec::new();
        for (ix, draft) in self.items.iter().enumerate() {
            let checked = draft.finish().and_then(|item| {
                if items.iter().any(|other| other.name == item.name) {
                    return Err(tr!(
                        "同じ名前の構成がほかにあります",
                        "Another configuration has the same name",
                        "같은 이름의 구성이 이미 있습니다"
                    )
                    .into());
                }
                Ok(item)
            });
            match checked {
                Ok(item) => items.push(item),
                Err(error) => {
                    self.selected = Some(ix);
                    return Err(error);
                }
            }
        }
        Ok(RunConfigurations {
            items,
            selected: self.current().map(|draft| draft.id),
            next_id: self.next_id,
        })
    }
}

/// コマンドの欄の下に出している候補。
struct Completions {
    /// [`Form::candidates`] の番号。
    items: Vec<usize>,
    /// ↑・↓ で選んだもの。選ぶまでは、Enter はダイアログの「保存」になる。
    selected: Option<usize>,
}

struct Form {
    drafts: Drafts,
    /// プロジェクトから見つけたコマンド。探している間は `None`。
    candidates: Option<Rc<[Candidate]>>,
    /// 一緒に見つけた、デバッグの構成の案。
    debug_candidates: Rc<[DebugCandidate]>,
    completions: Option<Completions>,
    name: Entity<InputState>,
    command: Entity<InputState>,
    directory: Entity<InputState>,
    environment: Entity<TextareaState>,
    /// 選んでいる構成の、言語ごとの欄。
    language_fields: Vec<LanguageField>,
    error: Option<SharedString>,
    save: Save,
    _changes: [Subscription; 5],
    _detecting: Task<()>,
}

impl Form {
    fn new(
        drafts: Drafts,
        detected: Task<Detected>,
        save: Save,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            |placeholder: fn() -> &'static str, window: &mut Window, cx: &mut Context<Self>| {
                cx.new(|cx| {
                    let mut input = InputState::new(window, cx);
                    localization::set_placeholder(&mut input, placeholder, window, cx);
                    input
                })
            };
        let name = input(
            || tr!("開発サーバー", "Dev server", "개발 서버"),
            window,
            cx,
        );
        let command = input(
            || {
                tr!(
                    "npm run dev -- --port 3000（↓ で候補）",
                    "npm run dev -- --port 3000 (↓ for suggestions)",
                    "npm run dev -- --port 3000(↓ 키로 추천 보기)"
                )
            },
            window,
            cx,
        );
        let directory = input(
            || tr!("プロジェクトのルート", "Project root", "프로젝트 루트"),
            window,
            cx,
        );
        let environment =
            cx.new(|cx| TextareaState::new(window, cx).placeholder("APP_ENV=local\nDEBUG=1"));
        let changes = [
            Self::follow(&name, |draft| &mut draft.name, cx),
            cx.subscribe(&command, |this, input, event: &InputEvent, cx| {
                let value = input.read(cx).value();
                if matches!(event, InputEvent::Change)
                    && let Some(draft) = this.drafts.current_mut()
                    // 候補から入れた変更では、もう一度候補を出さない。
                    && draft.command != *value
                {
                    draft.command = value.to_string();
                    this.completions = None;
                    if !value.trim().is_empty() {
                        this.show_completions();
                    }
                    cx.notify();
                }
            }),
            Self::follow(&directory, |draft| &mut draft.directory, cx),
            cx.subscribe(&command, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Blur) {
                    this.completions = None;
                    cx.notify();
                }
            }),
            cx.subscribe(&environment, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(draft) = this.drafts.current_mut()
                {
                    draft.environment = input.read(cx).value().to_string();
                }
            }),
        ];
        let detecting = cx.spawn(async move |this, cx| {
            let detected = detected.await;
            this.update(cx, |this, cx| {
                this.candidates = Some(detected.commands.into());
                this.debug_candidates = detected.debug.into();
                cx.notify();
            })
            .ok();
        });
        let mut this = Self {
            drafts,
            candidates: None,
            debug_candidates: Rc::default(),
            completions: None,
            name,
            command,
            directory,
            environment,
            language_fields: Vec::new(),
            error: None,
            save,
            _changes: changes,
            _detecting: detecting,
        };
        this.show_selected(window, cx);
        this
    }

    /// `input` に打った文字を、選んでいる構成の `field` に写す。
    fn follow(
        input: &Entity<InputState>,
        field: fn(&mut Draft) -> &mut String,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe(input, move |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(draft) = this.drafts.current_mut()
            {
                *field(draft) = input.read(cx).value().to_string();
                // 一覧の名前も変わる。
                cx.notify();
            }
        })
    }

    /// 書いているコマンドに合う候補を出す。合うものがなければ出さない。
    fn show_completions(&mut self) {
        let (Some(candidates), Some(draft)) = (&self.candidates, self.drafts.current()) else {
            return;
        };
        let items: Vec<usize> = matching(candidates, &draft.command)
            .into_iter()
            .filter(|ix| {
                // もう書き終えているものは出さない。
                let candidate = &candidates[*ix];
                candidate.command != draft.command.trim()
                    || candidate.directory != draft.directory.trim()
            })
            .take(MAX_COMPLETIONS)
            .collect();
        self.completions = (!items.is_empty()).then_some(Completions {
            items,
            selected: None,
        });
    }

    /// 候補の中で、選ぶものを `step` だけ動かす。候補を出していなければ、出して先頭を選ぶ。
    fn move_completion(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.completions.is_none() {
            self.show_completions();
        }
        if let Some(completions) = &mut self.completions {
            let last = completions.items.len() - 1;
            completions.selected = Some(match completions.selected {
                None if step > 0 => 0,
                None => last,
                Some(ix) => ix
                    .checked_add_signed(step)
                    .map_or(last, |ix| if ix > last { 0 } else { ix }),
            });
        }
        cx.notify();
    }

    /// 出している候補の `ix` 番目を、選んでいる構成に入れる。
    fn accept_completion(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let candidate = self
            .completions
            .take()
            .and_then(|completions| completions.items.get(ix).copied())
            .and_then(|ix| self.candidates.as_ref()?.get(ix).cloned());
        let Some(candidate) = candidate else {
            return;
        };
        self.change(|drafts| drafts.complete(&candidate), window, cx);
        // 続けて引数を書けるよう、カーソルを末尾に置く。
        self.command.update(cx, |input, cx| {
            input.replace_all(candidate.command, window, cx);
        });
    }

    /// 選んでいる構成を欄に出す。
    fn show_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.completions = None;
        if let Some(draft) = self.drafts.current().cloned() {
            for (input, value) in [
                (&self.name, draft.name),
                (&self.command, draft.command),
                (&self.directory, draft.directory),
            ] {
                input.update(cx, |input, cx| input.set_value(value, window, cx));
            }
            self.environment.update(cx, |input, cx| {
                input.set_value(draft.environment, window, cx);
            });
        }
        self.show_language_fields(window, cx);
        cx.notify();
    }

    fn focus_name(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.name.update(cx, |input, cx| input.focus(window, cx));
    }

    /// 構成の並びを `change` で変え、選んだものを欄に出す。
    fn change(
        &mut self,
        change: impl FnOnce(&mut Drafts),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        change(&mut self.drafts);
        self.error = None;
        self.show_selected(window, cx);
    }

    /// 保存する。保存できたら `true`（ダイアログを閉じる）。
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.drafts.finish() {
            Ok(configurations) => {
                (self.save.clone())(configurations, window, cx);
                true
            }
            Err(error) => {
                self.error = Some(error.into());
                self.show_selected(window, cx);
                false
            }
        }
    }

    fn render_toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let empty = self.drafts.selected.is_none();
        let button = |id: &'static str, icon: IconName, tooltip: &'static str| {
            Button::new(id).ghost().xsmall().icon(icon).tooltip(tooltip)
        };
        h_flex()
            .gap_1()
            .child(
                button(
                    "add-run-configuration",
                    IconName::Plus,
                    tr!("追加", "Add", "추가"),
                )
                .dropdown_menu({
                    let form = cx.entity().downgrade();
                    move |menu, window, cx| add_menu(menu, &form, window, cx)
                }),
            )
            .child(
                button(
                    "remove-run-configuration",
                    IconName::Minus,
                    tr!("削除", "Remove", "제거"),
                )
                .disabled(empty)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.change(Drafts::remove, window, cx);
                })),
            )
            .child(
                button(
                    "duplicate-run-configuration",
                    IconName::Copy,
                    tr!("複製", "Duplicate", "복제"),
                )
                .disabled(empty)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.change(Drafts::duplicate, window, cx);
                    this.focus_name(window, cx);
                })),
            )
            .child(
                button(
                    "move-run-configuration-up",
                    IconName::ArrowUp,
                    tr!("上へ移動", "Move up", "위로 이동"),
                )
                .disabled(!self.drafts.can_move(-1))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.change(|drafts| drafts.move_by(-1), window, cx);
                })),
            )
            .child(
                button(
                    "move-run-configuration-down",
                    IconName::ArrowDown,
                    tr!("下へ移動", "Move down", "아래로 이동"),
                )
                .disabled(!self.drafts.can_move(1))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.change(|drafts| drafts.move_by(1), window, cx);
                })),
            )
    }

    fn render_list(&self, cx: &Context<Self>) -> impl IntoElement {
        let rows = self.drafts.items.iter().enumerate().map(|(ix, draft)| {
            let name = match draft.name.trim() {
                "" => SharedString::from(tr!("（名前なし）", "(Unnamed)", "(이름 없음)")),
                name => SharedString::from(name.to_owned()),
            };
            Button::new(ElementId::NamedInteger(
                "run-configuration".into(),
                ix as u64,
            ))
            .ghost()
            .small()
            .w_full()
            .selected(self.drafts.selected == Some(ix))
            .accessibility_label(name.clone())
            .child(div().w_full().truncate().child(name))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.change(|drafts| drafts.selected = Some(ix), window, cx);
            }))
        });
        v_flex()
            .flex_none()
            .w(px(200.))
            .h_full()
            .gap_2()
            .child(self.render_toolbar(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_1()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_md()
                    .overflow_y_scrollbar()
                    .children(rows),
            )
    }

    /// コマンドの欄と、その下に重ねる候補。
    fn render_command(&self, cx: &Context<Self>) -> AnyElement {
        div()
            .relative()
            // 入力欄とダイアログより先に受ける。
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                cx.stop_propagation();
                this.move_completion(1, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                if this.completions.is_some() {
                    cx.stop_propagation();
                    this.move_completion(-1, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                if this.completions.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                if let Some(ix) = this.completions.as_ref().and_then(|shown| shown.selected) {
                    cx.stop_propagation();
                    this.accept_completion(ix, window, cx);
                }
            }))
            .child(Input::new(&self.command).aria_label(command_label()))
            .children(self.render_completions(cx))
            .into_any_element()
    }

    fn render_completions(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let completions = self.completions.as_ref()?;
        let candidates = self.candidates.as_ref()?;
        let theme = cx.theme();
        let rows = completions.items.iter().enumerate().map(|(row, ix)| {
            let candidate = &candidates[*ix];
            let is_selected = completions.selected == Some(row);
            h_flex()
                .id(ElementId::NamedInteger(
                    "command-completion".into(),
                    row as u64,
                ))
                .role(Role::ListBoxOption)
                .test_support()
                .aria_label(candidate.label())
                .aria_selected(is_selected)
                .w_full()
                .gap_2()
                .px_2()
                .py_1()
                .rounded(theme.radius)
                .when(is_selected, |this| {
                    this.bg(theme.accent).text_color(theme.accent_foreground)
                })
                .hover(|this| this.bg(theme.accent))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(candidate.command.clone()),
                )
                .child(
                    div()
                        .max_w(px(200.))
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(candidate.source.label()),
                )
                // 押した時点で入れ、フォーカスは入力欄に残す（移ると候補が消え、クリックにならない）。
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        this.accept_completion(row, window, cx);
                    }),
                )
        });
        let list = v_flex()
            .id("command-completions")
            .role(Role::ListBox)
            .aria_label(tr!("コマンドの候補", "Command suggestions", "명령 추천"))
            .absolute()
            .top_full()
            .left_0()
            .w_full()
            .mt_1()
            .p_1()
            .occlude()
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .shadow_md()
            .children(rows);
        // 優先度を付けないと、ダイアログの後ろに隠れる。
        Some(deferred(list).with_priority(layer_priority(POPUP_PRIORITY)))
    }

    fn render_fields(&self, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let content = v_flex().flex_1().min_w_0().h_full();
        if self.drafts.selected.is_none() {
            return content
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(muted)
                .child(tr!(
                    "左上の「追加」で、構成を足せます",
                    "Use “Add” at the top left to add a configuration",
                    "왼쪽 위의 ‘추가’로 구성을 추가할 수 있습니다"
                ))
                .into_any_element();
        }
        let field = |label, input, hint| labeled(label, input, hint, muted);
        let is_command = self
            .drafts
            .current()
            .is_some_and(|draft| draft.debug.is_none());
        let name = tr!("名前", "Name", "이름");
        let directory = tr!("作業ディレクトリ", "Working directory", "작업 디렉터리");
        let environment = tr!("環境変数", "Environment variables", "환경 변수");
        content
            .gap_3()
            // 名前から Tab でコマンドに進めるよう、名前より上に置く。
            .child(field(kind_label(), self.render_kind(cx), None))
            .child(field(
                name,
                Input::new(&self.name).aria_label(name).into_any_element(),
                None,
            ))
            .children(self.render_language_fields(cx))
            .children(is_command.then(|| {
                field(
                    command_label(),
                    self.render_command(cx),
                    Some(tr!(
                        "引数も続けて書きます。ターミナルと同じシェルで動かします。",
                        "Include any arguments. Runs in the same shell as the terminal.",
                        "인수도 이어서 입력합니다. 터미널과 같은 셸에서 실행합니다."
                    )),
                )
            }))
            .child(field(
                directory,
                Input::new(&self.directory)
                    .aria_label(directory)
                    .into_any_element(),
                Some(tr!(
                    "プロジェクトのルートからのパスか、絶対パス。空ならルート。",
                    "Relative to the project root, or absolute. Empty for the root.",
                    "프로젝트 루트 기준 경로나 절대 경로. 비워 두면 루트입니다."
                )),
            ))
            .child(field(
                environment,
                Textarea::new(&self.environment)
                    .h(px(96.))
                    .aria_label(environment)
                    .into_any_element(),
                Some(tr!(
                    "1 行に 1 つ、名前=値。値の引用符は取り除きません。",
                    "One NAME=value per line. Quotes in values are kept.",
                    "한 줄에 하나씩, 이름=값. 값의 따옴표는 제거하지 않습니다."
                )),
            ))
            .into_any_element()
    }
}

/// 言語ごとの欄（[`language_fields`]）を直すところ。
impl Form {
    fn language(&self) -> Option<&'static dyn Language> {
        adapters::language(&self.drafts.current()?.debug.as_ref()?.language)
    }

    /// 選んでいる構成の、いま出す欄を作り直す。
    fn show_language_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.language_fields = match (self.language(), self.drafts.current()) {
            (
                Some(language),
                Some(Draft {
                    debug: Some(target),
                    ..
                }),
            ) => language
                .fields()
                .iter()
                .filter(|field| language_fields::is_shown(field, language, &target.values))
                .map(|field| {
                    let value = target.values.get(field.key).cloned().unwrap_or_default();
                    LanguageField::new(field, value, Self::set_language_value, window, cx)
                })
                .collect(),
            _ => Vec::new(),
        };
    }

    /// 欄 `key` の値を覚える。空なら、覚えない。
    fn set_language_value(&mut self, key: &'static str, value: String, cx: &mut Context<Self>) {
        if let Some(target) = self
            .drafts
            .current_mut()
            .and_then(|draft| draft.debug.as_mut())
        {
            if value.is_empty() {
                target.values.remove(key);
            } else {
                target.values.insert(key.to_owned(), value);
            }
            cx.notify();
        }
    }

    /// 選ぶ欄で `value` を選んだ。出す欄が変わりうる。
    fn choose(
        &mut self,
        field: &'static Field,
        value: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_language_value(field.key, value.to_owned(), cx);
        self.show_language_fields(window, cx);
    }

    /// 構成の種類を `language` にする。`None` はコマンド。
    fn set_kind(
        &mut self,
        language: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(draft) = self.drafts.current() {
            let current = draft.debug.as_ref().map(|target| &*target.language);
            if current != language {
                let directory = draft.directory.trim();
                let found = self.debug_candidates.iter().find(|candidate| {
                    Some(&*candidate.target.language) == language
                        && candidate.directory == directory
                });
                self.drafts.set_kind(language, found);
            }
        }
        self.change(|_| {}, window, cx);
    }

    fn render_kind(&self, cx: &Context<Self>) -> AnyElement {
        let current = self.drafts.current().and_then(|draft| draft.debug.as_ref());
        let name: SharedString = match (current, self.language()) {
            (None, _) => command_label().into(),
            (Some(_), Some(language)) => language.name()().into(),
            // 新しい版のアプリで作った、知らない言語。
            (Some(target), None) => target.language.clone().into(),
        };
        let selected = current.map(|target| target.language.clone());
        let form = cx.entity().downgrade();
        Button::new("run-configuration-kind")
            .outline()
            // コマンドの欄と同じ名前で読み上げないよう、何の値かを付ける。
            .accessibility_label(format!("{}: {name}", kind_label()))
            .label(name)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let kinds = std::iter::once((None, command_label())).chain(
                    adapters::LANGUAGES
                        .iter()
                        .map(|language| (Some(language.id()), language.name()())),
                );
                kinds.fold(menu, |menu, (id, name)| {
                    let form = form.clone();
                    menu.item(
                        PopupMenuItem::new(name)
                            .checked(selected.as_deref() == id)
                            .on_click(move |_, window, cx| {
                                form.update(cx, |form, cx| form.set_kind(id, window, cx))
                                    .ok();
                            }),
                    )
                })
            })
            .into_any_element()
    }

    fn render_language_fields(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(target) = self.drafts.current().and_then(|draft| draft.debug.as_ref()) else {
            return Vec::new();
        };
        let muted = cx.theme().muted_foreground;
        self.language_fields
            .iter()
            .map(|item| {
                let field = item.field;
                let input = item.render(&target.values, Self::choose, cx);
                let hint = field.hint.map(|hint| hint());
                labeled((field.label)(), input, hint, muted).into_any_element()
            })
            .collect()
    }
}

/// 名前と説明を付けた欄。
fn labeled(label: &'static str, input: AnyElement, hint: Option<&'static str>, muted: Hsla) -> Div {
    v_flex()
        .gap_1()
        .text_sm()
        .child(label)
        .child(input)
        .when_some(hint, |this, hint| {
            this.child(div().text_xs().text_color(muted).child(hint))
        })
}

fn kind_label() -> &'static str {
    tr!("種類", "Type", "유형")
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .items_start()
                    .gap_4()
                    .h(px(380.))
                    .child(self.render_list(cx))
                    .child(self.render_fields(cx)),
            )
            .when_some(self.error.clone(), |this, error| {
                this.child(
                    div()
                        .id("run-configuration-error")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(error.clone())
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
    }
}

fn command_label() -> &'static str {
    tr!("コマンド", "Command", "명령")
}

/// 「追加」のメニュー。空の構成と、見つけたコマンドを、見つけたファイルごとに並べる。
fn add_menu(
    menu: PopupMenu,
    form: &WeakEntity<Form>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let menu = menu.scrollable(true).max_h(px(400.));
    let Some(entity) = form.upgrade() else {
        return menu;
    };
    let candidates = entity.read(cx).candidates.clone();
    if candidates.is_none() {
        // 見つけ終わったら、開いたままのメニューに出す。
        let mut is_waiting = true;
        cx.observe_in(&entity, window, move |menu, form, window, cx| {
            if is_waiting && form.read(cx).candidates.is_some() {
                is_waiting = false;
                let form = form.downgrade();
                menu.rebuild(window, cx, |menu, window, cx| {
                    add_menu(menu, &form, window, cx)
                });
            }
        })
        .detach();
    }
    let add = |label: String, change: Box<dyn Fn(&mut Drafts)>| {
        let form = form.clone();
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            form.update(cx, |form, cx| {
                form.change(&change, window, cx);
                form.focus_name(window, cx);
            })
            .ok();
        })
    };
    let mut menu = menu.item(add(
        tr!("空の構成", "Empty configuration", "빈 구성").into(),
        Box::new(Drafts::add),
    ));
    let Some(candidates) = candidates else {
        return menu.separator().label(tr!(
            "コマンドを探しています…",
            "Looking for commands…",
            "명령을 찾는 중…"
        ));
    };
    let mut source = None;
    for candidate in candidates.iter() {
        if source != Some(&candidate.source) {
            source = Some(&candidate.source);
            menu = menu.separator().label(candidate.source.label());
        }
        let label = candidate.command.clone();
        let candidate = candidate.clone();
        menu = menu.item(add(
            label,
            Box::new(move |drafts| drafts.add_candidate(&candidate)),
        ));
    }
    let mut language = None;
    for candidate in entity.read(cx).debug_candidates.iter() {
        let id = &*candidate.target.language;
        if language != Some(id) {
            language = Some(id);
            let name = adapters::language(id).map_or(id, |language| language.name()());
            menu = menu.separator().label(tr_format!(
                "デバッグ（{name}）",
                "Debug ({name})",
                "디버그({name})"
            ));
        }
        let label = candidate.name.clone();
        let candidate = candidate.clone();
        menu = menu.item(add(
            label,
            Box::new(move |drafts| drafts.add_debug_candidate(&candidate)),
        ));
    }
    menu
}

/// `configurations` を編集するダイアログを開く。1 つもなければ、新しい構成を足した状態で開く。
/// `detected` で見つけたコマンドを候補に出す。保存すると、編集した結果を `save` に渡す。
pub fn open(
    configurations: &RunConfigurations,
    detected: Task<Detected>,
    save: impl Fn(RunConfigurations, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let mut drafts = Drafts::new(configurations);
    if drafts.items.is_empty() {
        drafts.add();
    }
    let form = cx.new(|cx| Form::new(drafts, detected, Rc::new(save), window, cx));
    window.open_dialog(cx, {
        let form = form.clone();
        move |dialog, _, _| {
            let form = form.clone();
            let cancel = Button::new("cancel").label(tr!("キャンセル", "Cancel", "취소"));
            let save = Button::new("ok")
                .primary()
                .label(tr!("保存", "Save", "저장"));
            dialog
                .title(tr!("実行の構成", "Run configurations", "실행 구성"))
                .w(px(720.))
                // 書きかけを、外側のクリックで失わせない。
                .overlay_closable(false)
                .child(form.clone())
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().child(cancel))
                        .child(DialogAction::new().child(save)),
                )
                .on_ok(move |_, window, cx| form.update(cx, |form, cx| form.submit(window, cx)))
        }
    });
    // 開く前にフォーカスを移すと、閉じたときに戻る先がこの入力になってしまう。
    form.update(cx, |form, cx| form.focus_name(window, cx));
}

#[cfg(test)]
mod tests {
    use super::super::tests::configurations;
    use super::{Candidate, DebugCandidate, DebugTarget, Drafts};
    use crate::run_configurations::detection::Source;

    fn names(drafts: &Drafts) -> Vec<&str> {
        drafts.items.iter().map(|item| &*item.name).collect()
    }

    #[test]
    fn drafts_can_be_added_duplicated_moved_and_removed() {
        let mut drafts = Drafts::new(&configurations(&[("a", "1"), ("b", "2")]));
        drafts.duplicate();
        assert_eq!(names(&drafts), ["a", "a のコピー", "b"]);
        assert_eq!(drafts.selected, Some(1));
        drafts.selected = Some(0);
        drafts.duplicate();
        assert_eq!(names(&drafts), ["a", "a のコピー 2", "a のコピー", "b"]);

        drafts.move_by(1);
        assert_eq!(names(&drafts), ["a", "a のコピー", "a のコピー 2", "b"]);
        drafts.move_by(1);
        assert!(!drafts.can_move(1));
        drafts.move_by(1);
        assert_eq!(drafts.selected, Some(3));

        drafts.remove();
        assert_eq!(names(&drafts), ["a", "a のコピー", "b"]);
        assert_eq!(drafts.selected, Some(2));
        for _ in 0..3 {
            drafts.remove();
        }
        assert_eq!(drafts.selected, None);
        assert_eq!(drafts.finish().unwrap().selected(), None);
    }

    fn candidate(name: &str, command: &str, directory: &str) -> Candidate {
        Candidate {
            name: name.into(),
            command: command.into(),
            directory: directory.into(),
            source: Source::ShellScripts,
        }
    }

    #[test]
    fn a_found_command_fills_a_blank_draft_or_adds_one() {
        let dev = candidate("dev", "npm run dev", "web");
        let mut drafts = Drafts::new(&configurations(&[]));
        drafts.add();
        drafts.add_candidate(&dev);
        assert_eq!(names(&drafts), ["dev"]);
        drafts.add_candidate(&dev);
        assert_eq!(names(&drafts), ["dev", "dev 2"]);
        let saved = drafts.finish().unwrap();
        let added = saved.selected().unwrap();
        assert_eq!((&*added.command, &*added.directory), ("npm run dev", "web"));
    }

    #[test]
    fn completing_the_command_keeps_the_name_already_written() {
        let mut drafts = Drafts::new(&configurations(&[("a", "1")]));
        drafts.items[0].directory = "api".into();
        drafts.complete(&candidate("dev", "npm run dev", ""));
        let draft = drafts.current().unwrap();
        assert_eq!(
            (&*draft.name, &*draft.command, &*draft.directory),
            ("a", "npm run dev", "")
        );
    }

    #[test]
    fn choosing_a_kind_starts_from_what_was_found() {
        let found = DebugCandidate {
            name: "dev".into(),
            directory: String::new(),
            target: DebugTarget {
                language: "node".into(),
                values: [("mode".into(), "command".into())].into(),
            },
        };
        let mut drafts = Drafts::new(&configurations(&[("dev", "make")]));
        drafts.set_kind(Some("node"), Some(&found));
        assert_eq!(names(&drafts), ["dev"]);
        drafts.add();
        drafts.set_kind(Some("node"), Some(&found));
        assert_eq!(names(&drafts), ["dev", "dev 2"]);
        assert_eq!(drafts.current().unwrap().debug, Some(found.target));
        drafts.set_kind(Some("php"), None);
        let target = drafts.current().unwrap().debug.clone().unwrap();
        assert_eq!((&*target.language, target.values.len()), ("php", 0));
        drafts.set_kind(None, None);
        assert_eq!(drafts.current().unwrap().debug, None);
    }

    #[test]
    fn the_number_of_a_removed_configuration_is_not_reused() {
        let mut drafts = Drafts::new(&configurations(&[("a", "1")]));
        drafts.remove();
        drafts.add();
        assert_eq!(drafts.items[0].id, 1);
    }

    #[test]
    fn finishing_selects_the_broken_draft_and_tells_why() {
        let mut drafts = Drafts::new(&configurations(&[("a", "1"), ("b", " "), ("a ", "3")]));
        let error = |drafts: &mut Drafts| drafts.finish().unwrap_err();
        assert_eq!(error(&mut drafts), "コマンドを入れてください");
        assert_eq!(drafts.selected, Some(1));

        drafts.items[1].command = "2".into();
        assert_eq!(error(&mut drafts), "同じ名前の構成がほかにあります");
        assert_eq!(drafts.selected, Some(2));

        drafts.items[2].name = " ".into();
        assert_eq!(error(&mut drafts), "名前を入れてください");

        drafts.items[2].name = " c ".into();
        drafts.items[2].environment = "A".into();
        assert!(error(&mut drafts).contains("1 行目"));

        drafts.items[2].environment = "A=1".into();
        let saved = drafts.finish().unwrap();
        // 保存すると、ダイアログで選んでいたものを選ぶ。
        assert_eq!(saved.selected().unwrap().name, "c");
    }
}
