//! 前面のファイルの構造（シンボルの一覧）を出して、選んだ所へ移動する。
//!
//! 一覧はここで持ち、描くのはウィンドウ（`Workbench` と `FileWindow`）。エディタの中に描くと、
//! 一覧の入力欄に、エディタのキーが効いてしまう。

use anyhow::{Result, anyhow};
use gpui_kit::{
    AnyView, App, AppContext as _, Context, Entity, FocusHandle, Subscription, Task, Window,
    actions,
};

use super::{EditorTabs, OpenFile};
use crate::assist::{AssistLanguage, structure};
use crate::file_ops::display_name;
use crate::file_structure::{FileStructure, FileStructureEvent};
use crate::file_symbols::FileSymbols;
use crate::localization::tr;
use crate::lsp::LanguageServers;
use crate::notifications::Notice;

actions!(
    file_structure,
    [
        /// 前面のファイルのシンボルを一覧で出す。プロジェクトと単体のファイルのウィンドウが受ける。
        ShowStructure
    ]
);

/// シンボルや移動する先を尋ねる言語サーバー。
pub enum SymbolServers {
    Available(Entity<LanguageServers>),
    /// 制限モードなので使わない。
    Restricted,
    /// 単体のファイルのウィンドウなので、ない。
    WithoutProject,
}

/// 重ねて出している一覧（ファイルの構造か、移動する先の候補）。
pub(super) struct OpenStructure {
    view: AnyView,
    /// 閉じたときにフォーカスを戻すところ。
    previous: Option<FocusHandle>,
    _events: Subscription,
}

impl EditorTabs {
    /// 前面のファイルのシンボルを一覧で出す。開いていれば、出し直す。
    pub fn show_structure(
        &mut self,
        servers: SymbolServers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.active_file().filter(|file| file.shows_editor()) else {
            cx.emit(Notice::info(tr!(
                "ファイルの構造は、ファイルをエディタで開いているときに表示できます",
                "The file structure is available when a file is open in the editor",
                "파일 구조는 파일이 편집기에 열려 있을 때 표시할 수 있습니다"
            )));
            return;
        };
        let editor = file.state.clone();
        let name = display_name(&file.path);
        let cursor = editor.read(cx).cursor_position();
        let symbols = symbols_of(file, servers, cx);
        let previous = self.focus_under_overlay(window, cx);
        let view = cx.new(|cx| FileStructure::new(name, cursor, symbols, window, cx));
        let events = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
            this.close_structure(window, cx);
            if let FileStructureEvent::Chosen(position) = event
                && let Some(at) = this.position_of(&editor)
            {
                // ほかのパネルやメニューから出したときも、エディタに移る。
                this.activate(at, window, cx);
                this.go_to(*position, window, cx);
            }
        });
        self.show_overlay(view.into(), previous, events, cx);
    }

    /// 重ねて出す一覧を作る前に呼び、閉じたときにフォーカスを戻すところを得る。
    pub(super) fn focus_under_overlay(&mut self, window: &Window, cx: &App) -> Option<FocusHandle> {
        match self.structure.take() {
            Some(open) => open.previous,
            None => window.focused(cx),
        }
    }

    pub(super) fn show_overlay(
        &mut self,
        view: AnyView,
        previous: Option<FocusHandle>,
        events: Subscription,
        cx: &mut Context<Self>,
    ) {
        self.structure = Some(OpenStructure {
            view,
            previous,
            _events: events,
        });
        cx.notify();
    }

    /// 開いている一覧。ウィンドウが、ほかのすべての上に重ねて描く。
    pub fn structure(&self) -> Option<AnyView> {
        self.structure.as_ref().map(|open| open.view.clone())
    }

    /// 一覧を閉じて、フォーカスを戻す。開いていなければ `false`。
    pub fn close_structure(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(open) = self.structure.take() else {
            return false;
        };
        open.previous
            .unwrap_or_else(|| self.focus_handle.clone())
            .focus(window, cx);
        cx.notify();
        true
    }
}

/// `file` のシンボル。得られなければ、答えは理由のエラーになる。
fn symbols_of(file: &OpenFile, servers: SymbolServers, cx: &mut App) -> Task<Result<FileSymbols>> {
    let unavailable = |reason: &'static str| Task::ready(Err(anyhow!(reason)));
    if file.light {
        return unavailable(tr!(
            "ファイルが大きいので、シンボルを調べません",
            "This file is too large to look for symbols",
            "파일이 커서 기호를 찾지 않습니다"
        ));
    }
    if let Some(language) = AssistLanguage::of(file.language) {
        let text = file.state.read(cx).text().clone();
        return cx.background_spawn(async move {
            let symbols = structure::symbols(&text.to_string(), language);
            Ok(FileSymbols { text, symbols })
        });
    }
    match servers {
        SymbolServers::Available(servers) => servers.update(cx, |_, cx| {
            LanguageServers::symbols_in(file.state.clone(), cx)
        }),
        SymbolServers::Restricted => unavailable(tr!(
            "制限モードでは言語サーバーを使えないので、シンボルを調べられません",
            "Symbols aren't available because language servers can't run in restricted mode",
            "제한 모드에서는 언어 서버를 사용할 수 없어 기호를 찾을 수 없습니다"
        )),
        SymbolServers::WithoutProject => unavailable(tr!(
            "シンボルを調べるには、このファイルのあるディレクトリをプロジェクトとして開いてください",
            "To see symbols, open the directory of this file as a project",
            "기호를 보려면 이 파일이 있는 디렉터리를 프로젝트로 여세요"
        )),
    }
}
