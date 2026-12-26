---
paths:
  - "src/git_log.rs"
  - "src/git_log/**"
  - "src/commit_panel.rs"
  - "src/commit_panel/**"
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
  - 変更の一覧の行は `git_log/change_rows.rs` の純粋な関数が並べる（平らかディレクトリの入れ子か）。コミットのツールウィンドウも、同じ `ChangeList` をチェックボックス付きで使う。
- ログは一度に `LOG_PAGE` 件だけ読み、続きは「さらに読み込む」で足す。ブランチの範囲（`LogScope`）は `git` に絞らせ、グラフの線をつないだままにする。語・作者・期間（`git_log/commit_filter.rs`）は読み込んだ分だけを絞り、線がつながらないのでグラフを出さない。
- ファイル・ディレクトリの履歴は、`GitLog` がログの代わりに並べる（`show_history`）。並べるコミットは必ず `GitLog::commits` から取る。名前を変える前のコミットでは、当時のパス（`PathHistory::files`）で比べる。

# コミットのツールウィンドウ

- `src/commit_panel.rs` の `CommitPanel`。初めて開いたときに `Workbench` が作る（起動時の仕事とメモリを増やさない）。
- コミットに入れるのは、いつもステージ済みの変更だけ（`-a` もパスも渡さない）。チェックはステージそのもので、一部だけをステージしたファイルの残りを、利用者が選ばないまま足さない。フックは飛ばさない。
- メッセージは `git` の標準入力に渡す。書きかけ（`draft`）は、直前のコミットを直している間の文と分けて持ち、成功したときだけ消す。
- 直すコミットは `oid` で渡し、`Repository::perform` が直前に HEAD と照らす。スタッシュも番号でなく `oid` で渡し、直前に番号を引き直す。取り出しは「適用できたら消す」とし、競合したら残す。
- コミットとスタッシュの前に、開いているファイルを保存する（`save_then_run`）。保存できないものがあればやめる。
- スタッシュの一覧は、そのタブを出している間だけ、`GitState::full_reloads` が変わったら読む。
