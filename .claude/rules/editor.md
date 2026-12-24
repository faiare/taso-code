---
paths:
  - "src/editor_tabs.rs"
  - "src/editor_tabs/**"
  - "src/document.rs"
  - "src/image_file.rs"
  - "src/image_view.rs"
  - "src/unopenable.rs"
  - "src/unsaved_dialog.rs"
  - "src/editing.rs"
  - "src/editing/**"
  - "src/languages/comments.rs"
---

# エディタ

- エディタは `src/editor_tabs.rs` の `EditorTabs`（中央のペイン）。gpui-component の `Editor`・`EditorState` を使い、ファイルツリーの `FileTreeEvent::Open` で開く。
  - ファイルの読み書きは `src/document.rs`。8 MB を超えるもの・バイナリ・UTF-8 でないものはエディタで開かない（保存すると壊れるため）。
  - テキストとして読めないものは、中身で確かめて画像ならタブに出し（`src/image_view.rs`。SVG はテキストとして開く）、ほかは理由とほかの開き方を案内する（`src/unopenable.rs`）。
    - 画像は、展開する前に大きさと画素数の上限を確かめる（`src/image_file.rs`）。描いた画像は GPUI のアトラスにも残るので、替えるとき・閉じるときに `drop_image` で手放す。アニメーションは、描き直しが続かないよう最初の 1 枚だけを出す。
    - 「既定のアプリで開く」は、信頼したプロジェクトで、開いてもプログラムが動かない形式（許可リスト）のときだけ出す。リンクは、リンク先で判断して、リンク先を開く。
  - ディスクで変わったファイルは、未保存の変更がなければ読み直し、あれば書き換えずに知らせる（`files_changed`）。自分の保存とは中身の指紋で見分ける。1 つのファイルの読み書きは、結果を反映し終えるまで `OpenFile::disk` のロックを持ち、同時に行わない（保存の途中の中身を、外での変更と取り違えるため）。
  - 編集が止まって `AUTO_SAVE_DELAY` が過ぎると自動で保存する。自動保存（`document::save_over`）は、外での変更を上書きせず、なくなったファイルを作り直さない。できなければ知らせて止め（`auto_save_paused`）、手動の保存か読み直しで解消したら再開する。
  - 未保存の変更があるまま、タブ・プロジェクトのウィンドウ・アプリを閉じるときは、自動保存を待たずに済ませてから閉じる。自動では保存できない変更が残るときだけ、`src/unsaved_dialog.rs` で保存するかを確かめる。アプリの終了は、`windows.rs` が持つ各ウィンドウの `Workbench` に尋ねる。

## 編集操作

- ステートメント補完・コメント・行の操作は `src/editing/` の純粋な関数で、本文とすべてのカーソルの選択（バイト）から、重ならない置き換えの並び（`TextChange`）を作る。書きかけのコードは構文解析できないので、構文木でなく字句（`editing/scanner.rs`）で判断する。
  - 操作はすべてのカーソルに効かせ、選択ごとの対象を `merge` でまとめて、同じ行や語には 1 度だけ行う。行コメントの付け外しと大文字・小文字の向きは、全カーソルの対象をまとめて決める。
- キーは `editor_tabs/commands.rs` が `EditorTabs > Input` の文脈に割り当てる（部品のキーより優先するため）。この文脈はエディタの中の検索欄にも届くので、エディタ自身にフォーカスがなければ `propagate` する。
  - Tab は、補完の候補が出ているときだけ確定に使い、ほかは `propagate` して部品の字下げに任せる。
- エディタへの反映は `begin_undo_group` でまとめ、1 度で取り消せるようにする。
