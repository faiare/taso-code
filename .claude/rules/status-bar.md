---
paths:
  - "src/status_bar.rs"
  - "src/file_types.rs"
  - "src/breadcrumbs.rs"
  - "src/library_files.rs"
---

# ステータスバー

- ステータスバーは `src/status_bar.rs` の `StatusBar`。左に vim のモードと前面のファイルのパンくず・言語サーバーのダウンロードの進み具合（`LanguageServers::downloads`）・準備中のサーバー（`preparing`）、右に前面のエディタのカーソルの位置と選択の大きさ・ファイルの種類（クリックで選び直せる）を出す。
  - パンくず（`src/breadcrumbs.rs`）は、プロジェクトの中ならクリックでファイルツリーに移る。長ければ、ほかの項目でなくパンくずを上の階層から隠す。
  - 標準ライブラリと依存のファイルは、`src/library_files.rs` がパスで見分け、置き場所の代わりにライブラリの中での名前を出す（実際のパスはツールチップ）。ty・php-taso-lsp・sourcekit-lsp は、宣言の写しをキャッシュや一時ディレクトリに書き出して答える。写しとダウンロードしたサーバーのファイル（`belongs_to_server`）は、書き換えてもサーバーの答えとずれるだけなので、読み取り専用で開く。サーバーの版を上げるときは、書き出す場所が変わっていないかを確かめる。
  - `StatusBar::unless_changed` で出し、変わらない間は描画を使い回す。描画で読むものが変わったら、自分で `notify` する。
  - エディタはカーソルの点滅でも `notify` するので、位置か選択の大きさが変わったときだけ描き直す。
