---
paths:
  - "src/git_log.rs"
  - "src/git_log/**"
  - "src/git_state.rs"
  - "src/git_menus.rs"
  - "src/git/log.rs"
  - "src/git/graph.rs"
---

# Git のツールウィンドウ

- ログ（`GitLog`）の左右のペインは、収まる限り幅を固定する（`fixed`）。ウィンドウに合わせて伸び縮みさせると、覚えた幅が開くたびにずれる。
- Git のツールウィンドウの左は `git_log/branch_list.rs` の `BranchList`、右の変更の一覧は `git_log/change_list.rs` の `ChangeList` で、`GitLog` にはイベントで知らせる。クリックは選ぶだけにし、ダブルクリックと Enter で開く（ブランチ・タグ・コミットはチェックアウト、ファイルは比較）。
  - 同じアクション（`SelectNext`・`Activate`・`FocusSearch` など）を 3 つの一覧で使い、内側のビューが先に受ける。検索欄で打った Enter で開かないよう、`Activate` は一覧にフォーカスがあるときだけ受ける。文字を割り当てるキー（Space）は、検索欄を含まない要素の文脈（`GitChanges`）に付ける。
  - ダブルクリックでのチェックアウトは `git_menus::check_out_ref`・`check_out_commit` を通す。ブランチを離れるときは必ず確かめる。
  - 競合しているファイルは、まとめてステージする対象に入れない（ステージすると解決済みになるため）。
- ログは一度に `LOG_PAGE` 件だけ読み、続きは「さらに読み込む」で足す。ブランチの範囲（`LogScope`）は `git` に絞らせ、グラフの線をつないだままにする。語・作者・期間（`git_log/commit_filter.rs`）は読み込んだ分だけを絞り、線がつながらないのでグラフを出さない。
- ファイル・ディレクトリの履歴は、`GitLog` がログの代わりに並べる（`show_history`）。並べるコミットは必ず `GitLog::commits` から取る。名前を変える前のコミットでは、当時のパス（`PathHistory::files`）で比べる。
