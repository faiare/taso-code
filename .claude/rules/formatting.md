---
paths:
  - "src/formatter.rs"
  - "src/formatter/**"
  - "src/editing/reformat.rs"
  - "src/lsp/formatting.rs"
  - "src/workbench/formatting.rs"
---

# コードの整形

- 整形は、プロジェクトのフォーマッタ → `.editorconfig` → 標準（`languages::indent_width` など）の順に従う。フォーマッタがなければ、残りの 2 つから決めた字下げで言語サーバーに整形させ、それもできなければ空白だけを整える（`editorconfig::tidy`）。
  - php-taso-lsp の `null` は「このファイルは整形しない」（メールの Blade・構文の誤りなど）で、空の一覧は「直すところがない」。`null` のときだけ、空白を整えるほうに移る。
- Python は、整形に使うと分かる設定（Ruff の `format` の表・`[tool.black]`）の近いものを優先して選ぶ（`formatter/python.rs`）。`[tool.ruff]` は lint だけのこともあるので、`[tool.black]` があれば Black を使う。設定がなければ、入っていても使わない。
- フォーマッタはプロジェクトの設定やコードを動かすので、制限モードでは使わない。`.editorconfig` は読むだけなので使う。
- フォーマッタが失敗したら、次の手段に移らずに知らせる（プロジェクトの決まりと違う形にしないため）。標準入力で渡して何も出さずに成功したら、除外されたファイルとみなして元のままにする。
- 開いているファイルは直接書き換えさせない。標準入出力で受け渡し、それができない PHP のフォーマッタには一時ファイルを渡す。結果は `EditorTabs::replace_text` でエディタの編集にし、待つ間に編集されていたら反映しない。

## 選択範囲だけの整形

- 選択があれば、同じ優先順で選んだ手段で選択範囲だけを整形する。その手段が範囲を指定できなければ、全体の整形や別の手段に切り替えず、名前を添えて知らせる（空白でない文字をすべて選んでいるときは、全体の整形と同じ）。言語サーバーは `textDocument/rangeFormatting` を宣言しているときだけ使う。
- 範囲を指定できるかは `formatter.rs` の `PartOption` で決める。Prettier は、JavaScript・TypeScript・JSON・GraphQL だけで使う（ほかの言語では、成功しながら範囲を無視するか、全体を整形する）。rustfmt は nightly だけが対応し、安定版はオプションを断るので、それを非対応として知らせる。
- フォーマッタは範囲を行や文に広げるので、選択の外の変更は `editing/reformat.rs` の `stays_near` が認める範囲（選択の行、そこで開閉する括弧かブロック、空行を挟まずに続く行）だけを許し、それを超える結果は反映しない（Black は、離れたブロックの字下げも直すことがある）。
