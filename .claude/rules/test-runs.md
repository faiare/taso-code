---
paths:
  - "src/test_runs.rs"
  - "src/test_runs/**"
  - "src/editor_tabs/test_marks.rs"
  - "src/workbench/testing.rs"
---

# テストの実行

- **言語や道具を足すとき**は、`test_runs/frameworks/<言語>.rs` に `Framework` を実装し、`frameworks.rs` の `FRAMEWORKS` に 1 行足す。画面・`TestRuns`・エディタの印は、言語を名前で見分けない。
  - `find`・`is_project`・`locate` は制限モードでも呼ぶので、ファイルを読むだけにする。
  - 名前をコマンドに入れるときは、道具の正規表現の記号を消してから、必ず `shell_word`（`shell_line`）を通す。
  - 結果は、機械向けの形でプロジェクトの外のファイル（`Request::report`）に書かせる。`cargo` の安定版にはないので、出力を `plain_text` で色を除いて読む。
- コマンドの形と結果の読み方は、本物の出力（`frameworks/samples/`）で決めてある。変えるときは、`cargo test test_runs::tool_tests -- --ignored` と `cargo test session_tests::test_frameworks -- --ignored` を流す（Rust のほかは、道具を入れたプロジェクトを `TASO_TEST_TOOLS` に置く）。
  - Pest は、データの行だけを選べないので、名前の単位で動かす。Vitest と Jest は、終わったときにだけ結果を書く。
  - js-debug は、変換するテストのファイルを入口で止めてブレークポイントを置く。Jest では、関数の宣言で始まるファイル（`import` も `require` もない）だけ、すぐ動く行のブレークポイントが間に合わないことがある（js-debug の設定では直らない）。
