---
paths:
  - "src/settings.rs"
  - "src/settings/**"
  - "src/appearance.rs"
  - "src/appearance/**"
  - "src/windows/settings_window.rs"
  - "src/welcome/first_run.rs"
---

# 設定

- 設定はアプリ全体で 1 つ（`src/settings.rs` の `Settings`。グローバル）。プロジェクトごとの設定は持たない。
  - 使う側は値を覚えずに、使うたびに `Settings` から読む。変わったことは `observe_global` で知る。変えるとすぐに効き、保存する（適用ボタンは置かない）。
  - 項目を足すときは、`Item` に足して、分類と名前を `settings/view/categories.rs` に決め（検索もこれを使う）、`settings/view.rs` に行を置いて既定に戻すボタンを付ける。`Item` と値の `key` は保存に使うので変えない。
  - 1 つの項目に複数の値をまとめるもの（言語ごとの整形など）は、`Settings::update` で、読み直した値の変えるところだけを直す。
- `settings.json` には既定と違うものだけを書く。手で編集されるので、知らない項目とおかしな値は読んだまま残し（使うときは既定にする）、読めないファイルは `settings.broken.json` などに残してから書き直して知らせる。変える前に読み直し、起動中の編集も失わない。
- 初めての起動（`settings.json` も最近のプロジェクトもない）では、ウェルカム画面で言語・テーマ・キーの組を尋ねる（`welcome/first_run.rs`）。閉じたら、何も選んでいなくても `settings.json` を書き、次から尋ねない。選択欄（`settings/view/choices.rs`）は設定の画面と同じもの。
- 設定の画面は、左の分類の一覧と、右のその中身。行は `labeled` で並べ、最小のウィンドウの幅でもはみ出さないようにする（`e2e/settings.rs` が 3 つの言語で確かめる）。
  - 開いたときのフォーカスは分類の一覧に置く。検索欄に置くと、カーソルの点滅でアプリが動き続ける。
  - 直さないと使われない設定は、中身に知らせを出し、一覧の分類にも印を付ける（`has_problem`）。
- キーマップの画面は `settings/keymap_view.rs`。値の読み方と割り当ては `keymap.md`。
- 配色は、ライトとダークのそれぞれで選び（`lightColors`・`darkColors`）、その上に利用者の色（`colors`）を重ねる。読めない値は、その分だけ無視して知らせる（`Settings::color_problem`）。
  - 組み込みの配色は `appearance/palette.rs` の小さな表。部品のテーマは、選ばれたときだけ `appearance/theme.rs` が組み立てる（起動時にすべてを組み立てない）。既定のままなら、部品のテーマをそのまま使う。
  - 配色の色は、文字なら 4.5:1、境目なら 3:1 に足りないと明暗を動かして使う。利用者が選んだ色は動かさない。すべての配色を `appearance.rs`・`status_color.rs`・`terminal/colors.rs` のテストが確かめる（`each_scheme`）。
  - 色を直接書かず、テーマの色を使う。決まった色が要るところは `contrast::readable` で背景に合わせる。
- フォントは等幅だけを使う（ターミナルの格子と、エディタの長い行の計算が前提にしている）。等幅かは文字の幅を測って決める。フォントが名乗る印は、日本語のフォントでは当てにならない。
  - 入っていないか等幅でない名前は、既定のフォントで表示して知らせる（GPUI は、等幅でないものを代わりに使う）。
  - 一覧は、画面を開いてからバックグラウンドで Core Text に尋ねる。GPUI で調べると、読み込んだすべてのフォントを持ち続ける。
- ツールの場所は `LanguageServers::search_path` で `PATH` の前に足す。フォーマッタにはすぐ効き、動いている言語サーバーには起動し直す（`rebuild_indexes`）と効く。`PATH` の区切りの文字を含むディレクトリは入れない（1 つでもあると、検索パス全体を作れない）。
