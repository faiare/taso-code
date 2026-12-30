//! カーソルの位置の名前の、実装か型定義へ移動する。
//!
//! 尋ね方と移り方は、定義へ移動と同じ（`lsp/definitions.rs`）。候補が 2 つ以上あれば選ばせる。

use gpui_kit::component::input::EditorState;
use gpui_kit::{AppContext as _, Context, Entity, WeakEntity, Window, actions};

use super::{EditorTabs, SymbolServers};
use crate::localization::tr;
use crate::lsp::{Goto, LanguageServers, Place};
use crate::notifications::Notice;
use crate::place_picker::{Candidate, PlacePicker, PlacePickerEvent};

actions!(
    places,
    [
        /// カーソルの位置の名前の実装へ移動する。プロジェクトと単体のファイルのウィンドウが受ける。
        GoToImplementation,
        /// カーソルの位置の名前の型の定義へ移動する。同じウィンドウが受ける。
        GoToTypeDefinition
    ]
);

fn not_found(goto: Goto) -> Notice {
    Notice::info(match goto {
        Goto::Definition => tr!(
            "カーソルの位置の名前の宣言が見つかりません",
            "No declaration found for the name at the caret",
            "커서 위치에 있는 이름의 선언을 찾을 수 없습니다"
        ),
        Goto::Implementation => tr!(
            "カーソルの位置の名前の実装が見つかりません",
            "No implementations found for the name at the caret",
            "커서 위치에 있는 이름의 구현을 찾을 수 없습니다"
        ),
        Goto::TypeDefinition => tr!(
            "カーソルの位置の名前の型定義が見つかりません",
            "No type definition found for the name at the caret",
            "커서 위치에 있는 이름의 타입 정의를 찾을 수 없습니다"
        ),
    })
}

impl EditorTabs {
    /// 前面のエディタのカーソルの位置の名前の、`goto` へ移動する。
    pub fn go_to_place(
        &mut self,
        goto: Goto,
        servers: SymbolServers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.active_editor().cloned() else {
            return;
        };
        let servers = match servers {
            SymbolServers::Available(servers) => servers,
            SymbolServers::Restricted => {
                cx.emit(Notice::info(tr!(
                    "制限モードでは言語サーバーを使えないので、移動する先を調べられません",
                    "Navigation isn't available because language servers can't run in restricted mode",
                    "제한 모드에서는 언어 서버를 사용할 수 없어 이동할 위치를 찾을 수 없습니다"
                )));
                return;
            }
            SymbolServers::WithoutProject => {
                cx.emit(Notice::info(tr!(
                    "移動する先を調べるには、このファイルのあるディレクトリをプロジェクトとして開いてください",
                    "To navigate, open the directory of this file as a project",
                    "이동할 위치를 찾으려면 이 파일이 있는 디렉터리를 프로젝트로 여세요"
                )));
                return;
            }
        };
        let found = servers.update(cx, |servers, cx| servers.find_places(goto, &state, cx));
        let editor = state.clone();
        // 待つ間に持ち続けると、アプリを終えるときにサーバーを止められない。
        let servers = servers.downgrade();
        self.follow(
            &state,
            async move { Some(found.await) },
            window,
            cx,
            move |this, found, window, cx| match found {
                Ok(places) => this.arrive_at_places(goto, places, &editor, servers, window, cx),
                Err(error) => cx.emit(Notice::info(format!("{error:#}"))),
            },
        );
    }

    fn arrive_at_places(
        &mut self,
        goto: Goto,
        mut places: Vec<Place>,
        state: &Entity<EditorState>,
        servers: WeakEntity<LanguageServers>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if places.len() < 2 {
            match places.pop() {
                Some(place) => {
                    servers
                        .update(cx, |servers, cx| servers.open_place(place, state, cx))
                        .ok();
                }
                None => cx.emit(not_found(goto)),
            }
            return;
        }
        let places: Vec<_> = places
            .into_iter()
            .map(|place| {
                let open_text = self
                    .editors()
                    .find(|(path, _)| *path == place.path)
                    .map(|(_, editor)| editor.read(cx).text().clone());
                (place, open_text)
            })
            .collect();
        let root = self.root.clone();
        let candidates = cx.background_spawn(async move {
            places
                .into_iter()
                .map(|(place, text)| Candidate::new(place, text, root.as_deref()))
                .collect()
        });
        let editor = state.clone();
        self.follow(
            state,
            async move { Some(candidates.await) },
            window,
            cx,
            move |this, candidates, window, cx| {
                this.pick_place(candidates, editor, servers, window, cx);
            },
        );
    }

    fn pick_place(
        &mut self,
        candidates: Vec<Candidate>,
        editor: Entity<EditorState>,
        servers: WeakEntity<LanguageServers>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = self.focus_under_overlay(window, cx);
        let view = cx.new(|cx| PlacePicker::new(candidates, window, cx));
        let events = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
            this.close_structure(window, cx);
            if let PlacePickerEvent::Chosen(place) = event
                && this.active_editor() == Some(&editor)
            {
                servers
                    .update(cx, |servers, cx| {
                        servers.open_place(place.clone(), &editor, cx);
                    })
                    .ok();
            }
        });
        self.show_overlay(view.into(), previous, events, cx);
    }
}
