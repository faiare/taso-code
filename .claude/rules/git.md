---
paths:
  - "src/git.rs"
  - "src/git/**"
  - "src/git_state.rs"
  - "src/conflict_view.rs"
  - "src/git_menus.rs"
  - "src/git_dialogs.rs"
  - "src/git_log.rs"
  - "src/git_log/**"
  - "src/workbench/git_actions.rs"
  - "src/workbench/git_popup.rs"
  - "src/workbench/ongoing.rs"
  - "src/workbench/rebase.rs"
  - "src/rebase_dialog.rs"
  - "src/editor_tabs/annotations.rs"
  - "src/commit_panel.rs"
  - "src/commit_panel/**"
  - "src/diff_view.rs"
  - "src/diff_view/**"
---

# Git

## 呼び出しと状態

- 出力の解析（`git/refs.rs`・`git/log.rs`）、操作の引数（`git/operation.rs`）、グラフのレーン割り当て（`git/graph.rs`）は純粋な関数として単体テストする。
- 利用者が入れた名前・リビジョンは `--` の後か、オプションと取り違えない位置に置く。`GIT_TERMINAL_PROMPT=0`・`GIT_EDITOR=true` で、端末の入力やエディタを待って止まらないようにする。
- リポジトリを変える `git`（操作とクローン）は `run_change` で実行し、アプリの終了を待たせる。長引いたら SIGTERM で止める（SIGKILL ではロックが残る）。子は `setsid` で制御端末から切り離す（フックや `ssh` が `/dev/tty` を読んで、止まったままにならないように）。
- プロジェクトごとの状態は `src/git_state.rs` の `GitState`（エンティティ）が持つ。読み込み・操作はこれを通し、操作は同時に 1 つだけ。結果は `Notice` で知らせる。ウィンドウが前面に戻るたびに読み直す。ファイルの変更では、影響する範囲（`Reload`）だけを読み直し、無視しているパスと `.git` の中のオブジェクト・ロックでは読み直さない。
- コミットしていない変更（`git/status.rs`）はログと一緒に読むほか、これだけを読み直せる（`Reload::Changes`）。

## 新旧の比較

- 新旧の比較は `src/diff_view.rs` の `DiffView`（gpui-component の `Diff` を使う。本文は編集できない）。`EditorTabs` のタブに、編集中のファイルと並べて出す。何と何を比べるかと `git` の引数は `git/comparison.rs` で決める。
  - パッチはファイル全体を含めて取り（畳んだ行を開けるように）、`MAX_PATCH_BYTES` を超えたら読むのをやめる。差分の書式に効く利用者の設定（外部の差分ツール・接頭辞など）は、引数で打ち消す。
  - コミットしていない変更の比較は、`GitState` を読み直すたびに追従する。信頼を取り消したら比較のタブを閉じる。
  - 塊・行ごとのステージ（`diff_view/staging.rs`・`git/partial_stage.rs`）は、見ていたパッチのハッシュを操作に持たせ、当てる直前に読み直したものと違えば何もしない。パッチは `git` の出したバイト列から作る（画面のものは UTF-8 に直してあり、当てると中身が壊れうる）。

## 途中の操作と競合

- 途中で止まっている操作（マージ・リベース・チェリーピック・リバート）の種類・続行・中止は `git/ongoing.rs`、競合しているファイルの読み取りと解決は `git/conflict.rs` に置く。画面は、帯（`workbench/ongoing.rs`）と解決のタブ（`src/conflict_view.rs`）。スタッシュの競合には、続行も中止もない。
- リベースでは、「自分の側」がリベース先になる。画面には「自分・相手」とだけ書かず、ブランチの名前などで示す。
- 競合の印が残ったファイルのステージは、`Repository::perform` が断る。解決の書き込みは、見せた中身のままで、エディタに未保存の変更もないときだけ行う。
- 競合で止まったリベースの途中では、コミットも直前のコミットの修正もさせない（元の作者が失われるか、リベース先のコミットを直してしまう）。

## 対話的なリベース

- 計画と手順は `git/rebase_plan.rs`（純粋な関数）、範囲の読み取りと実行は `git/interactive_rebase.rs`、画面は `src/rebase_dialog.rs`。範囲にマージコミットがあるか、コミットしていない変更（追跡していないファイルは除く）があれば断る。
- 手順の `exec` はシェルが読むので、番号とハッシュのほかは入れない。メッセージはファイルに書いて `git commit --file` で読ませる。ファイルは `rebase-merge` の中に写し、`git` に片付けさせる（アプリを起動し直しても、端末から続けても効く）。
- 競合を「違いなし」に解決すると、`git` はそのコミットを飛ばす。後に続く手順が 1 つ前のコミットを書き換えないよう、`label` と `exec` で確かめる。まとめるのに `fixup` を使わないのは、違いがなくなると、続けることもできずに止まるため。

## メニューとダイアログ

- タイトルバーのメニューと、Git のツールウィンドウ（`src/git_log.rs`）・ファイルツリーの右クリックメニューは `src/git_menus.rs` の項目を共有する。名前の入力と取り消しにくい操作の確認は `src/git_dialogs.rs` のダイアログで行う（名前の入力欄はファイルツリーと共通の `src/name_dialog.rs`）。
- 「GitHub で開く」の URL は `git/github.rs` が作る。リモートの URL は `insteadOf` の効く `git remote -v` で読み、認証情報が残らないよう `所有者/リポジトリ` だけを取り出して持つ。GitHub にあるかは確かめない。
- ブランチの削除は、最初から強制しない。マージされていなくて失敗したら、`GitState` が `UnmergedBranch` を発行し、`Workbench` が強制的に削除するかを確かめる。`git` の文は利用者の言語で変わるので、失敗の理由は文から読み取らず、リポジトリを調べて決める（`Repository::unmerged_branch`）。
- 前の操作が成功したときだけ続ける操作（リモートに続けてローカルのブランチを削除する、など）は、`GitState::run_then` で実行する。

## キーとポップアップ

- キー・どこでも検索・ポップアップ（`workbench/git_popup.rs`）から行う操作は、`workbench/git_actions.rs` のアクションとして `Workbench` が受ける。できないときは理由を知らせる。ポップアップは、元の所にフォーカスを戻してからアクションを送る（対象のファイルをフォーカスで決めるため）。いまできない操作も、部品の `disabled` にせず（矢印キーが飛ばす）薄く出すだけにするので、操作を足すときは、できない理由をアクションの側で必ず知らせる。
  - 対象は、フォーカスのあるファイルツリーか変更の一覧（Git・コミット）で選んでいるもの、ほかでは前面のタブのファイル（比較のタブなら、比べているファイル）。変更の一覧を持つツールウィンドウを足したら、`focused_changes` にも足す。
  - 「ファイルのコミット」は、コミットのパネルで対象を選ぶだけにし、ステージは変えない。
- プッシュとロールバックは、キーで誤って始めないよう必ず確かめる。ロールバックの手順（`git/rollback.rs`）は、HEAD にないファイルを消さず、競合しているファイルに触らない。
- Blame の注釈（`editor_tabs/annotations.rs`）は、保存してから調べ、本文を編集するか HEAD が動いたら消す。
