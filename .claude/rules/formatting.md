---
paths:
  - "src/formatter.rs"
  - "src/formatter/**"
  - "src/lsp/formatting.rs"
  - "src/workbench/formatting.rs"
---

# コードの整形

- 整形は、プロジェクトのフォーマッタ → `.editorconfig` → 標準（`languages::indent_width` など）の順に従う。フォーマッタがなければ、残りの 2 つから決めた字下げで言語サーバーに整形させ、それもできなければ空白だけを整える（`editorconfig::tidy`）。
  - php-taso-lsp の `null` は「このファイルは整形しない」（メールの Blade・構文の誤りなど）で、空の一覧は「直すところがない」。`null` のときだけ、空白を整えるほうに移る。
- フォーマッタはプロジェクトの設定やコードを動かすので、制限モードでは使わない。`.editorconfig` は読むだけなので使う。
- フォーマッタが失敗したら、次の手段に移らずに知らせる（プロジェクトの決まりと違う形にしないため）。
- 開いているファイルは直接書き換えさせない。標準入出力で受け渡し、それができない PHP のフォーマッタには一時ファイルを渡す。結果は `EditorTabs::replace_text` でエディタの編集にし、待つ間に編集されていたら反映しない。
