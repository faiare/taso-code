---
paths:
  - "src/file_watcher.rs"
  - "src/workbench.rs"
  - "src/file_window.rs"
  - "src/file_tree.rs"
  - "src/exclusions.rs"
  - "src/editor_tabs.rs"
  - "src/git_state.rs"
  - "src/lsp.rs"
  - "src/lsp/watched_files.rs"
---

# ファイルの見張り

- ファイルの変更は `src/file_watcher.rs` の `FileWatcher`（`notify`）が見張り、まとめて `FileChanges` で知らせる。`Workbench` が受けて、ファイルツリー・エディタ・`Exclusions`・`GitState` などの `files_changed` に渡す。見張るだけなので制限モードでも動かす。
  - 単体のファイルのウィンドウは、開いているファイルを 1 つずつ見張る（`FileWatcher` にはファイルのパスも渡せる）。
  - 変更が大量でもメモリが増えないよう、覚えるパスに上限を置く。超えたら `needs_rescan` になるので、受ける側は必ず両方に対応する。
  - `.git` がプロジェクトの外にある（サブディレクトリを開いた・`git worktree`）ときは、`.git` を別に見張る。
