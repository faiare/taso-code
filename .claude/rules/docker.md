---
paths:
  - "src/docker_paths.rs"
  - "src/docker_paths/**"
  - "src/editor_tabs/file_links.rs"
---

# Compose のファイルと Dockerfile の中のパス

- Compose のファイル（名前で決める。`compose::is_compose`）と Dockerfile の中の、ローカルのファイルを指す所から、定義へ移動と同じ操作で移動する。読むのは `src/docker_paths.rs`、エディタにつなぐのは `editor_tabs/file_links.rs`。
  - ファイルを見るだけなので、制限モードでも単体のファイルのウィンドウでも使える。`docker` を動かさず、環境変数の中身も使わない（`${名前:-既定}` の既定だけを使う）。
  - プロジェクトの中のファイルはエディタ、ディレクトリはツリー、外は OS のファイルマネージャーで見せる（`Workbench::show_path`）。
- 下線は、部品の定義の受け口に答えて出す。移動は部品に任せず、`GoToDefinition` を `capture_action` で先に受けて `follow_link` が行う（部品は、ディレクトリと、実在しないという知らせを扱えない）。
- 受け口は、`EditorTabsEvent` を発行した後に `cx.defer` で付ける。言語サーバーが、種類や名前の変化の知らせを受けて、受け口をすべて外すため。
- 相対パスの起点: Compose は、そのファイルのディレクトリ（`dockerfile` は `context`）。Dockerfile は、それを使う Compose の `context`、Dockerfile のディレクトリ、プロジェクトの直下の順に、実在するものを探す。
- 構文木は、壊れたファイルや悪意のあるファイルでも終わるように読む（構文解析の時間・たどる節の数・アンカーの深さに上限を置く）。
