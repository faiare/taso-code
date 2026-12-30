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
- コンテナ（Docker Compose と Sail）: `docker` の扱いは `test_runs/containers.rs`、言語ごとの違いは `Framework::containers` とその言語のファイルに置く。選んだ場所は `places.rs` が覚え、選ぶまでは手元で動かす。
  - 候補（`Framework::containers`）は制限モードでも出すので、ファイルを読むだけで決める。コンテナの起動・停止はしない。
  - 結果は、コンテナの中のファイルに書かせず、`php://fd/3` から `docker compose exec -T` の標準エラー出力で受け取る（マウントしたディレクトリに、所有者の違うファイルを残さないため）。
  - 手元の `docker` を止めても、中のプロセスは残る。標準入力が閉じたら止める中の見張り（`GUARD`）を、必ず間に挟む。見張りは dash と busybox の `sh` の両方で動く形に保つ。
  - `sail` は、必ず `SAIL_SKIP_CHECKS=1` を付けて呼ぶ（付けないと、終わっているコンテナを見つけたときに `docker compose down` で消す）。
  - Docker Desktop などの中継は、誰も待っていないポートへの接続も受けることがある。Xdebug が手元に届くかは、合い言葉の往復で確かめる。
  - 変えるときは、`TASO_DOCKER_TOOLS` に確認用のプロジェクトを置いて、`cargo test -- --ignored` で `test_runs::tool_tests`・`testing_in_containers`・`test_frameworks::phpunit_in`・`a_container_that_cannot_debug` を流す（`test_frameworks` は、ほかと同時に流さない）。どれも Compose のファイルと、`phpunit.xml`・`vendor`・`tests/Unit/CalcTest.php`（`TASO_TEST_TOOLS` の `phpunit12` と同じもの）を置き、コンテナを起動しておく。
    - `plain`（名前は `taso-173d-plain`）: `app` は Xdebug 入りの `php` に `./` を `/srv/my app` で（`.env` の変数で決める）、`./apps/pest5` を `/pest` でも見せる。`cutoff` は `app` と同じで、`network_mode: none` にする。`stopped` は起動しない。テストは `apps/{phpunit9,phpunit12,pest5}` に置く。
    - `alpine`: Xdebug のない `php:*-cli-alpine` の `app`。`sail`: `vendor/bin/sail` と、`sail` という利用者と Xdebug のあるイメージの `laravel.test`（`XDEBUG_MODE=off`）。
