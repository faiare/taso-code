---
paths:
  - "src/lsp.rs"
  - "src/lsp/**"
  - "src/download_dialog.rs"
---

# 言語サーバー

- 言語サーバーは `src/lsp.rs` の `LanguageServers`（プロジェクトごとのエンティティ。信頼したときだけ `Workbench` が作る）。
  - サーバーは、その言語のファイルを最初に開いたときに、言語の枠（`ServerKind`）ごとに 1 つ起動する。探す順は、プロジェクト・`PATH`（GUI から起動すると入らない `~/.cargo/bin`・`~/.volta/bin`・Homebrew も足す）→ ダウンロード済み → 利用者に確かめてからダウンロード（`lsp/servers.rs`・`lsp/download.rs`）。断られたら、そのウィンドウでは尋ね直さない。一緒に使うサーバーは `start` にまとめて渡し、確認を 1 つのダイアログにする。
  - サーバーは、見張り（`client.rs` の `ProcessGroup`）をリーダーにしたプロセスグループで起動し、グループごと止める。標準入力が閉じても終わらないサーバーや孫のプロセスがあり、残ると macOS が「バックグラウンドで実行中」と出す。アプリが強制終了されても、見張りがパイプの切断に気づいて止める。
  - 1 つのファイルを複数のサーバーに見せられる。送った内容・診断はサーバーごとに持ち（`ServerView`）、エディタの受け口は 1 つずつなので `lsp/combined.rs` でまとめる（補完は合わせて、前のサーバーと同じ名前の候補を後のものから除き、ホバーと定義は先に届いた中身のある答え）。診断は位置の順に並べてからエディタに渡す。
  - rust-analyzer には自分で見張らせず、変更を `files_changed` で知らせる（見張らせると、ディレクトリの数に応じて準備が数十秒延びる）。知らせはファイルごとでないと効かないので、ディレクトリの移動と `needs_rescan` は、`lsp/rust_files.rs` が持つ一覧でファイルごとに直す（ビルドのたびに準備をやり直さないよう、起動し直さない）。プロジェクトの外のファイルの変更は知らせない。

## 入手と設定

- Node.js（vtsls・HTML/CSS/JSON）と PHP（Laravel LSP）は利用者のものを使う。見つからなければ、ダウンロードを尋ねずに知らせる。
- ダウンロードは、取得先・バージョン・ハッシュをアプリに組み込んで固定する。1 つのファイルは利用者の `curl`（https のみ）で取り（進み具合は `--progress-bar` の出力から読む。npm は割合を出さない）、ハッシュを確かめてから `gunzip`・`tar` で展開する。npm のパッケージは、依存まで固定した `lsp/packages/<名前>/package-lock.json` を組み込み、`npm ci --ignore-scripts` で入れる（ハッシュは npm が確かめる。`resolved` は registry.npmjs.org だけで、テストで確かめている）。置き場所はアプリのデータディレクトリの `servers/<名前>/<バージョン>/`。サーバーを上げるときは、全 OS・CPU 分の URL とハッシュ、または lockfile を差し替え、`cargo test -- --ignored` で実際に入れて確かめる。テストは `LanguageServers::new` に `None` を渡し、ダウンロードを使わない。
- サーバーに渡す設定（`workspace/configuration` への答え）は `servers::installed_launch` で決める。HTML/CSS/JSON は、検証を有効にする設定を渡さないと診断を出さず、`provideFormatter` を渡さないと整形できることを宣言しない。

## TypeScript

- TypeScript は、ファイルから最も近い `node_modules/typescript` で決める。7 以降はそのネイティブの `tsc`、6 以前は vtsls（`vtsls.autoUseWorkspaceTsdk` でプロジェクトの TypeScript を使わせる）、なければダウンロードした TypeScript 7 の `tsc`。
- TypeScript には `--runExternalCode` を渡さない（プロジェクトのプラグインを動かさない）。

## プロトコル

- エディタは列を文字で、サーバーは UTF-16 など（`positionEncoding`）で数えるので、位置は `lsp/position.rs` で必ず変換する。エディタはスニペットを展開できないので、補完ではスニペットを求めない。それでも返すサーバー（HTML/CSS/JSON）の候補は、`lsp/snippet.rs` で平文に直してから渡す（カーソルは最初に入力する場所に置く）。
- 補完は、語を打つたびに自動で尋ねる。エディタは受け取った候補をそのまま出すので、`lsp/completion_items.rs` で打ちかけの語に合うものに絞って並べ、置き換える範囲のない候補には範囲を付ける（サーバーの多くは、絞り込まずにすべての名前を返す）。
  - エディタが渡すきっかけの文字（打ちかけの語が入る）は、そのまま送らない（TypeScript 7 は、宣言していない文字をエラーにする）。語の途中は `Invoked` として、宣言した文字だけを `TriggerCharacter` として送る。
  - エディタは編集を知らせ終える前に補完を尋ねるので、更新が終わってから送る（先に送ると、サーバーは打つ前の本文で答える）。
- 送るパラメータの最上位の `null` は除く（`null` を拒むサーバーがある）。
- 応答を待っている要求は、待つ側が捨てるとサーバーに取りやめを知らせる（`client.rs` の `InFlight`）。要らなくなった要求の Future を持ち続けない。
