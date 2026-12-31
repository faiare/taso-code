---
paths:
  - "src/lsp.rs"
  - "src/lsp/definitions.rs"
  - "src/lsp/references.rs"
  - "src/lsp/call_hierarchy.rs"
  - "src/lsp/providers.rs"
  - "src/editor_tabs.rs"
  - "src/editor_tabs/history.rs"
  - "src/editor_tabs/places.rs"
  - "src/editor_scroll.rs"
  - "src/usages.rs"
  - "src/usages/**"
  - "src/call_hierarchy.rs"
  - "src/place_picker.rs"
  - "src/workbench.rs"
---

# 定義へ移動・使用箇所・呼び出し階層・戻る・進む

## 定義へ移動

- 定義へ移動した先の行は、中央に寄せる（`editor_scroll::center_cursor`。部品は、ぎりぎり見えるところまでしかスクロールしない）。同じファイルの中の移動は `lsp.rs` が、ほかのファイルへの移動は `EditorTabs::jump_to` が行うので、両方から呼ぶ。
- 定義へ移動は、⌘ クリックも `editor_tabs.rs` の `go_to_clicked_definition` でキーと同じアクションに渡す（部品に任せると、マウスを重ねて尋ねた答えが届く前のクリックは捨てられる）。定義の問い合わせは、同じ単語の間は `DocumentProvider` が使い回す。
  - 語に重ねて出る説明のカードは、近くの行を覆ってクリックを遮る。⌘ を押したら `Workbench` が閉じる（`EditorTabs::close_hover`）。
  - 準備中のサーバー（`Server::is_preparing`）があれば、空の答えを返さずに待ち、準備が進むたびに尋ね直す（`lsp/definitions.rs`）。読み込み中のサーバーは、実在する定義も「ない」と即座に答えるため。`content modified` のエラーも尋ね直す（rust-analyzer が、読み込み終えた直後に返す）。定義の受け口は、サーバーの起動前からエディタに付ける。
  - 準備の状態（`servers`・`indexing`・`loading`）を変えたら、必ず `readiness_changed` を呼ぶ（呼ばないと、待っている移動が進まず、ステータスバーの表示も残る）。rust-analyzer の読み込みは、進み具合でなく `experimental/serverStatus` の `quiescent` で知る。
- サーバーの答えたほかのファイルは、必ず `LanguageServers::open_location` を通して開く。大文字と小文字を区別しないディスクでは、実際と違う表記のパスを答えるサーバーがあり（Laravel LSP の Inertia のページなど）、そのまま開くと、ツリーやタブが別のファイルとして扱う。
- 実装・型定義へ移動（`editor_tabs/places.rs`）も、尋ね方と移り方は定義と同じ経路（`lsp/definitions.rs`）を通す。定義は最初の候補を開き、この 2 つは候補が 2 つ以上なら選ばせる（`src/place_picker.rs`）。

## 使用箇所

- 使用箇所の検索（`FindUsages`。⌥F7）は、そのファイルを見ているすべてのサーバーに尋ね（`lsp/references.rs`）、下パネルの `src/usages.rs` に出す。準備中のサーバーは `connect` で待つ。
  - 宣言は、定義の答えと始まりの位置を照らして見分ける（vtsls と CSS のサーバーは、`includeDeclaration` を下ろしても宣言を除かない）。
  - サーバーごとに列の数え方が違うので、同じ場所かどうかは、本文でエディタの単位に直してから比べる。
  - 一覧は尋ねたときの写しで、編集に合わせて尋ね直さない。行がファイルの外になっても出せるようにする。

## 呼び出し階層

- 呼び出し階層（`src/call_hierarchy.rs`）は、関数を開いたときにだけ、その下を尋ねる。受け取った項目は、`data` も含めて、答えたサーバーにそのまま返す（サーバーが覚えに使う）。
  - 呼び出し元の行は呼び出している所へ、呼び出し先の行は宣言へ移る（呼び出し先の `fromRanges` は、相手でなく、呼び出す側のファイルの中の位置）。

## 戻る・進む

- 戻る・進む（`GoBack`・`GoForward`。⌘[・⌘] と ⌘⌥←・⌘⌥→、タイトルバーのボタン、「移動」メニュー、マウスのサイドボタン）は、定義・問題・使用箇所・vim のキーで離れた場所へ移動した跡（`editor_tabs/history.rs`）を行き来する。タブは（仮のものを除いて）閉じず、閉じたタブは開き直す。
  - ⌘[・⌘] は、エディタの部品が字下げに割り当てているので、`EditorTabs > Input` の文脈にも割り当てて優先する（`EditorTabs` だけでは、より深い部品の割り当てが勝つ）。
  - 移動は `EditorTabs::jump_to`（ほかのファイル）か `jumped_within`（同じファイル）で記録する。`open_at` は記録しない。
  - 同じファイルの中の移動も、部品に任せずに `lsp.rs` の `open_location` が行う（部品に任せると、移動する前の位置が分からない）。
