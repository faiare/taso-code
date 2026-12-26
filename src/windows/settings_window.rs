//! 設定のウィンドウの開閉。アプリに 1 つだけ開く。
//!
//! 「開いているもの」には数えない。最後のプロジェクトを閉じればウェルカム画面に戻り、
//! ウェルカム画面を閉じれば、設定が開いていてもアプリを終える（`registry` に載せない）。
//!
//! 開いている間は、アプリのほかのウィンドウより手前に保つ（エディタをクリックしても裏に回らない）。
//! ただし、ほかのウィンドウのダイアログや、ファイルを選ぶ画面が出ている間は、覆わないよう後ろに置く。

use std::collections::HashSet;
use std::path::PathBuf;

use futures::channel::oneshot::Canceled;
use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    App, AppContext as _, BorrowAppContext as _, Context, FocusHandle, PathPromptOptions, Task,
    Window, WindowId, px, size,
};

use super::placement::{self, WindowSizes};
use super::{
    Windows, activate, active_display, displays, handle, retitle_with_language, stacking,
    window_options,
};
use crate::appearance;
use crate::localization::tr;
use crate::settings::view::SettingsView;

const SIZES: WindowSizes = WindowSizes {
    initial: size(px(840.), px(600.)),
    min: size(px(560.), px(360.)),
};

/// 設定のウィンドウの状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Closed,
    /// 頼んでから開くまでの間。続けて頼まれても、2 つ目を開かない。
    Opening,
    Open(WindowId),
}

/// いま、設定のウィンドウで覆ってはいけないもの。
#[derive(Debug, Default)]
pub struct Uncovered {
    /// ダイアログを出しているウィンドウ。
    dialogs: HashSet<WindowId>,
    /// 出ている、ファイルを選ぶ画面の数。
    choosers: usize,
}

impl Uncovered {
    fn is_empty(&self) -> bool {
        self.dialogs.is_empty() && self.choosers == 0
    }
}

/// 設定のウィンドウを開く。開いていれば前面に出す。
pub fn open(cx: &mut App) {
    match cx.global::<Windows>().settings {
        State::Open(window) => activate(window, cx),
        State::Opening => {}
        State::Closed => {
            cx.global_mut::<Windows>().settings = State::Opening;
            let placement = placement::place(None, &displays(cx), active_display(cx), SIZES, &[]);
            let mut options = window_options(&title(), placement, SIZES.min);
            // 重なり方を決めてから見せる。見せた後に決めると、フルスクリーンの Space から外へ出る。
            options.show = false;
            let opening = gpui_kit::open_window(options, cx, |window, cx| {
                cx.global_mut::<Windows>().settings =
                    State::Open(window.window_handle().window_id());
                stacking::prepare(window);
                restack(None, cx);
                window.activate_window();
                appearance::follow_system(window, cx);
                cx.new(|cx| {
                    retitle_with_language(title, window, cx);
                    SettingsView::new(window, cx)
                })
            });
            cx.spawn(async move |cx| {
                if let Err(error) = opening.await {
                    eprintln!("設定のウィンドウを開けません: {error:#}");
                    cx.update(|cx| cx.global_mut::<Windows>().settings = State::Closed);
                }
            })
            .detach();
        }
    }
}

fn title() -> String {
    tr!("設定", "Settings", "설정").to_owned()
}

/// `window` が閉じた。設定のウィンドウなら、次に頼まれたときに開き直す。
pub fn closed(window: WindowId, cx: &mut App) {
    let settings = &mut cx.global_mut::<Windows>().settings;
    if *settings == State::Open(window) {
        *settings = State::Closed;
    }
    set_dialog_open(window, false, false, cx);
}

/// `focus` をルートに持つビューのウィンドウで、ダイアログが出ている間、設定のウィンドウを後ろに置く。
///
/// 部品はダイアログの開閉を知らせない。開くとフォーカスがビューの外のダイアログへ移り、閉じると
/// 戻るので、それで知る。
pub fn uncover_dialogs<V: 'static>(focus: &FocusHandle, window: &mut Window, cx: &mut Context<V>) {
    fn check<V>(_: &mut V, window: &mut Window, cx: &mut Context<V>) {
        let id = window.window_handle().window_id();
        let is_open = window.has_active_dialog(cx);
        set_dialog_open(id, is_open, window.is_window_active(), cx);
    }
    // 最初に描く前に開くダイアログ（信頼の確認）では、フォーカスが移らない。
    cx.defer_in(window, check);
    cx.on_focus_in(focus, window, check).detach();
    cx.on_focus_out(focus, window, |view, _, window, cx| check(view, window, cx))
        .detach();
    cx.observe_window_activation(window, check).detach();
}

fn set_dialog_open(window: WindowId, is_open: bool, is_active: bool, cx: &mut App) {
    let Some(windows) = cx.try_global::<Windows>() else {
        return;
    };
    let changed = windows.uncovered.dialogs.contains(&window) != is_open;
    if changed {
        let dialogs = &mut cx.global_mut::<Windows>().uncovered.dialogs;
        if is_open {
            dialogs.insert(window);
        } else {
            dialogs.remove(&window);
        }
    }
    // 設定をクリックして前に出した後は、ダイアログのウィンドウに戻るまで、後ろに置き直さない。
    if changed || (is_open && is_active) {
        restack(is_open.then_some(window), cx);
    }
}

/// `App::prompt_for_paths` と同じ。選んでいる間、設定のウィンドウで覆わない。
/// 選び終わったことを知るため、返した `Task` は最後まで待つ。
pub fn choose_paths(
    options: PathPromptOptions,
    cx: &mut App,
) -> Task<Result<anyhow::Result<Option<Vec<PathBuf>>>, Canceled>> {
    fn count(change: impl FnOnce(&mut usize), cx: &mut App) {
        if cx.has_global::<Windows>() {
            cx.update_global::<Windows, _>(|windows, _| change(&mut windows.uncovered.choosers));
            restack(None, cx);
        }
    }
    count(|choosers| *choosers += 1, cx);
    let selection = cx.prompt_for_paths(options);
    cx.spawn(async move |cx| {
        let selection = selection.await;
        cx.update(|cx| count(|choosers| *choosers -= 1, cx));
        selection
    })
}

/// 設定のウィンドウを手前に保つか。
pub fn floats(cx: &App) -> bool {
    cx.global::<Windows>().uncovered.is_empty()
}

/// 設定のウィンドウの重なり方を、いまの状態に合わせる。後ろに置くなら、`behind` のすぐ後ろにする。
fn restack(behind: Option<WindowId>, cx: &mut App) {
    // ウィンドウの更新の中から呼ばれる。その間は、そのウィンドウを読めない。
    cx.defer(move |cx| {
        let State::Open(settings) = cx.global::<Windows>().settings else {
            return;
        };
        let floats = floats(cx);
        let behind = behind
            .and_then(|window| handle(window, cx))
            .and_then(|window| {
                window
                    .update(cx, |_, window, _| stacking::number(window))
                    .ok()?
            });
        if let Some(settings) = handle(settings, cx) {
            settings
                .update(cx, |_, window, _| {
                    if floats {
                        stacking::float(window);
                    } else {
                        stacking::lower(window, behind);
                    }
                })
                .ok();
        }
    });
}
