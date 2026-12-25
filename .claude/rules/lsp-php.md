---
paths:
  - "src/lsp.rs"
  - "src/lsp/servers.rs"
  - "src/lsp/combined.rs"
  - "src/lsp/laravel.rs"
  - "src/lsp/php_files.rs"
---

# PHP と Laravel の言語サーバー

## php-taso-lsp

- PHP と Blade は、自作の php-taso-lsp（`faiare/php-taso-lsp`。Node.js も PHP も要らない）に見せる。話し方は LSP の仕様に揃える方針なので、合わないところは、サーバーに特別な扱いを足さずに Taso Code の側を直す。
  - 索引ができるまで、要求への答えを待たせる。起動した直後に猶予を置いたり、索引ができた後にファイルを送り直したりしなくてよい。
  - ファイルの変更は `files_changed` で知らせる（自分では見張らない。`lsp/php_files.rs`）。アプリ自身の操作は、見張りの遅れを待たずに `files_operated` でも知らせる（待つと、続けて移したときに古い索引から参照を探す）。モデルの列は、マイグレーションと `php artisan schema:dump` の書き出したファイルから読むので、`.php` のほかに `*-schema.sql`・`*-schema.dump` も知らせる。索引はディスクに残さず起動のたびに作るので、`needs_rescan` のときは起動し直す。
  - 索引が変わると、診断を尋ね直すよう頼んでくる（`refreshSupport` を宣言したときだけ）。`lsp-types` は項目の名前が仕様と違うので、`initialize_params` が JSON に直接書く。
  - 版を上げるときは、`lsp/download.rs` の URL とハッシュを 4 つの環境とも差し替える。

## Laravel LSP

- Laravel のアプリ（`artisan` があり、`composer.json` が `laravel/framework` を求める最も近いディレクトリ。`lsp/laravel.rs`）では、php-taso-lsp と並べて Laravel LSP を使う（パッケージが足すルートや設定など、アプリを動かさないと分からないものを補う）。PHP も Blade も両方に見せる。1 つのウィンドウで扱うのは、最初に見つけたアプリだけ。
  - ルート・設定・ビューの名前や Blade のディレクティブには両方が答える。補完の候補は `combined.rs`、診断は `Document::show_diagnostics` が重複を除く（php-taso-lsp のほうを残す）。
  - アプリを起動して情報を集めるので、信頼が前提（DB にも接続しうる）。アプリが起動できないと、実在する設定やビューにも警告を出す。
  - PHP を組み込んだ実行ファイルを使う（phar は PHP 8.6 で動かない）。列の数え方を宣言せずに UTF-8 のバイトで数えるので、`ServerKind::unstated_encoding` で決めている。
  - ファイルの変更は `files_changed` で知らせる（知らせないと、集めた情報が古いままになる）。`needs_rescan` のときは、落ち着いてから起動し直す。
