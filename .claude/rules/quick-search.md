---
paths:
  - "src/quick_search.rs"
  - "src/quick_search/**"
  - "src/workbench/search.rs"
  - "src/workbench/double_shift.rs"
  - "src/lsp/symbols.rs"
  - "src/search_frame.rs"
  - "src/file_structure.rs"
  - "src/file_symbols.rs"
  - "src/editor_tabs/structure.rs"
---

# どこでも検索と最近のファイル

- 索引も見張りも持たず、開くたびにファイルの一覧を調べる（`project_files.rs`）。除外したディレクトリの中は出さない。制限モードでは Git を使わずにディレクトリをたどる。
- ダイアログでなく、`Workbench` に重ねて描く。ダイアログは閉じる動きの間どこにもフォーカスがなく、選んだ操作をエディタに送れない。
- 操作は `keymap/operations.rs` の表のうち、`command` で書いたもの。エディタにフォーカスを戻してから、更新の外でアクションとして送る。メニューに操作を足したら、表にも足す。
- Shift の 2 度押しは `double_shift.rs` の純粋なロジックで見分ける。間にほかのキー・マウスを使ったときと、日本語の変換中は数えない。

## ファイルの構造

- 一覧は `EditorTabs` が持ち、`Workbench` と `FileWindow` がウィンドウの根元に描く（エディタの中に描くと、入力欄にエディタのキーが効く）。どこでも検索とは、同時に開かない。
- シンボルを得られないときは、一覧の中に理由を出す。黙って空にしない。
