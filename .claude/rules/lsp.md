---
paths:
  - "src/lsp.rs"
  - "src/lsp/**"
  - "src/download_dialog.rs"
  - "src/problems.rs"
  - "src/workbench/indexes.rs"
---

# 言語サーバー

- 言語サーバーは `src/lsp.rs` の `LanguageServers`（プロジェクトごとのエンティティ。信頼したときだけ `Workbench` が作る）。
  - サーバーは、その言語のファイルを最初に開いたときに、言語の枠（`ServerKind`）ごとに 1 つ起動する。探す順は、プロジェクト・設定で足したディレクトリ・`PATH`（GUI から起動すると入らない `~/.cargo/bin`・`~/.volta/bin`・Homebrew も足す）→ ダウンロード済み → 利用者に確かめてからダウンロード（`lsp/servers.rs`・`lsp/download.rs`）。前にダウンロードしたものと版が違うだけなら、確かめずに入れ替える。断られたら、そのウィンドウでは尋ね直さない。一緒に使うサーバーは `start` にまとめて渡し、確認を 1 つのダイアログにする。
  - サーバーは、見張り（`child_process.rs` の `ProcessGroup`）をリーダーにしたプロセスグループで起動する。止めるときは `shutdown`・`exit` を送り、少し待ってからグループごと止める。`Rc<LanguageServer>` はエディタの受け口なども持つので、止めるのは `LanguageServers` の `processes` から除いたとき（すべての参照がなくなるのを待たない）。標準入力が閉じても終わらないサーバーや孫のプロセスがあり、残ると macOS が「バックグラウンドで実行中」と出す。アプリが強制終了されても、見張りがパイプの切断に気づいて止める。
  - 1 つのファイルを複数のサーバーに見せられる。送った内容・診断はサーバーごとに持ち（`ServerView`）、エディタの受け口は 1 つずつなので `lsp/combined.rs` でまとめる（補完は合わせて、前のサーバーと同じ名前の候補を後のものから除き、ホバーと定義は先に届いた中身のある答え）。診断は位置の順に並べてからエディタに渡す。依存の脆弱性の警告と版の補完（`dependencies.md`）、デバッグ中の変数の値（`debugger.md`）もここでまとめ、サーバーがなくても出す。
  - rust-analyzer・php-taso-lsp・Vue・ty・terraform-ls・gql-taso-lsp・html-class-taso-lsp・bash-taso-lsp・gopls・sourcekit-lsp・ruby-lsp・EmmyLua には、見張りを `client/registerCapability` で登録させ（`ServerKind::registers_watchers`）、合う変更を `files_changed` で知らせる（`lsp/watched_files.rs`。glob は `lsp/watch_registrations.rs`）。rust-analyzer に自分で見張らせると、ディレクトリの数に応じて準備が数十秒延びる。yaml-language-server には登録させない（作業フォルダーの対応を宣言せずに引き受けると、初期化の途中で止まる）。
    - 変更・登録は 1 つの列（`report_files`）に順に渡し、ディスクはバックグラウンドで読む。後から尋ねる要求が変更を追い越さないよう、`connect` は `changes_told` を待つ。
    - 登録したサーバーには、登録だけに従う。除くのは、`.git` の中（Git を使うたびに変わる）とプロジェクトの外だけ。登録してくるまでは、rust-analyzer と php-taso-lsp にだけ、決めたものを知らせる。
    - サーバーはファイルごとに頼んでくるので、移したディレクトリは中のファイルに直す。このとき、隠しディレクトリ・`node_modules`・cargo の出力先の中は調べない。
    - 前にあったファイルの一覧は、要るサーバーだけが持つ（`needs_known`）。rust-analyzer と gopls は、消えたディレクトリと `needs_rescan` をこれでファイルごとに直す（ビルドのたびに準備をやり直さないよう、起動し直さない）。

## 索引を消して作り直す

- いまのサーバーは、どれも索引をアプリのデータディレクトリに残さない。「このプロジェクトの索引を消して作り直す」（`lsp/rebuild.rs`）は、起動し直すだけでよい。プロジェクトの中に索引を残すサーバー（`ServerKind::project_index`。clangd の `.cache/clangd/index` と sourcekit-lsp の `.build/index-build`）のものは、止めてから起動し直すまでの間に消す。
  - まとめて止めるときは `pause`、起動し直すときは `resume` を、必ず対で呼ぶ。`pause` の返す Future が終わるまで、サーバーはファイルを使っているかもしれない。
  - 起動の途中（探す・初期化する）で待った後は、`generation` が変わっていないかを確かめてから続ける（`pause` で止めたサーバーの続きを、新しいサーバーに混ぜない）。
  - 答えやタイマーを待つ処理は、`Entity<LanguageServers>` でなく `WeakEntity` を持つ。アプリを終えるとき、待っている処理は片付かないので、強く持っているとサーバーに終わるよう頼めない。
- 「すべての索引を消す…」（`workbench/indexes.rs`）が消すのは、`lsp/index_dirs.rs` の `PLACES` に挙げた場所（外した Intelephense・Phpactor の索引と、アプリが作った定義）だけ。シンボリックリンクはたどらず、消す前にダイアログで場所と大きさを見せる。
  - プロジェクトの中のもの（`target` など）と、データディレクトリの外のもの（TypeScript が型定義を置く `~/Library/Caches/typescript` など、ほかのアプリと分け合うもの）は消さない。

## 診断と問題のツールウィンドウ

- 診断は `LanguageServers` だけが持つ。見せているファイルのものは `ServerView`、見せていないファイルにサーバーが送ってきたものは `lsp/problems.rs` の `Unopened` に置き、開くと前者へ移す（rust-analyzer は、変わらない診断を開いたときに送り直さない）。閉じたら捨てる（閉じても残る分は、rust-analyzer が送り直してくる）。
  - 開いていないファイルに送ってくるのは、rust-analyzer（`cargo check` の結果）・TypeScript 7（`tsconfig.json` だけ）・Dart（パッケージの全ファイル）・EmmyLua（プロジェクトの全ファイル）。ほかのサーバーは、開いているファイルだけ。こちらから全ファイルを尋ねて回らない。
  - 送られてきた診断と、尋ねた答えの診断は、`ServerView` で分けて持ち、互いに上書きしない（rust-analyzer は `cargo check` の結果を送り、独自の解析は答えで返す）。
  - 診断が変わったら `DiagnosticsChanged` を発行する（`notify` は、準備とダウンロードの状態だけに使う）。消えたファイルと止まったサーバーの診断を捨てるときも発行する。
- 問題のツールウィンドウ（`src/problems.rs`）は、行を描くときに作り、診断が変わったら捨てるだけにする（閉じている間は作らない）。

## 入手と設定

- clangd・sourcekit-lsp・gopls・Dart・ruby-lsp は利用者のものだけを使い、ダウンロードしない。macOS の `/usr/bin` にある clangd と sourcekit-lsp は、開発ツールがないとインストールのダイアログを出すので使わず、開発ツールの中を直接探す（`lsp/developer_tools.rs`）。
- clangd には、`compile_commands.json` に書かれたコンパイラを動かさないよう、`--query-driver` を付けない。コンパイルの指定がないファイルは、`languageId` でなく拡張子で C か C++ かを決める（`.h` は C++）ので、開く前に `compilationDatabaseChanges` で言語を伝える（`lsp/clangd.rs`）。1 つの clangd で両方を扱う。
- sourcekit-lsp は、`Package.swift` などのあるプロジェクトだけで使う（`lsp/swift.rs`）。Xcode だけのプロジェクトは設定を読めず、正しい `import` まで誤りにする。`.swiftinterface` は、ハイライトだけして、サーバーに見せない（本体のない宣言を誤りにする）。
  - Xcode だけのプロジェクトでは、`buildServer.json` の作り方をボタン付きの知らせで案内する（`lsp/xcode.rs`）。作るのは利用者の xcode-build-server で、ボタンを押したときだけ（プロジェクトにファイルを足し、`xcodebuild` も動く）。新しく作るときはスキームを渡さず、Xcode で最後にビルドしたものに従わせる。書かれたパスがなくなっていれば作り直しを案内し、元のスキームなどを引き継ぐ。ほかの道具の作った `buildServer.json` には触らない。
- Dart は、プロジェクトが fvm で選んだ SDK → `PATH` などの `dart` → `flutter` に付いてくるものの順に探す（`lsp/dart.rs`）。Flutter の `bin/dart` は SDK の更新を始めることがあるので、中の本体（`cache/dart-sdk/bin/dart`）を起動する。
  - `onlyAnalyzeProjectsWithOpenFiles` を渡さない。渡すと、名前の変更と使用箇所の検索から、開いていないファイルが漏れる。
- ruby-lsp は、プロジェクトの Ruby に入っているものを使う（`lsp/ruby.rs`）。動かす場所は、最初に開いた Ruby のファイルから最も近い `Gemfile` のディレクトリ（`LanguageServers::root_for`）で、1 つのプロジェクトで 1 つだけ。
  - Ruby は `PATH` → rbenv・asdf・mise の取り次ぎ → Homebrew の順に探す。macOS の `/usr/bin` の Ruby は古いので使わず、サーバーの `PATH` でも最後に回す（サーバーは自分で `bundle` を呼び直す）。
  - `Gemfile.lock` に入っていれば `bundle exec` で動かす。入っていなければ、サーバーがプロジェクトに `.ruby-lsp/`（自分で Git から除く）を作って `bundle install` を動かすので、起動に時間がかかり、ネットワークを使う。
- ハイライトの言語が同じでも扱えないファイル（zsh・Terraform でない HCL・`Podfile` など）は、`ServerKind::accepts` で除く。
- Node.js（vtsls・Vue・HTML/CSS/JSON・YAML・Dockerfile・Astro と Svelte の content mapper）と PHP（Laravel LSP）は利用者のものを使う。見つからなければ、ダウンロードを尋ねずに知らせる。
- ダウンロードは、取得先・バージョン・ハッシュをアプリに組み込んで固定する。1 つのファイルは利用者の `curl`（https のみ）で取り（進み具合は `--progress-bar` の出力から読む。npm は割合を出さない）、ハッシュを確かめてから `gunzip`・`tar`・`unzip` で展開する。npm のパッケージは、依存まで固定した `lsp/packages/<名前>/package-lock.json` を組み込み、`npm ci --ignore-scripts` で入れる（ハッシュは npm が確かめる。`resolved` は registry.npmjs.org だけで、テストで確かめている）。置き場所はアプリのデータディレクトリの `servers/<名前>/<バージョン>/`。インストールが済んだら、同じ名前のほかのバージョンを消す（失敗したら残すが、起動には使わない）。途中でアプリが終わって残った作りかけは、次のインストールで消す。サーバーを上げるときは、全 OS・CPU 分の URL とハッシュ、または lockfile を差し替え、`cargo test -- --ignored` で実際に入れて確かめる（診断と補完が出るかは `lsp/real_servers_tests.rs`。gopls・ruby-lsp なども要る）。テストは `LanguageServers::new` に `None` を渡し、ダウンロードを使わない。
- サーバーに渡す設定（`workspace/configuration` への答え）は `servers::installed_launch` で決める（GraphQL だけは、動いている間に変わる外部スキーマを `lsp/external_schemas.rs` が渡す）。HTML/CSS/JSON は、検証を有効にする設定を渡さないと診断を出さず、`provideFormatter` を渡さないと整形できることを宣言しない。YAML は、CloudFormation などの独自のタグも渡さないと誤りにする。
- YAML と TOML のサーバーは、スキーマを外（schemastore.org など）から取る。どちらも、信頼したプロジェクトだけで動く。yaml-language-server は、途中に隠しディレクトリのあるファイルのスキーマを見つけない。
- 整形できると宣言していても使わないものがある（`ServerKind::can_format`）。Tombi は `Cargo.toml` などの表とキーの順番まで変え、シェルは `shfmt`、Terraform は `terraform`、protols は `clang-format` がないと整形できない。
- protols には、シンボルを名前で探させない（`ServerKind::finds_symbols`）。最初に尋ねたときにプロジェクトのすべてのファイルを読み、その間はほかの要求に答えない（googleapis の約 7,500 ファイルで 30 秒）。使用箇所と名前の変更も、初回は同じ所を読む（同じ規模で 2〜3 秒）。
  - ファイルの見張りを受けないので、開いていないファイルをアプリの外で変えると、起動し直すまで古い内容で答えることがある。
  - 型の誤りなどは、利用者の `protoc` があるときだけ診断する。
- EmmyLua の標準ライブラリの定義とログは、`~/.local/share/emmylua_ls` に置かれる（サーバーの既定）。プロジェクトのシンボルの検索には、いつも空の一覧を返す。
- GraphQL のスキーマは、gql-taso-lsp がプロジェクトのファイルと設定（`.graphqlrc` など）と、利用者の足した外部ファイル（`external-files.md`）から集める。サーバーはネットワークを使わないので、URL だけで指定されたスキーマは、利用者が取得した外部ファイルで補う（この場合、サーバーは補完などに使うが、未知の名前は知らせない）。
  - TypeScript・JavaScript・Vue に埋め込んだ GraphQL（`` gql`…` `` など）は、開いたときと保存したときに本文を調べ（`lsp/embedded_graphql.rs`）、あるファイルだけを gql-taso-lsp にも見せる（ないプロジェクトで、ダウンロードを尋ねないため）。見つける書き方は、サーバーに合わせる。
  - 埋め込んだファイルでは、名前の変更と使用箇所を、カーソルが GraphQL の中なら gql-taso-lsp だけに、外ならそれ以外に尋ねる（`LanguageServers::kinds_at_cursor`）。整形には gql-taso-lsp を使わない。
- CSS と Tailwind のクラス名は、html-class-taso-lsp が補完し、ホバーで CSS を見せる（Node.js は要らない。公式の Tailwind のサーバーは、数百 MB を使い続けるので使わない）。Tailwind の一覧とホバーの CSS は、プロジェクトの Tailwind と設定を、書き込みもネットワークも使えない別のプロセスで動かして作るので、信頼が前提。
  - HTML・スタイルシート・Vue・Astro・Svelte・Blade は、いつも見せる。TypeScript・JavaScript・PHP は、クラス名を書く所のあるファイルだけを、埋め込んだ GraphQL と同じく、開いたときと保存したときに調べて見せる（`lsp/embedded_classes.rs`。見つける書き方は、サーバーに合わせる）。
  - `p-4` のように数の続く名前があるので、数字で始まる語でも、このサーバーにだけは補完を尋ねる（`ServerKind::completes_numbers`）。

## TypeScript

- TypeScript は、ファイルから最も近い `node_modules/typescript` で決める。7 以降はそのネイティブの `tsc`、6 以前は vtsls（`vtsls.autoUseWorkspaceTsdk` でプロジェクトの TypeScript を使わせる）、なければダウンロードした TypeScript 7 の `tsc`。
  - 決めるのは起動するときなので、`node_modules` の TypeScript が変わったら、落ち着いてから決め直し、版か使うものが変わったときだけ起動し直す（`lsp/typescript_switch.rs`。`.vue` に使う vtsls も。動いているサーバーは、前の版を読み込んだまま）。見つからないときは、インストールの途中かもしれないので、いまのサーバーを使い続ける。Vue のプロジェクトの `.ts` は、サーバーの枠も変わるので見せ直す。
- `tsc` には `runExternalCode` を `initializationOptions` で渡し、`tsconfig.json` の `contentMappers` に書かれたプログラム（`node_modules` のもの）を動かすことを許す。信頼したプロジェクトでだけ言語サーバーを起動するので、許してよい。content mapper は `tsc` の子プロセスで、同じプロセスグループに入るので、`tsc` と一緒に止まる。
- ファイルは `tsc` が自分で見張る。変わった診断を尋ね直すよう頼んでくるのは、`refreshSupport` を宣言したときだけ（`ServerKind::refreshes_diagnostics`）。

## Astro・Svelte

- `.astro` と `.svelte` は、7.1 以降の `tsc` に見せる（`servers::language_server`）。公式の content mapper（`@astrojs/ts-content-mapper`・`@sveltejs/ts-content-mapper`。Node.js で動く）が TypeScript に変換する。プロジェクトの TypeScript が 7.0 以前なら、`tsc` にも vtsls にも見せず、案内もしない。
  - 言語ごとの違い（拡張子・パッケージ・設定）は、`lsp/content_mappers.rs` の表（`Mapped`）だけに書く。
  - `contentMappers` の設定・パッケージ・Node.js のどれかが足りなければ、知らせで案内する。プロジェクトのファイルは書き換えない。設定は `extends` の先も読む（`tsc --showConfig` は `contentMappers` を出さない）。
  - 設定の `extensions` は省ける。省くと、パッケージの `package.json` が宣言した拡張子になる（Svelte の公式のものは宣言していて、Astro のものはしていない）。
  - `tsc` は、設定の変更には気づくが、後から入ったパッケージには気づかない。足りなかったものが揃ったら起動し直す。
  - 設定は、クライアントから登録する方法（`custom/setContentMapperContributions`）では補わない。`paths` の別名が誤ってエラーになる。
- `tsc` はどちらも整形できると宣言するが、`.astro` ではマークアップの行に要らない字下げを足し、`.svelte` では何もしないので使わない。
- ファイルを移したとき、`tsc` は `.svelte` の中の `import` を直さない（`.ts` と `.astro` の中は直す）。
- `<style>` の中の CSS は、クラス名のほかは補完しない。

## Vue

- `.vue` は、Vue の言語サーバー（`ServerKind::Vue`）と、`@vue/typescript-plugin` を入れた vtsls（`ServerKind::VueTypeScript`）の両方に見せる。1 つのパッケージ（`lsp/packages/vue`）で一緒に入れ、Vue のサーバーとプラグインの版を揃える。
  - Vue のサーバーは、型の要ることを `tsserver/request` の知らせで尋ね、答えが届くまで、CSS の補完も含めてどの要求にも答えない。`lsp/vue.rs` が vtsls に取り次ぎ、尋ねられないときも必ず `null` を返す。答えは `[[番号, 中身]]` と 2 重の配列にする（1 重では、黙って無視される）。
  - `<script>` とテンプレートの式は vtsls、テンプレートの構文・CSS・整形は Vue のサーバーが受け持つ。vtsls も整形を宣言するが、`.vue` には何もしないので使わない。
- TypeScript 6 以前の Vue のプロジェクト（`package.json` に `vue` か `nuxt` がある）では、TypeScript のファイルも同じ vtsls に見せる（`servers::typescript_kind`）。7 以降では `tsc` に見せるので、`.ts` からの名前の変更や使用箇所に `.vue` の中は入らない（`tsc` は `.vue` を読めない）。
- プラグインの作るコードは TypeScript 4.8 以前では読めないので、そのときは vtsls に同梱の TypeScript を使わせる。

## プロトコル

- エディタは列を文字で、サーバーは UTF-16 など（`positionEncoding`）で数えるので、位置は `lsp/position.rs` で必ず変換する。エディタはスニペットを展開できないので、`lsp/snippet.rs` で平文に直してから渡す（カーソルは最初に入力する場所に置く）。スニペットは、関数の `()` と JSX の属性の `=""` が得られるサーバーにだけ求める（`ServerKind::wants_snippets`。HTML/CSS/JSON は求めなくても返す）。
- 補完は、語を打つたびに自動で尋ねる。エディタは受け取った候補をそのまま出すので、`lsp/completion_items.rs` で打ちかけの語に合うものに絞って並べ、置き換える範囲のない候補には範囲を付ける（サーバーの多くは、絞り込まずにすべての名前を返す）。
  - エディタが渡すきっかけの文字（打ちかけの語が入る）は、そのまま送らない（TypeScript 7 は、宣言していない文字をエラーにする）。語の途中は `Invoked` として、宣言した文字だけを `TriggerCharacter` として送る。
  - エディタは編集を知らせ終える前に補完を尋ねるので、更新が終わってから送る（先に送ると、サーバーは打つ前の本文で答える）。
- 関数の候補は `()` まで入れる（`lsp/calls.rs`）。rust-analyzer・clangd・gopls・Dart はスニペットから引数の仮の名前と文の形を除き、名前しか返さない TypeScript・php-taso-lsp・ty には、候補の種類とカーソルの前後から足す。`(` が続く所・`import` や `use` の中・関数を値として渡すと分かる所では足さない。
  - 引数の有無と `import`・`use` の追加は、候補を出す前に、並べた順の初めの分だけ `completionItem/resolve` で尋ねる（部品は、確定するときに尋ねられない）。待つ時間に上限を置く。サーバーには、位置を直す前の、受け取ったままの候補を返す。
  - `resolveSupport` に `detail` を入れない（php-taso-lsp が、一覧の説明から引数を省く）。
- 画面の言語は、どのサーバーにも `initialize` の `locale` で伝える。後から伝える方法がないので、言語を切り替えたときは、次に起動したサーバーから変わる。
- 送るパラメータの最上位の `null` は除く（`null` を拒むサーバーがある）。
- 応答を待っている要求は、待つ側が捨てるとサーバーに取りやめを知らせる（`client.rs` の `InFlight`）。要らなくなった要求の Future を持ち続けない。
