---
paths:
  - "src/exclusions.rs"
  - "src/exclusions/**"
  - "src/quick_search/project_files.rs"
  - "src/lsp/refactoring.rs"
---

# 除外するディレクトリ

- `src/exclusions.rs` の `Exclusions`（プロジェクトごとのエンティティ）が持つ。最初から除外するものの表と判定は `exclusions/rules.rs` の純粋な関数、走査は `exclusions/scan.rs`。利用者の決めたこと（除外・解除）は表より優先し、`ExclusionStore` に保存する。
  - 走査はバックグラウンドで、開いたときと、除外が変わりうる変更のあったときだけ行う。除外した中と `.git` には降りない。除外した中の変更（ビルドなど）では調べ直さない。表に目印を足せば、`is_relevant` もそれを見る。
  - ファイルを探す処理は `settled` で走査の終わりを待ち、そのときの `ExcludedDirs` を使う。描画では `excluded` を読むだけにする。
- 効かせるのは、探す処理だけ。除外したファイルも、ツリーに出し、開け、編集できる。
  - 参照の書き換え（`lsp/refactoring.rs` の `survey`）には使わない。除外したディレクトリの中のファイルを移したときに、言語サーバーに尋ねず、参照が壊れたままになるため。
