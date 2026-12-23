---
paths:
  - "src/rewrite.rs"
  - "src/file_ops.rs"
  - "src/file_tree/actions.rs"
  - "src/workbench/refactoring.rs"
  - "src/lsp/refactoring.rs"
  - "src/lsp/refactoring_tests.rs"
  - "src/lsp/workspace_edit.rs"
  - "src/lsp/moved_imports.rs"
  - "src/e2e/refactoring.rs"
---

# 名前の変更と、移したファイルへの参照の書き換え

- 言語サーバー（`lsp/refactoring.rs`）は編集を集めるだけで、`workbench/refactoring.rs` がファイルツリーの操作（`FileOperation`）としてディスクに行う。1 度に取り消せるよう、`begin_step`・`run_step`・`end_step` でまとめる。
  - 開いているエディタを直接は変えず、ディスクの変更として反映する。そのため、尋ねる前に `flush` し、保存できていない変更のあるファイルは書き換えない。
  - `Rewrite` は、中身が作ったときのままのファイルだけを書き換える。書き換えを含む操作は、1 つでも失敗したらすべて戻す（`run_all`）。
  - サーバーの答えのうち、プロジェクトの外のファイル・ファイルの作成と削除は拒む（`ProjectEdit`）。
- ファイルツリーは、言語サーバーを使える間（`set_updates_references`）だけ、移動と名前の変更を `FileTreeEvent::Move` で `Workbench` に任せる。参照を書き換えられなくてもファイルは移し、書き換えていないことを必ず知らせる。

## サーバーごとの違い

- TypeScript は移す前に尋ねる。移すものごとに独立に答えるので、`moved_imports.rs` でまとめる。開いているファイルのプロジェクトしか調べないので、移すファイルを一時的に `didOpen` で見せる。vtsls は `willRenameFiles` に答えないので、`typescript.tsserverRequest` で尋ねる（位置は 1 から数える）。
- rust-analyzer は移す前に尋ねる。別のディレクトリへの移動には答えないので、尋ねずに知らせる。`foo.rs` の名前を変えるときは `foo/` も変える。
- php-taso-lsp は移す前に、移すものすべてを 1 度に尋ねる（分けて尋ねると、一緒に移すファイルの間の参照が食い違う）。移した先の名前は `composer.json` の `psr-4` から決め、決められないファイルや書き換えない参照は、サーバーが `window/showMessage` で知らせてくる。
- 準備の終わっていないサーバーの答えは揃っていないので、`connect` で待つ（起動した直後は `Running::unreported`）。
