# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## プロジェクトの現状と目標

- 現状: `gpui-kit`（GPUI と UI コンポーネント集 `gpui-component` をまとめたクレート）で作った、JetBrains 系 IDE に倣う画面がある。起動するとウェルカム画面（プロジェクトを開く・Git でクローンする入口と最近のプロジェクト）が出て、プロジェクトを開くと画面の骨組み（タイトルバー、左右のアイコンストリップ、左・中央・右のペイン、下パネル、ステータスバー）のウィンドウになる。ツールウィンドウのうち中身があるのはプロジェクトのファイルツリー（Git の状態の表示・ファイルの作成や移動などの操作を含む）と Git（ブランチとタグの一覧・グラフ付きのログ・絞り込みと検索・コミットの詳細・コミットしていない変更の一覧とステージ・ファイルごとの履歴）・ターミナル・通知（出した知らせの一覧）で、「問題」だけがサンプル。タイトルバーには現在のブランチと、そのメニュー（プル・プッシュ・ブランチの操作など）を出す。中央のペインはタブで開くエディタ（ハイライト・自動保存、言語サーバーによる診断・補完・ホバー・定義へ移動）と、ファイルの新旧の比較。下パネルのターミナルもタブで開く。言語サーバーは rust-analyzer、TypeScript 7 の `tsc --lsp`、vtsls（TypeScript 6 以前）、HTML・CSS・JSON（vscode-langservers-extracted）、Intelephense、Phpactor、Laravel LSP（公式の `laravel/lsp`）。信頼していないプロジェクトは制限モードで開く。Rust edition 2024。
- 目標: GPUI ベースの超軽量 IDE。予定している主要機能は次の 3 つ。
  - ファイルツリー
  - Git ツリー（変更ファイル・ステータスの表示）
  - ファイルの閲覧・編集（LSP 連動）
- 「超軽量」が設計上の最優先事項。依存クレートの追加は、起動時間・バイナリサイズ・メモリへの影響を考えてから行う。

## コマンド

```sh
cargo build                 # ビルド
cargo run                   # 起動（ウェルカム画面から始まる）
cargo run -- <ディレクトリ>   # ウェルカム画面を出さずに、指定したディレクトリをプロジェクトとして開く
cargo test                  # 全テスト
cargo test <名前の一部>      # 名前でテストを絞り込んで実行（`cargo test e2e` でアプリ全体を通すシナリオだけ）
cargo perf                  # 起動したアプリの RSS と CPU の退行テスト（`-- --nocapture` で実測値を表示）
cargo clippy --all-targets --all-features -- -D warnings  # lint（警告もエラー扱い）
cargo fmt                   # 整形
./macos/bundle.sh           # release ビルドから macOS のアプリ（target/release/Taso Code.app）を組み立てる
```

- macOS でビルドするには Xcode が要る。Metal Toolchain は要らない（`gpui-kit` が GPUI の `runtime_shaders` を有効にしていて、シェーダーは起動時にコンパイルされる）。
- ビルドには Zig 0.17 も要る。ターミナルの `libghostty-vt` が Ghostty の libghostty-vt をビルドして静的に組み込むため。crates.io の版は Zig 0.15 を求めるので、上流のコミットに `rev` で固定している。上げるときは、その版が求める Zig を確かめる。
- GPUI は `gpui-kit` 経由でだけ使う（`gpui`・`gpui_platform` を直接依存に加えず、`gpui_kit::*` から import する）。`gpui-kit` は既定フィーチャーを切り、`gpui-pre`・`component`・`assets` だけを有効にしている。`x11`・`web-threads` は Linux・wasm 向けなので入れていない。
- 起動時は `gpui_kit::application().with_assets(assets::Assets).with_quit_mode(QuitMode::Explicit)` の中で `app::init`（`src/app.rs`。部品・キーの割り当て・保存した状態を決まった順に用意する）を呼び、最後に `windows::open_welcome` か `windows::open_project` でウィンドウを開く。初期化を足すときは `main` でなく `app::init` に足す（E2E のテストも同じ手順を通すため）。アセットがないとアイコンが描かれない。
- テストは `test-support` を足した `gpui-kit` の dev-dependency で書く。dev-dependency のバージョンとフィーチャーは、通常の依存と揃える。テストでは `RecentProjectsStore::init_with_file`・`TrustStore::init_with_file`・`WindowStateStore::init_with_file`・`PaneStateStore::init_with_file`・`SessionStore::init_with_file` を使い、利用者のデータディレクトリに書かない。プロジェクトのウィンドウを操作するテストは、開く前にそのディレクトリを信頼しておく（信頼の確認ダイアログがアクションを受けてしまう）。シェルを動かすテストは `/bin/sh` を起動し（利用者のシェルの設定を読まない）、PTY を読むスレッドから起こされるので、最初に `allow_parking` を呼ぶ。ファイルの見張りも別のスレッドから届くので、`file_watcher::init` を呼ばなければ動かない。見張りそのものを確かめるテストだけが、`allow_parking` とあわせて呼ぶ（ほかは `files_changed` に `FileChanges::of` を渡す）。ゴミ箱への移動は利用者のゴミ箱に入るので、テストで実行しない（作成・コピーの取り消しもゴミ箱に移す）。Git のテストは `git::test_repo` で一時ディレクトリにリポジトリを作る（利用者の Git の設定を読まない）。
- アプリ全体を通すシナリオ（E2E）は `src/e2e/` に置く（lib に分けず、同じテストのバイナリに入れる）。`e2e::start` が一時ディレクトリと `/bin/sh` で `app::init` を呼び、見張り・git・シェルは本物を動かす。操作はクリック・キー・文字入力で行い、結果は固定の時間でなく `wait_for` で待つ。ほかのテストで、別のスレッドやプロセスの結果を待つときは `test_wait::wait_until` を使う（回数で打ち切ると、負荷が高いときに失敗する）。部品の中で確かめられることは、その部品のテストに書く。
- RSS と CPU の退行テストは `tests/perf/`（macOS だけ）。最適化したビルド（`perf` プロファイルとフィーチャー）のアプリを driver で操作し、外から測る。
  - CPU は時間でなく命令数で比べる。上限は `BUDGETS` で、実測の最大に CPU は 1〜2 割、RSS は 5% ほどを足した値。意図した変更で超えたときだけ、実測し直して上げる。
  - ウィンドウが出るが、フォーカスは奪わない。並行して 2 つ動かさない。driver の `wait` は描画を進めることがあるので、アイドルの計測では使わない。
  - ウィンドウが隠れていると描画が省かれ、描き直しの繰り返しを見逃す。それは `src/e2e/idle.rs` が、タイマーと次のフレームを待つ処理が残らない（前面のウィンドウでは、ステータスバーの計測だけが残る）ことで確かめる。
- 起動中のアプリを操作・撮影するときは、`driver` フィーチャーを付けて gpui-kit の driver を使う（`GPUI_KIT_DRIVER=stdin cargo run --features driver < 手順のファイル`）。driver の `drag` コマンドではペインの境界がつかめないので、境界は `move`・`down`・`move`・`up` に分けて動かす。
- release のビルドは `strip`・fat LTO にしている（バイナリの大きさのため）。
- アプリのアイコンは `macos/app-icon.svg` だけを正とし、`.icns` はリポジトリに置かない（`macos/bundle.sh` が macOS 標準の `sips`・`iconutil` で毎回作る）。アプリにアイコンが付くのはバンドルから起動したときだけで、`cargo run` では付かない。
- lint の設定は `Cargo.toml` の `[lints]`（clippy は `pedantic` まで有効）、整形の設定は `rustfmt.toml` に置く。
- CI は、共通の手順（`.github/workflows/check.yml`。fmt・clippy・`cargo test`）を 2 つの workflow から呼ぶ。
  - `ci.yml`（Linux）は、PR と main へのプッシュで動く。`macos.yml`（macOS）は、main へのプッシュ、`macos` ラベルの付いた PR、手動の実行（`gh workflow run macos.yml --ref <ブランチ>`）で動く。macOS だけのコード（`cfg(target_os = "macos")`・ファイルの見張り・ゴミ箱など）を変える PR には、`macos` ラベルを付ける。
  - アプリは macOS だけに対応しているが、テストは Linux でも通るようにする。キーや表示が OS で違うところは、期待値を `cfg!` で分ける。
  - `cargo perf` は、上限が手元の実測値でウィンドウも要るので、CI では動かさない。Zig の版を上げるときは、workflow の版と OS ごとのハッシュも揃える。Action はコミットの SHA で固定する。
- `.claude/settings.json` の hook が、`.rs` を編集するたびに rustfmt を実行し、Rust の未コミットの変更があれば応答の終了時に `cargo fmt --check` を実行する（失敗すると Claude は止まらずに修正を続ける）。clippy はコミット前のフック `.githooks/pre-commit` が fmt とあわせて実行する。クローンした後に一度 `git config core.hooksPath .githooks` で有効にする。

## コーディングスタイル

- SOLID 原則に従う。特に単一責任（1 つの型・モジュールが変わる理由は 1 つ）と依存性逆転（UI 層は Git・LSP・ファイルシステムの具体実装ではなく trait に依存する）を重視する。
- YAGNI を守る。いま必要な機能だけを実装し、将来の拡張を見越した抽象化・設定項目・汎用化を先回りで入れない。抽象化は 2 つ目の具体的な使い道が現れてから導入する。
- SOLID と YAGNI がぶつかるときは YAGNI を優先する。差し替え先が 1 つしかない trait は作らない。

## アーキテクチャ

- `src/main.rs` は起動だけを受け持つ。
- ウィンドウは `src/windows.rs` の `open_welcome`・`open_project` だけで開く（中で `gpui_kit::open_window` を使う。直接呼ぶと `gpui-component` が要るルートビューが入らず、台帳にも載らない）。開閉の規則は次のとおりで、判断は `windows/registry.rs` の純粋なロジックに置いて単体テストする。
  - プロジェクトのウィンドウが開いたら、ウェルカム画面を閉じる。同じディレクトリがすでに開いていれば、そのウィンドウを前面に出す。
  - 最後のプロジェクトが閉じたらウェルカム画面を出す。プロジェクトなしでウェルカム画面が閉じたらアプリを終える。
  - 終了（メニュー・ショートカット・Dock）が決まった後は、ウィンドウが閉じても何もしない。
- アクションやダイアログのボタンは、そのウィンドウの更新の中で届く。その間に同じウィンドウの `handle.update` は失敗するので、ウィンドウをまたぐ処理は `cx.defer` で更新の外に出す。
- ウィンドウを閉じるアクション（`CloseWindow`・`CloseProject`）は、アプリ全体ではなく各ウィンドウのルートのビュー（`Welcome`・`Workbench`）が受ける。そのためビューは開いたときに自分にフォーカスを置く。`cx.active_window()` で閉じる先を探さない（driver で操作するとウィンドウが前面に出ず、取れない）。
- キーの割り当ては、同じキーをほかの文脈でも使うなら、文脈（`Welcome`・`Workbench` などの `key_context`）を付ける。GPUI は文脈のない割り当てを最も深い文脈と同じ深さとして扱うので、どの文脈の割り当てよりも勝ってしまう。⌘W は、ウェルカム画面ではウィンドウを閉じ、プロジェクトのウィンドウでは前面のタブを閉じる（タブがなければウィンドウを閉じる）。Git のツールウィンドウにフォーカスがあれば、そのパネルだけを閉じる。
  - タブの操作のキー（⌘W・⌘T・⌘⇧[・⌘⇧]）は、エディタ（`EditorTabs`）とターミナル（`TerminalTabs`）で同じキーを使い、フォーカスのある側のタブに効かせる。それぞれの文脈に割り当て、`Workbench` の文脈の ⌘W はエディタのタブに向ける。
  - ターミナル（`Terminal` の文脈）は、キーを割り当ての後の `key_down` で受けるので、割り当てのあるキーはシェルに届かない。シェルに渡すべきキー（Ctrl の組み合わせ・Esc など）を、ターミナルの中で効く文脈に割り当てない。
- アプリのデータの置き場所は `app_data::file` で決める。`app_data::init` を呼ばなければ `None`（保存しない）になるので、既定の場所（`default_dir`）は `main` だけが渡す。
- 最近開いたプロジェクト（`src/recent_projects.rs`）と信頼したプロジェクト（`src/trust.rs`）はグローバルに持ち、OS のアプリのデータディレクトリ（macOS は `~/Library/Application Support/taso-code/`）に 1 行 1 パスで保存する。読み書きと、バックグラウンドで順番に書く仕組みは `src/app_data.rs` が持つ。
- プロジェクトごとに覚える状態（ウィンドウ・ペイン・開いているファイル）は、`src/project_states.rs` の `ProjectStateStore`（グローバル）に `ProjectState` を実装した型で載せる。記録すると、少し待ってからアプリのデータディレクトリに保存する（1 行 1 プロジェクト）。
- プロジェクトのウィンドウは、プロジェクトごとに閉じたときの状態（通常・最大化・フルスクリーンと大きさ・位置）で開き直す。
  - 状態（`src/window_state.rs` の `WindowStateStore`）は、ウィンドウの境界が変わるたびに記録する。位置はディスプレイを原点にした座標で持ち、ディスプレイは UUID で覚える（`DisplayId` は再起動で変わる）。
  - 開くときの置き場所は `windows/placement.rs` の純粋なロジックで決めて単体テストする。覚えたディスプレイがなければ前面のウィンドウのディスプレイ（なければメイン）に移し、どの場合も見える範囲（`visible_bounds`）に大きさと位置を詰める。覚えた状態がなければそのディスプレイの中央に置き、開いているウィンドウと左上が重なればずらす。最後のプロジェクトを閉じて戻るウェルカム画面は、そのプロジェクトのディスプレイに出す。
  - 起動中のディスプレイの抜き差し・ズーム・フルスクリーンの Space は OS に任せ、自前で追わない。
- 制限モード: 信頼していないプロジェクト（正規化したパスで完全一致。親・子には及ばない）では、プロジェクトの中身に従ってプログラムを実行しうる機能を使わない。
  - Git は呼ばない（`.git/config` の設定で任意のコマンドが動くため。設定を個別に無効にする方式はとらない）。言語サーバーも起動しない。
  - ターミナルは使える（利用者のシェルを、利用者が打ったとおりに動かすだけなので）。
  - 開いたときに確かめるダイアログを出し、制限モードの間は帯を出す。「ファイル」メニューから信頼を取り消せる。
- テーマのライト・ダークは OS の外観に合わせ、起動中の切り替えにも追従する（`src/appearance.rs`。ウィンドウを開くときに呼ぶ）。アプリ側のテーマ設定はまだない。
- `src/workbench.rs` の `Workbench` が画面の骨組みのビューで、描画と入力の受け口になる。状態は次の 2 つに分け、どちらも GPUI のウィンドウに依存しない純粋なロジックとして単体テストする。
  - `workbench/layout.rs`: どのツールウィンドウをどの辺（左・右・下）に置き、どれを開いているか。1 つの辺で開けるのは 1 つだけ。
  - `workbench/dock_sizes.rs`: ペインの幅・下パネルの高さ。閉じている間も値を残し、中央のエディタの最小の大きさを残すように丸める。ウィンドウに収まらないときは描く大きさ（`shown`）だけを詰め、覚えた値は変えない。
- ツールウィンドウの配置と開閉・ペインの大きさ・Git のツールウィンドウの中のペインの幅は、プロジェクトごとに覚える（`workbench/saved_panes.rs` の `PaneStateStore`）。`Workbench` が自分の `notify` を見て、変わっていれば記録するので、これらを変えたら必ず `cx.notify()` を呼ぶ。
  - ターミナルを開いた状態で閉じたプロジェクトは、開き直すとシェルを起動する（フォーカスは移さない）。制限モードでは、シェルがプロンプトの表示などで `git` を動かしうるので、ターミナルを閉じた状態で開く。
  - ツールウィンドウ・辺の `key` は保存に使うので変えない。
- 開いているファイルのタブ（カーソルとスクロールを含む）と、ツリーで開いているディレクトリは、プロジェクトとブランチごとに覚える（`workbench/session.rs` の `SessionStore`）。開いたときと、ブランチが変わったとき（外での `git checkout` も含む）に、そのブランチの状態に替える。
  - 覚えていないブランチでは、直前の状態を引き継ぐ。なくなったファイル・ディレクトリは黙って戻さず、未保存の変更があるタブは閉じない。ブランチを離れている間（リベース中など）は替えない。制限モードでは Git を呼べないので、ブランチなしの状態として覚える。
  - ファイルはブランチの切り替えを知るより先に消えるので、外で消えただけのタブを閉じたり、開いたまま消えたディレクトリ（`VisibleRows` の `reopen`）を忘れたりしない（元のブランチの状態から失われる）。
  - 戻したタブは、前面に出すまで読まない（`OpenTab::Unloaded`。メモリと言語サーバーを使わないため）。戻すときにフォーカスを奪わない。
- プロジェクトのウィンドウは gpui-kit の `TitleBar` を使い、タイトルバーは `Workbench` が描く（`windows::open_project` で `TitleBar::title_bar_options()` を渡す）。
- ペインの開閉とリサイズは自前の状態と単独の `resize_handle` で行う。`ResizablePanelGroup` の `visible(false)` は、最初の描画で隠れていたパネルの既定サイズを捨てるので使わない。
- エディタは `src/editor_tabs.rs` の `EditorTabs`（中央のペイン）。gpui-component の `Editor`・`EditorState` を使い、ファイルツリーの `FileTreeEvent::Open` で開く。
  - ファイルの読み書きは `src/document.rs`。8 MB を超えるもの・バイナリ・UTF-8 でないものは開かない（保存すると壊れるため）。
  - ディスクで変わったファイルは、未保存の変更がなければ読み直し、あれば書き換えずに知らせる（`files_changed`）。自分の保存とは中身の指紋で見分ける。1 つのファイルの読み書きは、結果を反映し終えるまで `OpenFile::disk` のロックを持ち、同時に行わない（保存の途中の中身を、外での変更と取り違えるため）。
  - 編集が止まって `AUTO_SAVE_DELAY` が過ぎると自動で保存する。自動保存（`document::save_over`）は、外での変更を上書きせず、なくなったファイルを作り直さない。できなければ知らせて止め（`auto_save_paused`）、手動の保存か読み直しで解消したら再開する。
  - 言語の判定は `src/languages.rs`（拡張子より先に、`.env.local`・`Dockerfile` などの名前で決める）。言語サーバーもこの名前で選ぶので、書式の違うファイルを `json` などに含めない（誤った診断が出る）。
  - ハイライトする文法は、gpui-component にあるものは `Cargo.toml` の `tree-sitter-*` フィーチャーで、ないものは文法のクレートを足して `src/languages/grammars.rs` で組み込む。クエリ（`languages/queries/*.scm`）のキャプチャには、テーマに色のある名前だけを使う（部品やクレートに付属のクエリは、空だったり色のない名前を使っていたりする）。
    - 1 つごとにバイナリが増えるので、足す前に大きさを測る。SQL（約 26 MB）・Kotlin・C#・Swift・C++・Ruby（4〜11 MB）は、大きいので入れていない。`.env`・`.gitignore` などの単純な書式は、properties の文法を共有する。
    - Blade の文法は自作（`crates/tree-sitter-blade`。公開されている文法は約 3 MB ある）。要素を入れ子にせずに平らに読み、PHP の式は語に分けるだけにして小さく保つ（キーワードの見分けなどはクエリで行う）。部品は injection を入れ子にしないので、`<script>`・`<style>` は Blade の文法が直接読む。`grammar.js` を変えたら `parser.c` を生成し直す（手順は `src/lib.rs`）。
  - 未保存の変更があるまま、タブ・プロジェクトのウィンドウ・アプリを閉じるときは、自動保存を待たずに済ませてから閉じる。自動では保存できない変更が残るときだけ、`src/unsaved_dialog.rs` で保存するかを確かめる。アプリの終了は、`windows.rs` が持つ各ウィンドウの `Workbench` に尋ねる。
- 言語サーバーは `src/lsp.rs` の `LanguageServers`（プロジェクトごとのエンティティ。信頼したときだけ `Workbench` が作る）。
  - サーバーは、その言語のファイルを最初に開いたときに、言語の枠（`ServerKind`）ごとに 1 つ起動する。探す順は、プロジェクト・`PATH`（GUI から起動すると入らない `~/.cargo/bin`・`~/.volta/bin`・Homebrew も足す）→ ダウンロード済み → 利用者に確かめてからダウンロード（`lsp/servers.rs`・`lsp/download.rs`）。断られたら、そのウィンドウでは尋ね直さない。一緒に使うサーバーは `start` にまとめて渡し、確認を 1 つのダイアログにする。
  - サーバーは、見張り（`client.rs` の `ProcessGroup`）をリーダーにしたプロセスグループで起動し、グループごと止める。標準入力が閉じても終わらないサーバー（Phpactor）や孫のプロセスがあり、残ると macOS が「バックグラウンドで実行中」と出す。アプリが強制終了されても、見張りがパイプの切断に気づいて止める。
  - 1 つのファイルを複数のサーバーに見せられる。送った内容・診断はサーバーごとに持ち（`ServerView`）、エディタの受け口は 1 つずつなので `lsp/combined.rs` でまとめる（補完は合わせ、ホバーと定義は先に届いた中身のある答え）。診断は位置の順に並べてからエディタに渡す。
  - rust-analyzer には自分で見張らせず、変更を `files_changed` で知らせる（見張らせると、ディレクトリの数に応じて準備が数十秒延びる）。知らせはファイルごとでないと効かないので、ディレクトリの移動と `needs_rescan` は、`lsp/rust_files.rs` が持つ一覧でファイルごとに直す（ビルドのたびに準備をやり直さないよう、起動し直さない）。プロジェクトの外のファイルの変更は知らせない。
  - TypeScript は、ファイルから最も近い `node_modules/typescript` で決める。7 以降はそのネイティブの `tsc`、6 以前は vtsls（`vtsls.autoUseWorkspaceTsdk` でプロジェクトの TypeScript を使わせる）、なければダウンロードした TypeScript 7 の `tsc`。
  - PHP は Intelephense（`lsp/intelephense.rs`。無料の機能だけ）を主にし、Phpactor は補助にする。補助の間は、ほかのサーバーがどこにもないと答えた定義（と、Model のスタブを指す答え）だけを尋ね、そのとき初めて起動する。補完・ホバー・診断は出さない。
    - Intelephense を使えない（Node.js がない・断られた・落ちた）ときは、Phpactor を主として動かす。役は `assign_phpactor` だけで決めるので、Intelephense の状態を変えたら呼ぶ。補助の Phpactor には診断を調べさせないので、主に替えるときは起動し直す。
    - Intelephense は OSS ではない。規約に従い、改変（パッチ）・同梱・再配布をせず、公式の npm から利用者が同意した後に取る（`Artifact::terms`・`src/download_dialog.rs`）。サーバーが送る知らせ（`window/showMessage`）は、必ず利用者に見せる。
    - PHP のバージョンは渡さない（渡さなければ最新として扱う。`composer.json` の下限を渡すと、使える構文にもエラーを出す）。
    - Intelephense は Model への `@mixin` を追えないので、`@method static` を並べたスタブ（`stubs/intelephense_model.php`）を渡す。ファイルの変更は `files_changed` で知らせる（自分では見張らない）。
  - Node.js（vtsls・HTML/CSS/JSON・Intelephense）と PHP（Phpactor・Laravel LSP）は利用者のものを使う。見つからなければ、ダウンロードを尋ねずに知らせる。
  - ダウンロードは、取得先・バージョン・ハッシュをアプリに組み込んで固定する。1 つのファイルは利用者の `curl`（https のみ）で取り（進み具合は `--progress-bar` の出力から読む。npm は割合を出さない）、ハッシュを確かめてから `gunzip`・`tar` で展開する。npm のパッケージは、依存まで固定した `lsp/packages/<名前>/package-lock.json` を組み込み、`npm ci --ignore-scripts` で入れる（ハッシュは npm が確かめる。`resolved` は registry.npmjs.org だけで、テストで確かめている）。置き場所はアプリのデータディレクトリの `servers/<名前>/<バージョン>/`。サーバーを上げるときは、全 OS・CPU 分の URL とハッシュ、または lockfile を差し替え、`cargo test -- --ignored` で実際に入れて確かめる。テストは `LanguageServers::new` に `None` を渡し、ダウンロードを使わない。
  - サーバーに渡す設定（`workspace/configuration` への答え）は `servers::installed_launch` で決める。HTML/CSS/JSON は、検証を有効にする設定を渡さないと診断を出さない。
  - Phpactor は診断を別のプロセスで調べ、そこには `--config-extra` が伝わらない。診断に効く設定は環境変数で渡す（索引の置き場所は `XDG_CACHE_HOME`。伝わらないと、ヘルパー関数などをすべて未定義と答える）。
    - 索引の除外（`phpactor_config`）を変えるときは、索引の置き場所の名前も変える（作成済みの索引からは消えない）。
    - Laravel が実行時に作る別名（`use DB;`）と、モデルから呼ぶ Builder のメソッドは、`lsp/phpactor_stubs.rs` がプロジェクトごとに書くスタブで補う。別名は索引に入れ（`indexer.stub_paths`）、本物のあるクラスへの注釈は索引に入れずに足す（`worse_reflection.additive_stubs`。索引に入れると、本物の代わりに定義として答える）。
    - スタブの場所は `XDG_CONFIG_HOME` の設定ファイルで渡し、利用者の設定を引き継ぐ。`indexer.stub_paths` を `--config-extra` で渡すと、Phpactor が足す PHP 標準のスタブが消える。
    - phar を直接でなく `launcher.php`（`stubs/phpactor_launcher.php`）を通して起動し、組み込んでいる版の不具合を 2 つ直す。版を上げるときは、上流で直ったものを除き、両方が要らなくなったらスクリプトごと除く。
      - スタブの `@mixin` の先を何度も解析し直し、ホバーに 10 秒以上かかって定義へ移動も待たせる（phpactor#3091 で修正済み）。
      - クロージャの中を尋ねると、その変数だけの解析結果をメソッド全体に使い回し、ファイルが変わるまで定義やホバーに答えなくなる（`FrameResolver`。上流は未修正）。
    - 定義は、名前のない位置（コメントの記号・空白など）では尋ねない（`ServerKind::defines_names_only`。ファイル全体を調べて数秒かかり、取りやめても止まらずに後の要求を待たせる）。
    - 索引を作っている間は「見つからない」という診断を出さず、終わったら調べ直させる（`track_indexing`）。
  - Laravel のアプリ（`artisan` があり、`composer.json` が `laravel/framework` を求める最も近いディレクトリ。`lsp/laravel.rs`）では、PHP のサーバーと並べて Laravel LSP を使う。1 つのウィンドウで扱うのは、最初に見つけたアプリだけ。Blade は Laravel LSP にだけ見せる（PHP のサーバーは構文を知らない）。
    - アプリを起動して情報を集めるので、信頼が前提（DB にも接続しうる）。アプリが起動できないと、実在する設定やビューにも警告を出す。
    - PHP を組み込んだ実行ファイルを使う（phar は PHP 8.6 で動かない）。列の数え方を宣言せずに UTF-8 のバイトで数えるので、`ServerKind::unstated_encoding` で決めている。
    - ファイルの変更は `files_changed` で知らせる（知らせないと、集めた情報が古いままになる）。`needs_rescan` のときは、落ち着いてから起動し直す。
  - TypeScript には `--runExternalCode` を渡さない（プロジェクトのプラグインを動かさない）。
  - エディタは列を文字で、サーバーは UTF-16 など（`positionEncoding`）で数えるので、位置は `lsp/position.rs` で必ず変換する。エディタはスニペットを展開できないので、補完ではスニペットを求めない。
  - 送るパラメータの最上位の `null` は除く（`null` を拒むサーバーがある）。
  - 応答を待っている要求は、待つ側が捨てるとサーバーに取りやめを知らせる（`client.rs` の `InFlight`）。要らなくなった要求の Future を持ち続けない。
  - 定義へ移動した先の行は、中央に寄せる（`editor_scroll::center_cursor`。部品は、ぎりぎり見えるところまでしかスクロールしない）。同じファイルの中の移動は `lsp.rs` が、ほかのファイルへの移動は `EditorTabs::open_at` が行うので、両方から呼ぶ。
  - 定義へ移動は、⌘ クリックも `editor_tabs.rs` の `go_to_clicked_definition` でキーと同じアクションに渡す（部品に任せると、マウスを重ねて尋ねた答えが届く前のクリックは捨てられる）。定義の問い合わせは、同じ単語の間は `DocumentProvider` が使い回す。
    - 語に重ねて出る説明のカードは、近くの行を覆ってクリックを遮る。⌘ を押したら `Workbench` が閉じる（`EditorTabs::close_hover`）。
    - 準備中のサーバー（`Server::is_preparing`）があれば、空の答えを返さずに待ち、準備が進むたびに尋ね直す（`lsp/definitions.rs`）。読み込み中のサーバーは、実在する定義も「ない」と即座に答えるため。`content modified` のエラーも尋ね直す（rust-analyzer が、読み込み終えた直後に返す）。定義の受け口は、サーバーの起動前からエディタに付ける。
    - 準備の状態（`servers`・`indexing`・`loading`）を変えたら、必ず `readiness_changed` を呼ぶ（呼ばないと、待っている移動が進まず、ステータスバーの表示も残る）。rust-analyzer の読み込みは、進み具合でなく `experimental/serverStatus` の `quiescent` で知る。
  - 戻る・進む（`GoBack`・`GoForward`。⌘[・⌘] と ⌘⌥←・⌘⌥→、タイトルバーのボタン、「移動」メニュー、マウスのサイドボタン）は、定義へ移動した跡（`editor_tabs/history.rs`）を行き来する。タブは閉じず、閉じたタブは開き直す。
    - ⌘[・⌘] は、エディタの部品が字下げに割り当てているので、`EditorTabs > Input` の文脈にも割り当てて優先する（`EditorTabs` だけでは、より深い部品の割り当てが勝つ）。
    - 移動は `EditorTabs::jump_to`（ほかのファイル）か `jumped_within`（同じファイル）で記録する。`open_at` は記録しない。
    - 同じファイルの中の移動も、部品に任せずに `lsp.rs` の `open_location` が行う（部品に任せると、移動する前の位置が分からない）。
- ターミナルは `src/terminal_tabs.rs` の `TerminalTabs`（下パネル。タブごとに `src/terminal.rs` の `TerminalView`）。⌥F12（`ToggleTerminal`）で開いてフォーカスを移し、フォーカスがあれば閉じる。シェルが終わるとタブを閉じ、最後のタブが閉じるとパネルも閉じる。
  - PTY は `terminal/pty.rs` が rustix で開き、利用者のログインシェルを新しいセッションで起動する（アプリの `unsafe` は、ここの `pre_exec` と `resource_usage.rs` のメモリの読み取りだけ）。アプリがシグナルを無視する状態で起動されても Ctrl+C が効くよう、シェルのシグナルの扱いは既定に戻す。出力はバックグラウンドのスレッドで読み、解釈は main スレッドで行う（libghostty-vt の端末は `Send` でない）。
  - エミュレーションは `terminal/emulator.rs` が libghostty-vt を包む。描く内容（`Frame`）・キーやマウスの符号化・貼り付け・選択は、ここで GPUI に依存しない純粋なロジックとして単体テストする。描画は `terminal/element.rs`。
  - 打った文字は入力の受け口（`EntityInputHandler`）から受ける（IME で日本語を打てるように）。`key_down` で符号化するのは、特殊なキーと Ctrl の組み合わせだけ（`terminal/keys.rs`）。macOS の Option は Meta として扱わない（JIS の `¥`・`\` などを打つため）。
  - PTY は Unix の仕組みで開くので、Windows には対応していない（ビルドも通らない）。
- ステータスバーは `src/status_bar.rs` の `StatusBar`。左にアプリ自身（子プロセスは含まない）の CPU とメモリ（`src/resource_usage.rs`）と言語サーバーのダウンロードの進み具合（`LanguageServers::downloads`）・準備中のサーバー（`preparing`）、右に前面のエディタのカーソルの位置と選択の大きさを出す。
  - 使用量は、ウィンドウがアクティブな間だけ `SAMPLE_INTERVAL` ごとに測り、表示が変わるときだけ描き直す。アプリを放置しても動き続けるタイマーは、これだけにする。
  - driver で操作するウィンドウはアクティブにならないので、使用量は「–」のままになり、`cargo perf` にも計測の分は入らない。
- 利用者への知らせは `src/notifications.rs` の `Notice` を `cx.emit` で発行し、`window.push_notification` を直接呼ばない。`Workbench` が `show_notices` で受け、トーストと通知のツールウィンドウの両方に出す。知らせを出すエンティティを足したら、`EventEmitter<Notice>` を実装して `show_notices` につなぐ（つながないと、何も出ない）。
  - 一覧はウィンドウごとに持ち、保存しない。時刻は、描き直すタイマーが要らないよう、「〜分前」とせずに日時で出す。
- ツールウィンドウは `workbench/tool_window.rs` の `ToolWindow` に列挙し、中身は `Workbench::render_tool_content` で振り分ける。機能を実装するときは、そのバリアントのサンプル（`render_sample`）を置き換える。
- ファイルの変更は `src/file_watcher.rs` の `FileWatcher`（`notify`）が見張り、まとめて `FileChanges` で知らせる。`Workbench` が受けて、ファイルツリー・エディタ・`GitState` の `files_changed` に渡す。見張るだけなので制限モードでも動かす。
  - 変更が大量でもメモリが増えないよう、覚えるパスに上限を置く。超えたら `needs_rescan` になるので、受ける側は必ず両方に対応する。
  - `.git` がプロジェクトの外にある（サブディレクトリを開いた・`git worktree`）ときは、`.git` を別に見張る。
- `src/file_tree.rs` の `FileTree` がファイルツリー。巨大なディレクトリ（`node_modules` など）でもリソースを食わないよう、次を崩さない。
  - ディレクトリは展開したときに直下の 1 階層だけを、バックグラウンドで読む（`file_tree/listing.rs`）。再帰的に走査しない。エントリの種類は readdir の結果で決め、stat するのはシンボリックリンクだけにする。
  - 1 つのディレクトリから持つエントリは `ENTRY_LIMIT` 件まで。超えた分は件数だけを数えて行に出す。
  - 行のモデル（`file_tree/rows.rs`）は見えている行だけを持つ。折りたたんだディレクトリの子は捨て、次に展開したときに読み直す。
  - 行は `uniform_list` で、画面に入っている分だけを描く。
  - 変更を受けて読み直すのは、開いているディレクトリだけ。同じディレクトリを並べて読まない（`load`）。
- ファイルツリーの操作は、キーと右クリックメニュー（`file_tree/menu.rs`）のどちらも、選んでいる行（複数を選べる）へのアクション（`file_tree/actions.rs`）にする。ディスクの操作は `src/file_ops.rs` が持ち、すでにあるものを上書きしない。開いているタブは `FileTreeEvent` の `Renamed`・`Removed` で追従する。
  - 選択（`VisibleRows`）は、1 つを対象にする操作が効く中心の行と、複数を選んだときのパスの集まりで持つ。読み直しや折りたたみで、利用者の選んでいない行を選択に混ぜない（まとめて消す操作の対象になる）。
  - 取り消しとやり直し（`file_tree/undo.rs`）は、`FileOperation::reverse` の逆向きのファイル操作として行う。作成とコピーの取り消しはゴミ箱への移動にし、中身を失わせない。操作を足したら `reverse` も決める。
  - メニューの項目が約 20 を超えると、部品がスクロール表示に切り替えて途中で切れる。増やすときはサブメニューにまとめる。
- ツリーの Git の状態（`git/tree_status.rs`）は、色（`file_tree/status_color.rs`）・記号・読み上げの説明で出し、色だけに頼らない。色は両方のテーマの行の背景（通常・ホバー・選択）に対して 4.5:1 以上を保つ（テストで確かめている）。テーマの `success` などは塗りの色なので、文字に使わない。
  - `git` とディレクトリの一覧では日本語の名前の正規化（NFC・NFD）が違うことがあるので、パスは `compose` で揃えてから比べる。
- Git は、ライブラリ（libgit2・gitoxide）を埋め込まずに利用者の `git` コマンドを呼ぶ（`src/git.rs`。バイナリを増やさず、SSH・認証ヘルパー・`~/.gitconfig` もそのまま効く）。
  - `git` を呼ぶのは `git` モジュールだけで、子プロセスを待つのでバックグラウンドで呼ぶ。出力の解析（`git/refs.rs`・`git/log.rs`）、操作の引数（`git/operation.rs`）、グラフのレーン割り当て（`git/graph.rs`）は純粋な関数として単体テストする。
  - 利用者が入れた名前・リビジョンは `--` の後か、オプションと取り違えない位置に置く。`GIT_TERMINAL_PROMPT=0`・`GIT_EDITOR=true` で、端末の入力やエディタを待って止まらないようにする。
  - プロジェクトごとの状態は `src/git_state.rs` の `GitState`（エンティティ）が持つ。読み込み・操作はこれを通し、操作は同時に 1 つだけ。結果は `Notice` で知らせる。ウィンドウが前面に戻るたびに読み直す。ファイルの変更では、影響する範囲（`Reload`）だけを読み直し、無視しているパスと `.git` の中のオブジェクト・ロックでは読み直さない。
  - ログ（`GitLog`）の左右のペインは、収まる限り幅を固定する（`fixed`）。ウィンドウに合わせて伸び縮みさせると、覚えた幅が開くたびにずれる。
  - Git のツールウィンドウの左は `git_log/branch_list.rs` の `BranchList`、右の変更の一覧は `git_log/change_list.rs` の `ChangeList` で、`GitLog` にはイベントで知らせる。クリックは選ぶだけにし、ダブルクリックと Enter で開く（ブランチ・タグ・コミットはチェックアウト、ファイルは比較）。
    - 同じアクション（`SelectNext`・`Activate`・`FocusSearch` など）を 3 つの一覧で使い、内側のビューが先に受ける。検索欄で打った Enter で開かないよう、`Activate` は一覧にフォーカスがあるときだけ受ける。文字を割り当てるキー（Space）は、検索欄を含まない要素の文脈（`GitChanges`）に付ける。
    - ダブルクリックでのチェックアウトは `git_menus::check_out_ref`・`check_out_commit` を通す。ブランチを離れるときは必ず確かめる。
    - 競合しているファイルは、まとめてステージする対象に入れない（ステージすると解決済みになるため）。
  - ログは一度に `LOG_PAGE` 件だけ読み、続きは「さらに読み込む」で足す。ブランチの範囲（`LogScope`）は `git` に絞らせ、グラフの線をつないだままにする。語・作者・期間（`git_log/commit_filter.rs`）は読み込んだ分だけを絞り、線がつながらないのでグラフを出さない。
  - ファイル・ディレクトリの履歴は、`GitLog` がログの代わりに並べる（`show_history`）。並べるコミットは必ず `GitLog::commits` から取る。名前を変える前のコミットでは、当時のパス（`PathHistory::files`）で比べる。
  - コミットしていない変更（`git/status.rs`）はログと一緒に読むほか、これだけを読み直せる（`Reload::Changes`）。
  - 新旧の比較は `src/diff_view.rs` の `DiffView`（gpui-component の `Diff` を使う。読むだけ）。`EditorTabs` のタブに、編集中のファイルと並べて出す。何と何を比べるかと `git` の引数は `git/comparison.rs` で決める。
    - パッチはファイル全体を含めて取り（畳んだ行を開けるように）、`MAX_PATCH_BYTES` を超えたら読むのをやめる。差分の書式に効く利用者の設定（外部の差分ツール・接頭辞など）は、引数で打ち消す。
    - コミットしていない変更の比較は、`GitState` を読み直すたびに追従する。信頼を取り消したら比較のタブを閉じる。
  - タイトルバーのメニューと、Git のツールウィンドウ（`src/git_log.rs`）・ファイルツリーの右クリックメニューは `src/git_menus.rs` の項目を共有する。名前の入力と取り消しにくい操作の確認は `src/git_dialogs.rs` のダイアログで行う（名前の入力欄はファイルツリーと共通の `src/name_dialog.rs`）。
- アイコンは `src/assets.rs` の `Assets` に入っているものだけを使う。gpui-kit の既定のアイコンに、`icon_assets!` で選んだ Lucide のアイコンを足している（既定にないアイコンの名前は `gpui_kit::assets::IconName` にある）。ほかのアイコンを使うときは、そのリストに足す（1 つごとにバイナリが増える）。全アイコンを埋め込む `AllAssets` は使わない。

## CLAUDE.md・ルールの運用

- CLAUDE.md や `.claude/rules/` などのルールは、コードを読むだけでは分からない、いま成り立っている不変条件（守るべき制約・境界・規約）を置く場所とする。
- 設計判断の経緯・検討した代替案・変更履歴は書き足していかない。それらはコミットメッセージや PR に残す。
- 更新するときは追記で済ませず、全体を整理し直す。古くなった記述・重複・コードと食い違う記述はその場で削除・統合し、常に短く正しい状態を保つ。
