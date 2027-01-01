---
paths:
  - "src/rewrite.rs"
  - "src/file_ops.rs"
  - "src/file_tree/actions.rs"
  - "src/workbench/refactoring.rs"
  - "src/workbench/code_actions.rs"
  - "src/lsp/refactoring.rs"
  - "src/lsp/refactoring_tests.rs"
  - "src/lsp/workspace_edit.rs"
  - "src/lsp/cargo_checks.rs"
  - "src/lsp/code_actions.rs"
  - "src/lsp/code_actions/**"
  - "src/lsp/code_actions_tests.rs"
  - "src/lsp/moved_imports.rs"
  - "src/e2e/refactoring.rs"
  - "src/e2e/code_actions.rs"
---

# 名前の変更・参照の書き換え・コードアクション

- 言語サーバー（`lsp/refactoring.rs`）は編集を集めるだけで、`workbench/refactoring.rs` がファイルツリーの操作（`FileOperation`）としてディスクに行う。1 度に取り消せるよう、`begin_step`・`run_step`・`end_step` でまとめる。
  - 開いているエディタを直接は変えず、ディスクの変更として反映する。そのため、尋ねる前（コードアクションは、選ばれた後）に `flush` し、保存できていない変更のあるファイルは書き換えない。
  - `Rewrite` は、中身が作ったときのままのファイルだけを書き換える。書き換えを含む操作は、1 つでも失敗したらすべて戻す（`run_all`）。全文検索の置換だけは、ファイルどうしに関わりがないので戻さない（`run_each`）。
  - サーバーの答えのうち、プロジェクトの外のファイル・ファイルの作成と削除は拒む（`ProjectEdit`）。すでにあるファイルへの `ignoreIfExists` 付きの作成だけは、何もせずに通す（vtsls が、編集するファイルに必ず付ける）。
- 名前を変えられるかは、新しい名前を尋ねる前に `prepareRename` で確かめる（`prepare_rename`）。宣言していないサーバー（CSS・HTML）と準備中のサーバーには尋ねず、すぐにダイアログを開く。変えられない理由は、確定した後の `rename` の答えで知らせる。
- ファイルツリーは、言語サーバーを使える間（`set_updates_references`）だけ、移動と名前の変更を `FileTreeEvent::Move` で `Workbench` に任せる。参照を書き換えられなくてもファイルは移し、書き換えていないことを必ず知らせる。

## コードアクション

- 尋ねるのは利用者が求めたとき（⌥Enter と、インポートの整理）だけにする。カーソルの動きに合わせて尋ねない（電球も出さない）。
- メニューは部品のもの（`ToggleCodeActions`・`CodeActionProvider`）を使う。部品は、尋ねる先や候補がなくても何も言わないので、`Workbench::before_code_actions`（受け口がないとき）と `lsp/code_actions.rs`（候補がないとき）が知らせる。
- 部品には番号だけを渡し、サーバーの答えは `Offers` に持つ。診断と候補の `data` は、変えずに返す。
- rustc の修正の位置は、最後の `cargo check` のときのまま動かない。調べた中身（`lsp/cargo_checks.rs`）がいまの本文と違う間は、候補から除く。
  - rust-analyzer は、rustc の修正と自分の修正を区別する印を付けない。自分の編集は `documentChanges`、rustc の修正は `changes` で返すことで見分ける。
  - 調べた中身は、`cargo check` が始まったときにディスクから読む（保存を知らせる時点のエディタは、もう編集されているかもしれない）。結果が届くまでは、前の中身のものとして扱う。
  - ディスクだけの変更（適用した修正も）では `cargo check` は走らず、閉じて開き直しても古い診断が残る。なので、ファイルを閉じても忘れない。
- コマンドは、サーバーが `executeCommandProvider` で宣言したものだけを実行する。ほかはクライアントが実装するものなので、候補から除く（CSS の `_css.applyCodeAction` だけは、編集に直す）。
- サーバーの求める `workspace/applyEdit` は、選ばれたコマンドを実行している間（`AcceptedEdits` を持つ間）だけ受け入れる。答えるのは、エディタに反映し終えてから。反映する前に届いていた編集は、古い本文に対するものとして版を確かめる。
- インポートの整理（`organize_imports`）は、メニューを出さずに `source.organizeImports` を適用する。TypeScript 7 は下位の種類（`source.organizeImports.ts`）で宣言し、答える。
  - rust-analyzer はこの種類を持たないので、`code_actions/rust_imports.rs` が、rustc の警告を直すものと `remove_unused_imports` の両方が同じように直す `use` だけを消す。どちらも単独では使わない（前者はテストだけで使うものを、後者はマクロの中で使うものと `pub use` を消す）。
  - 警告の位置も `cargo check` のときのままなので、警告の名前が、いまの本文のその位置にあるものだけを使う。

## サーバーごとの違い

- TypeScript は移す前に尋ねる。移すものごとに独立に答えるので、`moved_imports.rs` でまとめる。開いているファイルのプロジェクトしか調べないので、移すファイルを一時的に `didOpen` で見せる。vtsls は `willRenameFiles` に答えないので、`typescript.tsserverRequest` で尋ねる（位置は 1 から数える）。`.vue` を含むものと、Vue のプラグインを入れた vtsls が動いているときは、`.vue` の中の参照も調べられるそちらに尋ねる（`by_script_server`）。`.astro` と `.svelte` も、`tsc` に見せるプロジェクトでは同じに尋ねる（`.svelte` の中の参照は書き換わらない。`lsp.md`）。
- rust-analyzer は移す前に尋ねる。別のディレクトリへの移動には答えないので、尋ねずに知らせる。`foo.rs` の名前を変えるときは `foo/` も変える。
- php-taso-lsp は移す前に、移すものすべてを 1 度に尋ねる（分けて尋ねると、一緒に移すファイルの間の参照が食い違う）。移した先の名前は `composer.json` の `psr-4` から決め、決められないファイルや書き換えない参照は、サーバーが `window/showMessage` で知らせてくる。
- 準備の終わっていないサーバーの答えは揃っていないので、`connect` で待つ（起動した直後は `Running::unreported`）。
