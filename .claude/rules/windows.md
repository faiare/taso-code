---
paths:
  - "src/main.rs"
  - "src/app.rs"
  - "src/windows.rs"
  - "src/windows/**"
  - "src/window_state.rs"
  - "src/welcome.rs"
  - "src/welcome/**"
  - "src/workbench.rs"
  - "src/appearance.rs"
---

# ウィンドウ

## 開閉

- ウィンドウは `src/windows.rs` の `open_welcome`・`open_project` だけで開く（中で `gpui_kit::open_window` を使う。直接呼ぶと `gpui-component` が要るルートビューが入らず、台帳にも載らない）。開閉の規則は次のとおりで、判断は `windows/registry.rs` の純粋なロジックに置いて単体テストする。
  - プロジェクトのウィンドウが開いたら、ウェルカム画面を閉じる。同じディレクトリがすでに開いていれば、そのウィンドウを前面に出す。
  - 最後のプロジェクトが閉じたらウェルカム画面を出す。プロジェクトなしでウェルカム画面が閉じたらアプリを終える。
  - 終了（メニュー・ショートカット・Dock）が決まった後は、ウィンドウが閉じても何もしない。
- ウィンドウを閉じるアクション（`CloseWindow`・`CloseProject`）は、アプリ全体ではなく各ウィンドウのルートのビュー（`Welcome`・`Workbench`）が受ける。そのためビューは開いたときに自分にフォーカスを置く。`cx.active_window()` で閉じる先を探さない（driver で操作するとウィンドウが前面に出ず、取れない）。
- 最近のプロジェクトは、ウェルカム画面からも Dock のメニュー（`windows/dock_menu.rs`）からも `windows::open_recent` で開く。開けなければ一覧から外し、返した文言を呼んだ側が見せる。
- Dock のメニューは `RecentProjectsStore` の変化に合わせて作り直す。GPUI は渡した項目のアクションを終了まで持ち続けるので、項目が変わったときだけ `set_dock_menu` を呼ぶ。Dock からは、アプリが背面のまま選ばれることがある。背面の間は `cx.active_window()` が取れないので、`cx.activate` で前面に出し、手前のウィンドウは `cx.window_stack()` で探す。

## 置き場所の復元

- プロジェクトのウィンドウは、プロジェクトごとに閉じたときの状態（通常・最大化・フルスクリーンと大きさ・位置）で開き直す。
  - 状態（`src/window_state.rs` の `WindowStateStore`）は、ウィンドウの境界が変わるたびに記録する。位置はディスプレイを原点にした座標で持ち、ディスプレイは UUID で覚える（`DisplayId` は再起動で変わる）。
  - 開くときの置き場所は `windows/placement.rs` の純粋なロジックで決めて単体テストする。覚えたディスプレイがなければ前面のウィンドウのディスプレイ（なければメイン）に移し、どの場合も見える範囲（`visible_bounds`）に大きさと位置を詰める。覚えた状態がなければそのディスプレイの中央に置き、開いているウィンドウと左上が重なればずらす。最後のプロジェクトを閉じて戻るウェルカム画面は、そのプロジェクトのディスプレイに出す。
  - 起動中のディスプレイの抜き差し・ズーム・フルスクリーンの Space は OS に任せ、自前で追わない。

## 外観

- テーマのライト・ダークは OS の外観に合わせ、起動中の切り替えにも追従する（`src/appearance.rs`。ウィンドウを開くときに呼ぶ）。アプリ側のテーマ設定はまだない。
- プロジェクトのウィンドウは gpui-kit の `TitleBar` を使い、タイトルバーは `Workbench` が描く（`windows::open_project` で `TitleBar::title_bar_options()` を渡す）。
