# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## プロジェクトの現状と目標

- 現状: `gpui-kit`（GPUI と UI コンポーネント集 `gpui-component` をまとめたクレート）で作った、JetBrains 系 IDE に倣う画面がある。起動するとウェルカム画面（プロジェクトを開く・ファイルだけを開く・Git でクローンする入口と最近のプロジェクト。初めての起動では、言語・テーマ・キーの組も尋ねる）が出て、プロジェクトを開くと画面の骨組み（タイトルバー、左右のアイコンストリップ、左・中央・右のペイン、下パネル、ステータスバー）のウィンドウになる。ツールウィンドウは、プロジェクトのファイルツリー（Git の状態の表示・ファイルの作成や移動などの操作を含む。移動では参照も書き換える。検索の対象から外すディレクトリもここで決める。子がディレクトリ 1 つだけの並びは 1 行にまとめ、右クリックで分けられる）と Git（ブランチとタグの一覧・グラフ付きのログ・絞り込みと検索・コミットの詳細・コミットしていない変更の一覧とステージ・ファイルごとの履歴）・コミット（入れる変更をチェックで選んでコミット・amend・続けてプッシュ。スタッシュの一覧と作成・適用・取り出し・削除）・GitHub のプルリクエストと issue（別々のパネル。利用者の `gh` で読み書きし、一覧を状態・作成者・担当・ラベル・レビューの状況で絞り込む）・外部ファイル（GraphQL のスキーマなど、リポジトリに入れないファイルの写しを置く。読み取り専用で開き、スキーマは言語サーバーに渡す。`.graphqlrc` などの設定を開くと、そこに書かれた URL のスキーマを取得・更新できる）・ターミナル・実行（登録したコマンドの出力と終了コード）・デバッグ（ブレークポイント・ステップ実行・呼び出しの並び・変数・式の評価。Debug Adapter Protocol で外のアダプタを使う。PHP・JavaScript と TypeScript〔Node.js と Chrome〕・Python・Ruby・Rust・Go・C・C++・Swift・C#・Dart と Flutter）・通知（出した知らせの一覧）・問題（言語サーバーの診断の一覧）・使用箇所（カーソルの位置の名前を使っている所の一覧）・検索（ファイルの中身の検索と一括置換。対象をファイル名やディレクトリで絞れる）。タイトルバーには現在のブランチと、そのメニュー（プル・プッシュ・ブランチの操作など）と、右に実行の構成を選んで実行・停止するボタンとデバッグするボタンを出す（構成には、`package.json` や `Makefile` などから見つけたコマンドを選べる。デバッグできるのは、種類に言語を選んだ構成）。中央のペインはタブで開くエディタ（ハイライト・自動保存、言語サーバーによる診断・補完・ホバー・定義へ移動・使用箇所の検索・名前の変更・コードアクション・インポートの整理、JetBrains か VS Code と同じキーの編集操作とコードの整形、Compose のファイルと Dockerfile の中のパスからの移動）と、マークダウンと SVG のプレビュー、画像の表示、ファイルの新旧の比較、GitHub の issue とプルリクエスト（会話とコメントの投稿・担当やラベルなどの変更・差分への行コメントとレビュー・作成。マージやクローズは GitHub で開く）。`package.json` と `composer.json` では、依存の行の右に入っている版と最新の版を出し、既知の脆弱性を警告し、版を補完する。ファイルの種類は、ステータスバーで選び直せる。⌃V で Git の操作のポップアップ（コミット・差分・ロールバック・履歴・Blame の注釈・スタッシュ・ワークツリーなど）を出せる。Shift を 2 度押すと、ファイル・シンボル・操作をどこでも検索で探せる。下パネルのターミナルもタブで開く。言語サーバーは rust-analyzer、TypeScript 7 の `tsc --lsp`、vtsls（TypeScript 6 以前）、Vue（`@vue/language-server` と、そのプラグインを入れた vtsls）、HTML・CSS・JSON（vscode-langservers-extracted）、YAML・Dockerfile・シェル（どれも Node.js で動く）、ty（Python）、Tombi（TOML）、terraform-ls、gql-taso-lsp（GraphQL。自作の `faiare/gql-taso-lsp`）、html-class-taso-lsp（HTML・JSX・Vue・Blade などに書く CSS と Tailwind のクラス名。自作の `faiare/html-class-taso-lsp`。その言語のサーバーと並べて使う）、利用者の入れた clangd（C・C++）・gopls・sourcekit-lsp（Swift）・Dart の SDK・ruby-lsp（Ruby）、php-taso-lsp（PHP と Blade。自作の `faiare/php-taso-lsp`）、Laravel LSP（公式の `laravel/lsp`）。Java・Kotlin・C# は、言語サーバーを使わずに、組み込みの補完と定義へ移動だけを出す（制限モードでも使える）。信頼していないプロジェクトは制限モードで開く。プロジェクトを開かずに、ファイルだけをタブで編集する軽いウィンドウもある。ターミナルからは、アプリのメニューで入れる `taso` コマンドで開ける。設定（⌘,）では、画面の言語（日本語・英語・韓国語）・テーマ・配色・フォント・ツールを探すディレクトリ・キーマップ（JetBrains・VS Code・vim の組と、操作ごとのキー）・コードの整形の手段・眺めるだけのファイルを仮のタブで開くか（既定は切）を変えられる。Rust edition 2024。
- 目標: GPUI ベースの超軽量 IDE。予定している主要機能は次の 3 つ。
  - ファイルツリー
  - Git ツリー（変更ファイル・ステータスの表示）
  - ファイルの閲覧・編集（LSP 連動）
- 「超軽量」が設計上の最優先事項。依存クレートの追加は、起動時間・バイナリサイズ・メモリへの影響を考えてから行う。

## コマンド

```sh
cargo build                 # ビルド
cargo run                   # 起動（ウェルカム画面から始まる）
cargo run -- <パス>...       # ウェルカム画面を出さずに、ディレクトリをプロジェクトとして、ファイルを単体で開く
cargo test                  # 全テスト
cargo test <名前の一部>      # 名前でテストを絞り込んで実行（`cargo test e2e` でアプリ全体を通すシナリオだけ）
cargo perf                  # 起動したアプリの RSS と CPU の退行テスト（`-- --nocapture` で実測値を表示）
cargo clippy --all-targets --all-features -- -D warnings  # lint（警告もエラー扱い）
cargo fmt                   # 整形
./macos/bundle.sh           # release ビルドから macOS のアプリ（target/release/Taso Code.app）を組み立てる（cargo-about が要る）
```

- macOS でビルドするには Xcode が要る。Metal Toolchain は要らない（`gpui-kit` が GPUI の `runtime_shaders` を有効にしていて、シェーダーは起動時にコンパイルされる）。
- ビルドには Zig 0.17 も要る。ターミナルの `libghostty-vt` が Ghostty の libghostty-vt をビルドして静的に組み込むため。crates.io の版は Zig 0.15 を求めるので、上流のコミットに `rev` で固定している。上げるときは、その版が求める Zig を確かめる。
- GPUI は `gpui-kit` 経由でだけ使う（`gpui`・`gpui_platform` を直接依存に加えず、`gpui_kit::*` から import する）。`gpui-kit` は既定フィーチャーを切り、`gpui-pre`・`component`・`assets` だけを有効にしている。`x11`・`web-threads` は Linux・wasm 向けなので入れていない。
- 起動時は `gpui_kit::application().with_assets(assets::Assets).with_quit_mode(QuitMode::Explicit)` の中で `app::init`（`src/app.rs`。部品・キーの割り当て・保存した状態を決まった順に用意する）を呼び、最後に `windows::launch` でウィンドウを開く。初期化を足すときは `main` でなく `app::init` に足す（E2E のテストも同じ手順を通すため）。アセットがないとアイコンが描かれない。
- 起動中のアプリを操作・撮影するときは、`driver` フィーチャーを付けて gpui-kit の driver を使う（`GPUI_KIT_DRIVER=stdin cargo run --features driver < 手順のファイル`）。driver の `drag` コマンドではペインの境界がつかめないので、境界は `move`・`down`・`move`・`up` に分けて動かす。
- lint の設定は `Cargo.toml` の `[lints]`（clippy は `pedantic` まで有効）、整形の設定は `rustfmt.toml` に置く。
- テストは macOS と Linux の CI で動く。
  - macOS だけのコード（`cfg(target_os = "macos")`・ファイルの見張り・ゴミ箱など）を変える PR には、`macos` ラベルを付ける。
  - アプリは macOS だけに対応しているが、テストは Linux でも通るようにする。キーや表示が OS で違うところは、期待値を `cfg!` で分ける。
- `.claude/settings.json` の hook が、`.rs` を編集するたびに rustfmt を実行し、Rust の未コミットの変更があれば応答の終了時に `cargo fmt --check` を実行する（失敗すると Claude は止まらずに修正を続ける）。clippy はコミット前のフック `.githooks/pre-commit` が fmt とあわせて実行する。クローンした後に一度 `git config core.hooksPath .githooks` で有効にする。

## コーディングスタイル

- SOLID 原則に従う。特に単一責任（1 つの型・モジュールが変わる理由は 1 つ）と依存性逆転（UI 層は Git・LSP・ファイルシステムの具体実装ではなく trait に依存する）を重視する。
- YAGNI を守る。いま必要な機能だけを実装し、将来の拡張を見越した抽象化・設定項目・汎用化を先回りで入れない。抽象化は 2 つ目の具体的な使い道が現れてから導入する。
- SOLID と YAGNI がぶつかるときは YAGNI を優先する。差し替え先が 1 つしかない trait は作らない。

## アーキテクチャ

全体に関わるものだけをここに書く。機能ごとの制約は `.claude/rules/` にあり、`paths` に合うファイルを読むと読み込まれる。まだファイルを読んでいない段階で設計するときや、新しいファイルを作るときは、関係するルールを先に読む。

- `src/main.rs` は起動だけを受け持つ。
- アクションやダイアログのボタンは、そのウィンドウの更新の中で届く。その間に同じウィンドウの `handle.update` は失敗するので、ウィンドウをまたぐ処理は `cx.defer` で更新の外に出す。
- キーの割り当ては `src/keymap/operations.rs` の表に置き、`KeyBinding` を直接足さない（組の切り替えと利用者の上書きで、`src/keymap.rs` がすべて作り直す。`.claude/rules/keymap.md`）。必ず文脈（`Welcome`・`Workbench`・`FileWindow`・`Settings` などの `key_context`。どこでも効かせるなら部品の `Root`）を付ける。GPUI は文脈のない割り当てを最も深い文脈と同じ深さとして扱うので、どの文脈の割り当てよりも勝ってしまう。以下のキーは、既定の JetBrains の組のもの。⌘W は、ウェルカム画面と設定ではウィンドウを閉じ、プロジェクトと単体のファイルのウィンドウでは前面のタブを閉じる（タブがなければウィンドウを閉じる）。ツールウィンドウにフォーカスがあれば、どれでもそのパネルだけを閉じる（ターミナル・実行・デバッグは前面のタブを閉じ、タブがなくなればパネルを閉じる）。
  - タブの操作のキー（⌘W・⌘T・⌘⇧[・⌘⇧]）は、エディタ（`EditorTabs`）とターミナル（`TerminalTabs`）・実行（`RunTabs`）・デバッグ（`DebugPanel`。どちらも ⌘T はない）で同じキーを使い、フォーカスのある側のタブに効かせる。それぞれの文脈に割り当て、`Workbench`・`FileWindow` の文脈の ⌘W はエディタのタブに向ける。
  - ターミナル（`Terminal` の文脈）は、キーを割り当ての後の `key_down` で受けるので、割り当てのあるキーはシェルに届かない。シェルに渡すべきキー（Ctrl の組み合わせ・Esc など）を、ターミナルの中で効く文脈に割り当てない。祖先の `Workbench` の割り当ても効いてしまうので、`keymap.rs` が `Workbench && !Terminal` のように外す。
- 制限モード: 信頼していないプロジェクト（正規化したパスで完全一致。親・子には及ばない）では、プロジェクトの中身に従ってプログラムを実行しうる機能を使わない。
  - Git は呼ばない（`.git/config` の設定で任意のコマンドが動くため。設定を個別に無効にする方式はとらない）。言語サーバーも起動しない。実行の構成も動かさず、デバッグもしない（見る・直す・ブレークポイントを置くのはよい）。
  - ターミナルは使える（利用者のシェルを、利用者が打ったとおりに動かすだけなので）。
  - 開いたときに確かめるダイアログを出し、制限モードの間は帯を出す。「ファイル」メニューから信頼を取り消せる。
- Git は、ライブラリ（libgit2・gitoxide）を埋め込まずに利用者の `git` コマンドを呼ぶ（`src/git.rs`。バイナリを増やさず、SSH・認証ヘルパー・`~/.gitconfig` もそのまま効く）。
  - `git` を呼ぶのは `git` モジュールだけで、子プロセスを待つのでバックグラウンドで呼ぶ。
- 子プロセスは、アプリがどう終わっても残さない。
  - 途中で止めてよいもの（言語サーバー・デバッグアダプタ・フォーマッタ・ダウンロード・`git grep`）は、`src/child_process.rs` の `ProcessGroup`（見張り付きのプロセスグループ）で起動する。シェルは `terminal/pty.rs`、ほかの `git` は `git` モジュールが止める（強制終了のときだけは、途中で止めると壊れるので、自分で終わるのに任せる）。`gh` は、アプリをどう終えても止めない。
  - 途中で切れると壊れる処理（ファイルの書き込み・リポジトリを変える `git`・`gh`。後の 2 つは `child_process::run_to_end` で起動する）と、子プロセスを止める処理は、`shutdown::of(cx).hold()` の印を持って終了を待たせる（上限は `src/shutdown.rs` の `LIMIT`。`on_app_quit` の Future は、GPUI が 200 ミリ秒しか待たない）。
- 利用者への知らせは `src/notifications.rs` の `Notice` を `cx.emit` で発行し、`window.push_notification` を直接呼ばない。`Workbench` が `show_notices` で受け、トーストと通知のツールウィンドウの両方に出す（`FileWindow` は、トーストだけを出す）。知らせを出すエンティティを足したら、`EventEmitter<Notice>` を実装して `show_notices` につなぐ（つながないと、何も出ない）。ウィンドウの外の処理（Dock のメニューなど）からは、`windows.rs` の `show_error` で手前のウィンドウに出す。
  - 一覧はウィンドウごとに持ち、保存しない。時刻は、描き直すタイマーが要らないよう、「〜分前」とせずに日時で出す。
- 画面の文は日本語・英語・韓国語で出す。使う場所に `tr!`・`tr_format!`（`src/localization.rs`）で 3 つを並べて書き、文字列を直接書かない（`.claude/rules/localization.md`）。テストは日本語で動く。
- アイコンは `src/assets.rs` の `Assets` に入っているものだけを使う。gpui-kit の既定のアイコンに、`icon_assets!` で選んだ Lucide のアイコンを足している（既定にないアイコンの名前は `gpui_kit::assets::IconName` にある）。ほかのアイコンを使うときは、そのリストに足す（1 つごとにバイナリが増える）。全アイコンを埋め込む `AllAssets` は使わない。
- アプリを放置しても動き続けるタイマーを足さない（動き続けてよいのは、フォーカスのあるエディタのカーソルの点滅だけ）。

## CLAUDE.md・ルールの運用

- CLAUDE.md や `.claude/rules/` などのルールは、コードを読むだけでは分からない、いま成り立っている不変条件（守るべき制約・境界・規約）を置く場所とする。
- 全体に関わる規約だけを CLAUDE.md に置き、特定の機能の制約は `.claude/rules/<機能>.md` に置いて `paths` で対象のファイルを絞る。同じことを両方に書かない。ファイルを足す・移す・名前を変えるときは、`paths` も直す。
- 設計判断の経緯・検討した代替案・変更履歴は書き足していかない。それらはコミットメッセージや PR に残す。
- 更新するときは追記で済ませず、全体を整理し直す。古くなった記述・重複・コードと食い違う記述はその場で削除・統合し、常に短く正しい状態を保つ。
