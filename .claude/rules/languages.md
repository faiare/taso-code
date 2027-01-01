---
paths:
  - "src/languages.rs"
  - "src/languages/**"
  - "src/file_types.rs"
  - "crates/tree-sitter-blade/**"
  - "crates/tree-sitter-tokens/**"
  - "Cargo.toml"
---

# 言語の判定とハイライト

- 言語の判定は `src/languages.rs`（拡張子より先に、`.env.local`・`Dockerfile` などの名前で決める）。言語サーバーもこの名前で選ぶので、書式の違うファイルを `json` などに含めない（誤った診断が出る）。
  - Dockerfile の慣例の名前は `is_containerfile` だけで決め、ファイルのアイコンもこれに従う。
- 利用者は、ステータスバーでファイルごとに種類を選び直せる（`src/file_types.rs`）。開いているファイルの種類は、`language_for` でなく `OpenFile::language` か `file_types::language_of` で決める（ファイルのアイコン・差分・プレビューできるかは、名前だけで決める）。
  - 言語を足したら、`file_types.rs` の一覧にも足す。
  - フォーマッタには、選んだ種類の拡張子を足した名前を渡す（`formatter.rs` の `named_as`）。
- ハイライトする文法は、gpui-component にあるものは `Cargo.toml` の `tree-sitter-*` フィーチャーで、ないものは文法のクレートを足して `src/languages/grammars.rs` で組み込む。クエリ（`languages/queries/*.scm`）のキャプチャには、テーマに色のある名前だけを使う（部品やクレートに付属のクエリは、空だったり色のない名前を使っていたりする）。
  - 部品は、同じ範囲のキャプチャが続くと先のものだけを使う（tree-sitter の慣例と逆）。細かい条件のパターンを先に、すべての名前に当てるものを最後に書く。付属のクエリは後のものが勝つ前提なので、そのまま使うと変数や型の色が消える。
  - 変数・引数・型・モジュールなどの名前は、本文の文字の色のままにしない（`languages/tests/names.rs` が、言語ごとのコードで確かめる）。句読点と演算子には色を付けない。
  - 1 つごとにバイナリが増えるので、足す前に大きさを測る。約 1 MB を超えるものは入れない。`.h` は C として読む。`.env`・`.gitignore` などの単純な書式は、properties の文法を共有する。
  - Java・Kotlin・Swift・C#・C++・Dart・SQL・Ruby は、自作の `crates/tree-sitter-tokens` を共有する（公開されている文法は、それぞれ約 1〜26 MB ある）。構文を読まずに、`src/scanner.c` が字句に分けるだけ。構文木の要らない所（組み込みの補完の `assist/outline`）は、同じスキャナを `src/stream.c` で直接動かす `read` で読む。言語の違いは、文字列・コメントなどの書き方は `Dialect`、キーワードなどの名前は言語ごとのクエリ（`tokens.scm` の前に足す。SQL は単独）に書く。
    - 後ろの語まで見るクエリのパターンは、先に届くものに負ける。後ろを見て決めることは、スキャナで節の種類を分ける。
    - 親のない隣り合う節のパターン（`(leading) . (name)`）を足さない。1 つでもあると、見えている範囲の色を求めるたびにファイル全体の語をたどり、大きいファイルのスクロールが重くなる。前の語で決めることも、スキャナの `After` で分ける。
    - 後ろを見る長さには上限（`MAX_LOOKAHEAD`）を付ける。語ごとに行やファイルの終わりまで見ると、時間が長さの二乗で増える。Blade の文法では、閉じていないものを終わりまでの 1 語にして、読み直さないようにする。
    - Ruby の `/`・`%`・`<<`・`?` は、前の語と前後の空白だけで、演算子か文字列の始まりかを決める（`opens_ruby_literal`）。式の始まる所（演算子や `if` の後）では必ず始まりにし、名前の後で迷うものは、取り違えて後ろをすべて文字列にしないよう、演算子にする。
    - `Frame` と `State` は語ごとに直列化されるので、大きくしない（言語ごとの項目は `union` で重ねる）。
    - `languages/tests/samples/` に、言語ごとの見本と、書きかけの壊れたコードと、その色を置いている。色を変えたら書き直して、差分を確かめる（`languages/tests/tokens.rs`）。
  - Astro と Svelte のクエリは、付属のもののように式をすべてつないで（`injection.combined`）読まない。離れた式の書きかけが、ほかの式の色を壊す。つなぐのは、Astro の、間に要素を挟む 1 つの式の中だけ。
  - ERB と EJS は、同じ文法（`<% %>` で分けるだけ）を使う。HTML の部分はつないで 1 つの文書として、コードはタグごとに分けて読む。部品の既定は、ERB のコードも JavaScript として読むので置き換えている。部品は injection を入れ子にしないので、`<script>` と `<style>` の中身には色が付かない。
  - Svelte の文法は `{@attach …}` を読めず、そのタグの残りの色が崩れる。
  - Blade の文法は自作（`crates/tree-sitter-blade`。公開されている文法は約 3 MB ある）。要素を入れ子にせずに平らに読み、PHP の式は語に分けるだけにして小さく保つ（キーワードの見分けなどはクエリで行う）。部品は injection を入れ子にしないので、`<script>`・`<style>` は Blade の文法が直接読む。`grammar.js` を変えたら `parser.c` を生成し直す（手順は `src/lib.rs`）。
