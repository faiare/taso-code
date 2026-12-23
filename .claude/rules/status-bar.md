---
paths:
  - "src/status_bar.rs"
  - "src/resource_usage.rs"
---

# ステータスバー

- ステータスバーは `src/status_bar.rs` の `StatusBar`。左にアプリ自身（子プロセスは含まない）の CPU とメモリ（`src/resource_usage.rs`）と言語サーバーのダウンロードの進み具合（`LanguageServers::downloads`）・準備中のサーバー（`preparing`）、右に前面のエディタのカーソルの位置と選択の大きさを出す。
  - 使用量は、ウィンドウがアクティブな間だけ `SAMPLE_INTERVAL` ごとに測り、表示が変わるときだけ描き直す。
  - driver で操作するウィンドウはアクティブにならないので、使用量は「–」のままになり、`cargo perf` にも計測の分は入らない。
