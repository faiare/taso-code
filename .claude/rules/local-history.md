---
paths:
  - "src/local_history.rs"
  - "src/local_history/**"
  - "src/editor_tabs/local_history.rs"
  - "src/workbench/local_history.rs"
  - "src/file_tree/actions.rs"
  - "src/git_state.rs"
  - "src/git/operation.rs"
---

# ローカル履歴

- 利用者のファイルを書き換えるか消す処理を足したら、その直前の内容を `LocalHistory`（`src/local_history.rs`）に残す。いま通るのは、エディタの保存と読み直し・ファイルツリーの操作（`keeping`）・`GitState` の操作（`touched_by`）・競合の解決・前の版に戻す操作。
- 残せなくても、元の処理は止めない。残すのはバックグラウンドで行い、`shutdown` の印を持つ。
- 秘密の値のファイル・Git が無視するファイル・除外したディレクトリ・プロジェクトの外は残さない。Git が無視しているかを確かめられない間（制限モードのリポジトリ・読み終える前・中にある別のリポジトリ）も残さない。
- 版の一覧はメモリに持たず、使うたびにディスクから読む。ウィンドウどうし・プロセスどうしで同じ置き場所を使うので、変えるときは必ずロックを取る（`store.rs`）。
- 戻すときは、比べたときの内容のままであることを確かめる。なくなったファイルを作り直すときは、同じ場所のものを上書きしない。
