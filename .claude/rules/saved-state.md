---
paths:
  - "src/app_data.rs"
  - "src/project_states.rs"
  - "src/bookmarks.rs"
  - "src/editor_tabs/bookmarks.rs"
  - "src/exclusions.rs"
  - "src/file_types.rs"
  - "src/run_configurations.rs"
  - "src/test_runs/places.rs"
  - "src/commit_panel/saved.rs"
  - "src/recent_projects.rs"
  - "src/trust.rs"
  - "src/window_state.rs"
  - "src/workbench.rs"
  - "src/workbench/saved_panes.rs"
  - "src/workbench/session.rs"
  - "src/editor_tabs.rs"
  - "src/editor_tabs/saved_tabs.rs"
  - "src/editor_tabs/recent.rs"
  - "src/file_tree.rs"
  - "src/file_tree/rows.rs"
---

# 保存する状態

## 置き場所と形式

- アプリのデータの置き場所は `app_data::file` で決める。`app_data::init` を呼ばなければ `None`（保存しない）になるので、既定の場所（`default_dir`）は `main` だけが渡す。
- 最近開いたプロジェクト（`src/recent_projects.rs`）と信頼したプロジェクト（`src/trust.rs`）はグローバルに持ち、OS のアプリのデータディレクトリ（macOS は `~/Library/Application Support/taso-code/`）に 1 行 1 パスで保存する。読み書きと、バックグラウンドで順番に書く仕組みは `src/app_data.rs` が持つ。
- アプリ全体の設定は `settings.json`（`settings.md`）。
- プロジェクトごとに覚える状態（ウィンドウ・ペイン・開いているファイル・除外するディレクトリ・ツリーで分けて出すディレクトリ・選んだファイルの種類・最近のファイル・実行の構成・ブレークポイント・ブックマーク・テストを動かす場所・書きかけのコミットメッセージと変更の並べ方）は、`src/project_states.rs` の `ProjectStateStore`（グローバル）に `ProjectState` を実装した型で載せる。記録すると、少し待ってからアプリのデータディレクトリに保存する（1 行 1 プロジェクト）。
  - 選んだファイルの種類・最近のファイル・ブレークポイント・ブックマークはパスごとに覚え、アプリの中での移動・削除に合わせる。外で消えたファイルは、ブランチの切り替えで戻ることがあるので忘れず、数の上限で古いものから捨てる（ブレークポイントとブックマークは、利用者が置いたものなので捨てない）。単体のファイルのウィンドウでは、ファイルの種類だけを `/` のプロジェクトとして覚える。
  - ブックマークは、行と一緒にその行の文を覚える（`src/bookmarks.rs`）。開いていない間に外で変わったファイルでは、開いたときに同じ文の近い行を探す。見つからないときと、外での変更の読み直しで行が消えたときは、外さずに元の文のまま残す（ブランチを替えて戻ると、元の行に戻る）。利用者が行を消したら外す。
- 保存するファイルは、利用者だけが読み書きできる権限（0600）で書く（`app_data::write_atomically`）。実行の構成の環境変数に秘密が入りうるため。

## ツールウィンドウとペイン

- ツールウィンドウの配置と開閉・アイコンを隠しているか・ペインの大きさ・Git のツールウィンドウの中のペインの幅は、プロジェクトごとに覚える（`workbench/saved_panes.rs` の `PaneStateStore`）。`Workbench` が自分の `notify` を見て、変わっていれば記録するので、これらを変えたら必ず `cx.notify()` を呼ぶ。
  - ターミナルを開いた状態で閉じたプロジェクトは、開き直すとシェルを起動する（フォーカスは移さない）。制限モードでは、シェルがプロンプトの表示などで `git` を動かしうるので、ターミナルを閉じた状態で開く。
  - ツールウィンドウ・辺の `key` は保存に使うので変えない。

## タブとツリー

- 開いているファイルのタブ（カーソル・スクロール・プレビューの見せ方・仮のタブか・分割の形を含む）と、ツリーで開いているディレクトリは、プロジェクトとブランチごとに覚える（`workbench/session.rs` の `SessionStore`）。開いたときと、ブランチが変わったとき（外での `git checkout` も含む）に、そのブランチの状態に替える。
  - 覚えていないブランチでは、直前の状態を引き継ぐ。なくなったファイル・ディレクトリは黙って戻さず、未保存の変更があるタブは閉じない。ブランチを離れている間（リベース中など）は替えない。制限モードでは Git を呼べないので、ブランチなしの状態として覚える。
  - ファイルはブランチの切り替えを知るより先に消えるので、外で消えただけのタブを閉じたり、開いたまま消えたディレクトリ（`VisibleRows` の `reopen`）を忘れたりしない（元のブランチの状態から失われる）。
  - 戻したタブは、前面に出すまで読まない（`OpenTab::Unloaded`。メモリと言語サーバーを使わないため）。戻すときにフォーカスを奪わない。
