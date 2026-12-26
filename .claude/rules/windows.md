---
paths:
  - "src/main.rs"
  - "src/app.rs"
  - "src/windows.rs"
  - "src/windows/**"
  - "src/window_state.rs"
  - "src/window_closing.rs"
  - "src/file_window.rs"
  - "src/command_line_tool.rs"
  - "src/command_line_tool/**"
  - "macos/taso"
  - "src/welcome.rs"
  - "src/welcome/**"
  - "src/workbench.rs"
  - "src/appearance.rs"
---

# ウィンドウ

## 開閉

- ウィンドウは `src/windows.rs` の `open_welcome`・`open_project`・`open_paths` と、設定の `windows/settings_window.rs` だけで開く（中で `gpui_kit::open_window` を使う。直接呼ぶと `gpui-component` が要るルートビューが入らず、台帳にも載らない）。開閉の規則は次のとおりで、判断は `windows/registry.rs` の純粋なロジックに置いて単体テストする。
  - プロジェクトかファイルのウィンドウが開いたら、ウェルカム画面を閉じる。同じディレクトリがすでに開いていれば、そのウィンドウを前面に出す。
  - 最後のプロジェクトかファイルのウィンドウが閉じたらウェルカム画面を出す。何も開かずにウェルカム画面が閉じたらアプリを終える。
  - 終了（メニュー・ショートカット・Dock）が決まった後は、ウィンドウが閉じても何もしない。
  - 設定のウィンドウは 1 つだけで、台帳に載せない（開いていても、上の判断では数えない）。
- 設定のウィンドウは、アプリのほかのウィンドウより手前に保つ（`windows/settings_window.rs`。OS の呼び出しは `windows/stacking.rs` だけに置く）。アプリが背面に回っている間は、OS が隠す。
  - ほかのウィンドウのダイアログとファイルを選ぶ画面は、覆わないよう、出ている間だけ設定を後ろに置く。そのため、ルートのビューは開くときに `windows::uncover_dialogs` を呼び、ファイルやディレクトリは `cx.prompt_for_paths` でなく `windows::choose_paths` で選ばせる。
- ウィンドウを閉じるアクション（`CloseWindow`・`CloseProject`）は、アプリ全体ではなく各ウィンドウのルートのビュー（`Welcome`・`Workbench`・`FileWindow`・`SettingsView`）が受ける。そのためビューは開いたときに自分にフォーカスを置く。`cx.active_window()` で閉じる先を探さない（driver で操作するとウィンドウが前面に出ず、取れない）。
- エディタのあるウィンドウ（`Workbench`・`FileWindow`）は、`windows.rs` の `views` に載せ（終了の前の保存と確認に使う）、閉じる処理は `src/window_closing.rs` に任せる。
- パスから開くもの（「ファイルを開く…」・起動の引数・Finder と `taso` から届く URL）は、`windows::open_paths` に渡す（`windows/open_paths.rs`。前のものが開くのを待って 1 つずつ開く。ウィンドウは頼んでから開くまでに間があり、並行して開くと同じウィンドウが 2 つできる）。
- 最近のプロジェクトは、ウェルカム画面からも Dock のメニュー（`windows/dock_menu.rs`）からも `windows::open_recent` で開く。開けなければ一覧から外し、返した文言を呼んだ側が見せる。
- Dock のメニューは `RecentProjectsStore` の変化に合わせて作り直す。GPUI は渡した項目のアクションを終了まで持ち続けるので、項目が変わったときだけ `set_dock_menu` を呼ぶ。Dock からは、アプリが背面のまま選ばれることがある。背面の間は `cx.active_window()` が取れないので、`cx.activate` で前面に出し、手前のウィンドウは `cx.window_stack()` で探す。

## ファイルのウィンドウ

- `src/file_window.rs` の `FileWindow` は、プロジェクトを開かずにファイルを編集するウィンドウ。`EditorTabs`（`with_root` を呼ばない）とステータスバーだけを持つ。プログラムを実行する機能を足さない（信頼を尋ねないため）。
  - 単体のファイルは 1 つのウィンドウのタブにまとめる。開いているプロジェクトの中のファイルは、そのプロジェクト（入れ子なら最も深いもの）のウィンドウで開く（`windows/files.rs`）。
  - 最近のプロジェクト・セッションには載せない。ウィンドウの状態は `FileWindowStateStore` に 1 つだけ覚える。
  - 外での変更は、開いているファイルを 1 つずつ見張って知る（ディレクトリを見張ると、ホームディレクトリなどでは関係のない変更で起こされ続ける）。

## コマンドラインツールと Finder

- `taso` コマンドの中身は `macos/taso`（アプリに同梱するシェルスクリプト）で、パスを確かめて絶対パスにし、`open -a` でアプリに渡す。起動中のアプリに渡すのも、2 つ目を起動しないのも、macOS に任せる（自前のソケットを作らない）。アプリは `main.rs` の `on_open_urls` で受け、`windows::launch` に渡す。起動が終わる前にも届く。
- 入れるときは `src/command_line_tool.rs` が `~/.taso/bin/taso` にシンボリックリンクだけを作る。シェルの設定は書き換えない。テストは `Setup` で置き場所を差し替え、本物の `~/.taso` に触れない。

## 置き場所の復元

- プロジェクトのウィンドウは、プロジェクトごとに閉じたときの状態（通常・最大化・フルスクリーンと大きさ・位置）で開き直す。
  - 状態（`src/window_state.rs` の `WindowStateStore`）は、ウィンドウの境界が変わるたびに記録する。位置はディスプレイを原点にした座標で持ち、ディスプレイは UUID で覚える（`DisplayId` は再起動で変わる）。
  - 開くときの置き場所は `windows/placement.rs` の純粋なロジックで決めて単体テストする。覚えたディスプレイがなければ前面のウィンドウのディスプレイ（なければメイン）に移し、どの場合も見える範囲（`visible_bounds`）に大きさと位置を詰める。覚えた状態がなければそのディスプレイの中央に置き、開いているウィンドウと左上が重なればずらす。最後のプロジェクトを閉じて戻るウェルカム画面は、そのプロジェクトのディスプレイに出す。
  - 起動中のディスプレイの抜き差し・ズーム・フルスクリーンの Space は OS に任せ、自前で追わない。

## 外観

- テーマ・配色・フォントは設定（`settings.md`）で決まり、`src/appearance.rs` が当てる。テーマが「システムに合わせる」の間は、起動中の OS の切り替えにも追従する（`follow_system` をウィンドウを開くときに呼ぶ）。
- プロジェクトのウィンドウは gpui-kit の `TitleBar` を使い、タイトルバーは `Workbench` が描く（`windows::open_project` で `TitleBar::title_bar_options()` を渡す）。
