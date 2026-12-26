---
paths:
  - "src/dependencies.rs"
  - "src/dependencies/**"
  - "src/e2e/dependencies.rs"
---

# 依存の版（package.json・composer.json）

- 開いている `package.json`・`composer.json` の版と脆弱性は、`src/dependencies.rs` の `DependencyVersions`（プロジェクトごと）が持つ。行の右の版は `EditorTabs` が重ねて描き、脆弱性の警告と版の補完は `LanguageServers` がサーバーのものとまとめて出す（エディタの受け口は 1 つずつなので、直接付けない）。単体のファイルのウィンドウでは出さない。
- 入っている版は、ロックファイルと `node_modules` を読んで決める。npm や Composer は動かさない。読むだけなので、制限モードでも出す。
- パッケージの名前を外に送ってよいのは、信頼したプロジェクトで、設定（`dependencyVersions`）が有効で、公開のレジストリのものと分かるときだけ。`registries.rs`（別のレジストリの設定）と `installed.rs`（ロックファイルにある出どころ）が決め、迷うものは尋ねない。トークンは送らず、覚えない。
- 通信は `registry.rs` だけが行う。利用者の `curl` を `ProcessGroup` で動かし、https だけを使い、`~/.curlrc` を読まず、リダイレクトに従わない。応答の大きさと時間に上限を置く。
  - 尋ねるのは、開いたとき・依存の記述を変えて落ち着いたとき・ロックファイルかレジストリの設定が変わったとき・補完のときだけ。答えはメモリに覚え（失敗も短い間）、定期的に尋ね直さない。失敗は知らせない。
  - 応答は信頼しないデータとして扱う。題をマークダウンに入れるときは `status.rs` の `plain` を通す（説明を出しただけで、外の画像を取りに行かないように）。
- エディタの部品は編集のたびに診断を捨てるので、警告は編集のたびに出し直す。
- 版の比べ方と範囲は、npm（`semver.rs`）と Composer（`composer.rs`）で違う。`Ecosystem` を通して使う。
