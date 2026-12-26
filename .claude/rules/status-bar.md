---
paths:
  - "src/status_bar.rs"
  - "src/file_types.rs"
---

# ステータスバー

- ステータスバーは `src/status_bar.rs` の `StatusBar`。左に vim のモードと言語サーバーのダウンロードの進み具合（`LanguageServers::downloads`）・準備中のサーバー（`preparing`）、右に前面のエディタのカーソルの位置と選択の大きさ・ファイルの種類（クリックで選び直せる）を出す。
  - `StatusBar::unless_changed` で出し、変わらない間は描画を使い回す。描画で読むものが変わったら、自分で `notify` する。
  - エディタはカーソルの点滅でも `notify` するので、位置か選択の大きさが変わったときだけ描き直す。
