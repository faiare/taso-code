---
paths:
  - "src/**/*.rs"
  - "tests/**"
---

# テスト

- テストは `test-support` を足した `gpui-kit` の dev-dependency で書く。dev-dependency のバージョンとフィーチャーは、通常の依存と揃える。テストでは `RecentProjectsStore::init_with_file`・`TrustStore::init_with_file`・`WindowStateStore::init_with_file`・`FileWindowStateStore::init_with_file`・`PaneStateStore::init_with_file`・`SessionStore::init_with_file`・`ExclusionStore::init_with_file`・`SplitDirsStore::init_with_file`・`FileTypeStore::init_with_file`・`RecentFilesStore::init_with_file`・`RunConfigurationStore::init_with_file`・`BreakpointStore::init_with_file`・`BookmarkStore::init_with_file`・`CommitPanelStore::init_with_file`・`GithubStore::init_with_file`・`TestPlaceStore::init_with_file`（設定を変えるなら `Settings::init_with_file` も）を使い、利用者のデータディレクトリに書かない。プロジェクトのウィンドウを操作するテストは、開く前にそのディレクトリを信頼しておく（信頼の確認ダイアログがアクションを受けてしまう）。シェルを動かすテストは `/bin/sh` を起動し（利用者のシェルの設定を読まない）、PTY を読むスレッドから起こされるので、最初に `allow_parking` を呼ぶ。ファイルの見張りも別のスレッドから届くので、`file_watcher::init` を呼ばなければ動かない。見張りそのものを確かめるテストだけが、`allow_parking` とあわせて呼ぶ（ほかは `files_changed` に `FileChanges::of` を渡す）。ゴミ箱への移動は利用者のゴミ箱に入るので、テストで実行しない（作成・コピーの取り消しもゴミ箱に移す）。Git のテストは `git::test_repo` で一時ディレクトリにリポジトリを作る（利用者の Git の設定を読まない）。
- アプリ全体を通すシナリオ（E2E）は `src/e2e/` に置く（lib に分けず、同じテストのバイナリに入れる）。`e2e::start` が一時ディレクトリと `/bin/sh` で `app::init` を呼び、見張り・git・シェルは本物を動かす。操作はクリック・キー・文字入力で行い、結果は固定の時間でなく `wait_for` で待つ。ほかのテストで、別のスレッドやプロセスの結果を待つときは `test_wait::wait_until` を使う（回数で打ち切ると、負荷が高いときに失敗する）。依存の版は、`registry::init` を呼ばなければどこにも尋ねない。尋ねるテストは `dependencies::tests::FakeRegistry` を使う（`e2e::start` は、何も答えないものに替える）。`e2e::start` で動く言語サーバーは、偽のものを使う言語だけ（`lsp::tests::OnlyServers`）。部品の中で確かめられることは、その部品のテストに書く。
