---
paths:
  - "src/quick_search.rs"
  - "src/quick_search/**"
  - "src/workbench/search.rs"
  - "src/workbench/double_shift.rs"
  - "src/lsp/symbols.rs"
---

# どこでも検索と最近のファイル

- 索引も見張りも持たず、開くたびにファイルの一覧を調べる（`project_files.rs`）。除外したディレクトリの中は出さない。制限モードでは Git を使わずにディレクトリをたどる。
- ダイアログでなく、`Workbench` に重ねて描く。ダイアログは閉じる動きの間どこにもフォーカスがなく、選んだ操作をエディタに送れない。
- 操作は `commands.rs` に並べる。エディタにフォーカスを戻してから、更新の外でアクションとして送る。メニューに操作を足したら、ここにも足す。
- Shift の 2 度押しは `double_shift.rs` の純粋なロジックで見分ける。間にほかのキー・マウスを使ったときと、日本語の変換中は数えない。
