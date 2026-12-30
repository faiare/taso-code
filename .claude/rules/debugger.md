---
paths:
  - "src/debugger.rs"
  - "src/debugger/**"
  - "src/editor_tabs/breakpoints.rs"
  - "src/run_configurations/language_fields.rs"
  - "src/workbench/debugging.rs"
  - "src/message_transport.rs"
  - "src/e2e/debugging.rs"
---

# デバッグ

- デバッグは、Debug Adapter Protocol（DAP）で外のアダプタと話す。アダプタは同梱せず、利用者が入れたものを使うか、始めるときに確かめてからダウンロードする（仕組みは言語サーバーと同じ `lsp/download.rs`。保存先は `debug-adapters`）。デバッグしていない間は、プロセスもタイマーも動かさない。
- **言語を足すとき**は、`debugger/adapters/<言語>.rs` に `Language` を実装し、`adapters.rs` の `LANGUAGES` に 1 行、`debugger/session_tests/<言語>.rs` に本物のアダプタのテスト（`conforms`）を足す。画面・保存・`Session`・`Debugger` は言語を名前で見分けない。違いで分けたくなったら、`Language` か `Plan` に尋ねることを足す。
  - `artifact` は、その構成で足りないものだけを返す（利用者が入れたアダプタや、動いているものにつなぐときに、ダウンロードを尋ねない）。
  - `id` と欄の `key`・選択肢の値は保存に使うので、変えない。欄の名前などは画面の文なので `tr!` で書く。
  - `prepare` はバックグラウンドで動き、ビルドなどの子プロセスは `ProcessGroup` で起動する。`suggest` は制限モードでも呼ぶので、ファイルを読むだけにする。
  - 環境変数の値は秘密かもしれないので、エラー・出力・`Debug` に出さない。
- 層は、`message_transport.rs`（`Content-Length` の枠。言語サーバーと共用）→ `client.rs`（要求と応答）→ `process.rs`（アダプタの起動）→ `session.rs`（1 回のデバッグ。子のセッションを含む）→ `runs.rs` の `Debugger`（構成ごとのデバッグと、画面が使う状態）→ `panel.rs`・エディタの印。
- アダプタとの順序は、本物で確かめて決めてある。変えるときは、`cargo test debugger::session_tests -- --ignored` を流す（道具は `TASO_DEBUG_TOOLS` か `~/.cache/taso-debug-tools`）。
  - `launch` の応答は、`configurationDone` の後まで来ないアダプタがあるので、待たずに進める。
  - 再開とステップは、送ったときに「動いている」とする。止まっている間の番号（フレーム・変数）は再開で無効になるので、停止の番号が変わっていれば答えを捨てる。
  - `Plan::passing_stops` の理由の停止は、止まったことにしない。Dart は、頼まなくても isolate の始まり（`entry`）と終わり（`exit`）で停止を知らせ、自分で再開する。ほかの言語の `entry` は、本当に止まっていて利用者が再開するもの（`node --inspect-brk` につないだときなど）なので、無視しない。
  - 子のセッションは、親より先に切断する（js-debug は、親を先に切断すると答えない）。
  - debugpy につなぐ前に、接続を試さない（試すと、次の接続に答えなくなる）。debugpy の launcher は、プログラムを別のプロセスグループで動かすので、`adapters/python.rs` の見張り（`GUARD`）がないと、アプリの強制終了で残る。
  - つないだだけ（`Attach`）のプログラムは、終えるときにブレークポイントを外して再開してから切断する（Delve は、切断しただけでは止まったままになる）。起動したものは、再開せずに止める。
- ブラウザ（`chrome.rs`）: js-debug は Chrome をプロセスグループの外で起動するが、パイプでつなぐので、アダプタが強制終了しても閉じる（ポートでつなぐ設定にすると残る）。同じプロファイルは 2 つの Chrome で開けない。
  - ページと別の配信元のスクリプト（Laravel と Vite など）では、最初の読み込みですぐ動く行に、ブレークポイントが間に合わない（読み直せば止まる）。
- Swift（`swift.rs`）: テストは扱わない。`swift test` は XCTest と Swift Testing を別々の回で動かすので、1 回の起動では片方しか調べられない。
- Dart・Flutter（`dart.rs`）: Flutter のテストは、1 度に 1 つのファイルしかデバッグできない（`flutter test --start-paused` の制限）。1 行に止まる所がいくつもあると（`final sum = a + b` の宣言と足し算など）、ステップは同じ行の中を進む。`disconnect` だけではアプリが残るが、macOS のアプリと `flutter-tester` は、アダプタのプロセスグループごと止まる。
- ブレークポイント（`breakpoints.rs`）は、プロジェクトごとにアプリのデータディレクトリに保存し、リポジトリに書かない。行はディスクでなくエディタの本文に合わせ、編集・移動・削除に付いていく。アダプタには、行のずれは保存したときに、ほかの変更はすぐに送る。
  - 送るのは、その言語の扱う種類（`Language::file_types`）のファイルのものだけ。
- 制限モードでは、ブレークポイントを置く・直すことだけができ、`Debugger::start` が起動を断る。信頼を取り消すと、動いているものを止める。
- 行の左の印と、止まっている行の帯は、部品の `LineDecorationProvider` で描くたびに `Debugger` から作る。カーソルの行の背景は後から重ねて塗られるので、透ける色にしておく（`appearance/theme.rs`）。
- 止まっている間のホバー（`value_hover.rs`）は、選んでいるフレームのファイルでだけ、語とメンバーの参照だけを評価する（呼び出しと添字は、評価で何かが動きうるので尋ねない）。値がなければ言語サーバーの答えを出す。
- ツールウィンドウは、構成ごとのタブと、最後のブレークポイントのタブ。タブを閉じるキーは、前面のデバッグを終えて閉じ、ブレークポイントのタブならツールウィンドウを閉じる。
- 出力には行数と長さの上限を置く。変数の子は、開いたときにだけ取る。
- 画面のテストは、`adapters/fake.rs` の言語（ソースの行を順に「実行」する Python のアダプタ）を使う。テストのビルドにだけ入る。
