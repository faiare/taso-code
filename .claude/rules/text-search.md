---
paths:
  - "src/git/grep.rs"
  - "src/git/path_filter.rs"
  - "src/text_search.rs"
  - "src/workbench/find_in_files.rs"
---

# ファイルの中身の検索

- 索引は持たず、`git grep --no-index` を呼ぶ（`git/grep.rs`。リポジトリでなくても動く）。`.gitignore` は見ず、外すのは除外したディレクトリ（`exclusions.rs`）と `.git` の中だけ。制限モードでは `git` を呼ばず、理由を出す。
  - 除外は pathspec で渡し、`git` に中へ降りさせない。引数の長さの上限に入らない分だけ、結果から除く。
  - 対象の絞り込み（`git/path_filter.rs`）も pathspec で渡す。利用者の文は必ず `:(icase,literal)` か `:(icase,glob)` の後に置き、`git` の特別な記法を効かせない。`*` などを含まないパスは `literal` にする（`glob` だと、記号を含む名前のときに `git` がほかのディレクトリまで読む）。
  - 正規表現は `--perl-regexp`（`-E` の方言は OS で違う）。言語の設定がなくても日本語を文字として扱い、エラーの文も英語に決まるよう、`LC_ALL` を渡す。
  - 一致した所は、`--color=always` の印から読み取る。色の設定はすべて引数で渡し、利用者の設定に左右させない。
- 出力は流しながら読み、行の数（`MAX_LINES`）と 1 行の長さ（`MAX_LINE`）に上限を置く。上限に達したか、次の検索が始まったら `git` を止める（`GrepCancel`。`Running` を落とすと止まる）。
- 検索の前に、開いているファイルの自動保存を済ませる（`EditorTabs::flush`）。自動では保存できないものは上書きせず、ディスクの内容で探す。検索を取りやめても、始めた保存は終わらせる。
