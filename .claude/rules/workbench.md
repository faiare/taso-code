---
paths:
  - "src/workbench.rs"
  - "src/workbench/**"
---

# 画面の骨組み

- `src/workbench.rs` の `Workbench` が画面の骨組みのビューで、描画と入力の受け口になる。状態は次の 2 つに分け、どちらも GPUI のウィンドウに依存しない純粋なロジックとして単体テストする。
  - `workbench/layout.rs`: どのツールウィンドウをどの辺（左・右・下）に置き、どれを開いているか。1 つの辺で開けるのは 1 つだけ。
  - `workbench/dock_sizes.rs`: ペインの幅・下パネルの高さ。閉じている間も値を残し、中央のエディタの最小の大きさを残すように丸める。ウィンドウに収まらないときは描く大きさ（`shown`）だけを詰め、覚えた値は変えない。
- ペインの開閉とリサイズは自前の状態と単独の `resize_handle` で行う。`ResizablePanelGroup` の `visible(false)` は、最初の描画で隠れていたパネルの既定サイズを捨てるので使わない。
- ツールウィンドウは `workbench/tool_window.rs` の `ToolWindow` に列挙し、中身は `Workbench::render_tool_content` で振り分ける。機能を実装するときは、そのバリアントのサンプル（`render_sample`）を置き換える。
  - ファイルツリーと Git は、変わらない間は前のフレームの描画を使い回す（`unless_changed`）。エディタでの入力やタブの開閉のたびに、行の多いパネルまで描き直さないため。この 2 つのビューは、描画で読む状態が変わったら必ず `notify` する。`render_frame` を使うテストは使い回しを無効にするので、通知の抜けに気づけない。
