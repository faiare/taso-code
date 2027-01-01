---
paths:
  - "src/formatter.rs"
  - "src/formatter/**"
  - "src/editing/reformat.rs"
  - "src/lsp/formatting.rs"
  - "src/workbench/formatting.rs"
  - "src/settings/formatting.rs"
  - "src/settings/view/formatting.rs"
---

# コードの整形

- 整形の手段は、プロジェクトのフォーマッタ・言語サーバー・空白だけを整える（`editorconfig::tidy`）の 3 つ（`settings/formatting.rs` の `Method`）。既定ではこの順に試し、使えるものがなければ次に移る。使う手段と順番は、設定で、すべての言語と言語ごとに変えられる。
  - `.editorconfig` は手段ではなく、言語サーバーと空白の整形に使う字下げなどの決まり。書かれていなければ標準（`languages::indent_width` など）に従う。
  - 空白の整形はいつでもできるので、これより後の手段は試されない。設定では最後に置く。
  - 使える手段が 1 つもなければ、何もせずに知らせる。
  - php-taso-lsp・gql-taso-lsp・bash-taso-lsp の `null` は「このファイルは整形しない」（メールの Blade・構文の誤りなど）で、空の一覧は「直すところがない」。`null` のときだけ、次の手段に移る。
- Python は、整形に使うと分かる設定（Ruff の `format` の表・`[tool.black]`）の近いものを優先して選ぶ（`formatter/python.rs`）。`[tool.ruff]` は lint だけのこともあるので、`[tool.black]` があれば Black を使う。設定がなければ、入っていても使わない。
- `node_modules` のフォーマッタは、oxfmt（設定のファイルがあるとき）・Biome（同じ）・Prettier の順に選ぶ。oxfmt は整形しかしないが、Biome の設定は lint だけのこともある。
  - Astro と Svelte だけは、Prettier を Biome より先に選ぶ（Biome は、既定ではフロントマターや `<script>` しか整形しない）。Prettier は、その言語のプラグイン（`prettier-plugin-astro`・`prettier-plugin-svelte`）が入っているときだけ使う。`--plugin` で渡すと設定に書かれたプラグインが外れるので、ファイルの種類が分からないと断られたときだけ、渡してやり直す。
- oxlint の `--fix` は整形に使わない。標準入力を受けず、一時ファイルに渡すと、パスで決まる設定（`overrides`・入れ子の設定）が効かずに違う形に直す。
- 設定の画面でフォーマッタを選んだ言語では、それだけを探す（`Formatter::find` の `chosen`）。フォーマッタの設定のファイルがなくても使い、入っていなければ、ほかのフォーマッタに替えずに次の手段に移る。
- フォーマッタはプロジェクトの設定やコードを動かすので、制限モードでは使わない。`.editorconfig` は読むだけなので使う。
- フォーマッタが失敗したら、次の手段に移らずに知らせる（プロジェクトの決まりと違う形にしないため）。標準入力で渡して何も出さずに成功したら、除外されたファイルとみなして元のままにする。
- 開いているファイルは直接書き換えさせない。標準入出力で受け渡し、それができない PHP のフォーマッタには一時ファイルを渡す。結果は `EditorTabs::replace_text` でエディタの編集にし、待つ間に編集されていたら反映しない。

## 選択範囲だけの整形

- 選択があれば、同じ優先順で選んだ手段で選択範囲だけを整形する。その手段が範囲を指定できなければ、全体の整形や別の手段に切り替えず、名前を添えて知らせる（空白でない文字をすべて選んでいるときは、全体の整形と同じ）。言語サーバーは `textDocument/rangeFormatting` を宣言しているときだけ使う。
- 範囲を指定できるかは `formatter.rs` の `PartOption` で決める。Prettier は、JavaScript・TypeScript・JSON・GraphQL だけで使う（ほかの言語では、成功しながら範囲を無視するか、全体を整形する）。rustfmt は nightly だけが対応し、安定版はオプションを断るので、それを非対応として知らせる。
- フォーマッタは範囲を行や文に広げるので、選択の外の変更は `editing/reformat.rs` の `stays_near` が認める範囲（選択の行、そこで開閉する括弧かブロック、空行を挟まずに続く行）だけを許し、それを超える結果は反映しない（Black は、離れたブロックの字下げも直すことがある）。
