---
paths:
  - "src/lsp.rs"
  - "src/lsp/servers.rs"
  - "src/lsp/definitions.rs"
  - "src/lsp/intelephense.rs"
  - "src/lsp/laravel.rs"
  - "src/lsp/phpactor_stubs.rs"
  - "src/lsp/phpactor_stubs/**"
  - "src/lsp/php_servers_tests.rs"
  - "src/lsp/stubs/**"
---

# PHP と Laravel の言語サーバー

## Intelephense と Phpactor の役割

- PHP は Intelephense（`lsp/intelephense.rs`。無料の機能だけ）を主にし、Phpactor は補助にする。補助の間は、ほかのサーバーがどこにもないと答えた定義（と、Model のスタブを指す答え）と、名前の変更・移動での参照の書き換え（Intelephense では有料）だけを尋ね、そのとき初めて起動する。補完・ホバー・診断は出さない。
  - Intelephense を使えない（Node.js がない・断られた・落ちた）ときは、Phpactor を主として動かす。役は `assign_phpactor` だけで決めるので、Intelephense の状態を変えたら呼ぶ。補助の Phpactor には診断を調べさせないので、主に替えるときは起動し直す。
  - Intelephense は OSS ではない。規約に従い、改変（パッチ）・同梱・再配布をせず、公式の npm から利用者が同意した後に取る（`Artifact::terms`・`src/download_dialog.rs`）。サーバーが送る知らせ（`window/showMessage`）は、必ず利用者に見せる。
  - PHP のバージョンは渡さない（渡さなければ最新として扱う。`composer.json` の下限を渡すと、使える構文にもエラーを出す）。
  - Intelephense は Model への `@mixin` を追えないので、`@method static` を並べたスタブ（`stubs/intelephense_model.php`）を渡す。ファイルの変更は `files_changed` で知らせる（自分では見張らない）。

## Phpactor

- Phpactor は診断を別のプロセスで調べ、そこには `--config-extra` が伝わらない。診断に効く設定は環境変数で渡す（索引の置き場所は `XDG_CACHE_HOME`。伝わらないと、ヘルパー関数などをすべて未定義と答える）。
  - 索引の除外（`phpactor_config`）を変えるときは、索引の置き場所の名前も変える（作成済みの索引からは消えない）。
  - Laravel が実行時に作る別名（`use DB;`）と、モデルから呼ぶ Builder のメソッドは、`lsp/phpactor_stubs.rs` がプロジェクトごとに書くスタブで補う。別名は索引に入れ（`indexer.stub_paths`）、本物のあるクラスへの注釈は索引に入れずに足す（`worse_reflection.additive_stubs`。索引に入れると、本物の代わりに定義として答える）。
  - スタブの場所は `XDG_CONFIG_HOME` の設定ファイルで渡し、利用者の設定を引き継ぐ。`indexer.stub_paths` を `--config-extra` で渡すと、Phpactor が足す PHP 標準のスタブが消える。
  - phar を直接でなく `launcher.php`（`stubs/phpactor_launcher.php`）を通して起動し、組み込んでいる版の不具合を 2 つ直す。版を上げるときは、上流で直ったものを除き、両方が要らなくなったらスクリプトごと除く。
    - スタブの `@mixin` の先を何度も解析し直し、ホバーに 10 秒以上かかって定義へ移動も待たせる（phpactor#3091 で修正済み）。
    - クロージャの中を尋ねると、その変数だけの解析結果をメソッド全体に使い回し、ファイルが変わるまで定義やホバーに答えなくなる（`FrameResolver`。上流は未修正）。
  - 定義は、名前のない位置（コメントの記号・空白など）では尋ねない（`ServerKind::defines_names_only`。ファイル全体を調べて数秒かかり、取りやめても止まらずに後の要求を待たせる）。
  - 索引を作っている間は「見つからない」という診断を出さず、終わったら調べ直させる（`track_indexing`）。

## Laravel LSP

- Laravel のアプリ（`artisan` があり、`composer.json` が `laravel/framework` を求める最も近いディレクトリ。`lsp/laravel.rs`）では、PHP のサーバーと並べて Laravel LSP を使う。1 つのウィンドウで扱うのは、最初に見つけたアプリだけ。Blade は Laravel LSP にだけ見せる（PHP のサーバーは構文を知らない）。
  - アプリを起動して情報を集めるので、信頼が前提（DB にも接続しうる）。アプリが起動できないと、実在する設定やビューにも警告を出す。
  - PHP を組み込んだ実行ファイルを使う（phar は PHP 8.6 で動かない）。列の数え方を宣言せずに UTF-8 のバイトで数えるので、`ServerKind::unstated_encoding` で決めている。
  - ファイルの変更は `files_changed` で知らせる（知らせないと、集めた情報が古いままになる）。`needs_rescan` のときは、落ち着いてから起動し直す。
