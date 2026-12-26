---
paths:
  - "src/terminal_tabs.rs"
  - "src/terminal.rs"
  - "src/terminal/**"
  - "src/run_tabs.rs"
  - "src/path_location.rs"
---

# ターミナル

- ターミナルは `src/terminal_tabs.rs` の `TerminalTabs`（下パネル。タブごとに `src/terminal.rs` の `TerminalView`）。`ToggleTerminal`（JetBrains の組では ⌥F12）で開いてフォーカスを移し、フォーカスがあれば閉じる。シェルが終わるとタブを閉じ、最後のタブが閉じるとパネルも閉じる。
  - PTY は `terminal/pty.rs` が rustix で開き、利用者のログインシェルを新しいセッションで起動する（アプリの `unsafe` は、ここの `pre_exec` と作業ディレクトリの問い合わせ、`settings/fonts.rs` の文字の幅の問い合わせだけ）。アプリがシグナルを無視する状態で起動されても Ctrl+C が効くよう、シェルのシグナルの扱いは既定に戻す。出力はバックグラウンドのスレッドで読み、解釈は main スレッドで行う（libghostty-vt の端末は `Send` でない）。
  - タブを閉じると、シェルとフォアグラウンドのジョブに SIGHUP を送り、猶予の後も残れば SIGKILL で止める。バックグラウンドのジョブはシェルが送る SIGHUP に任せ、残っても追わない（`nohup`・`disown` で切り離したものと見分けられない）。
  - エミュレーションは `terminal/emulator.rs` が libghostty-vt を包む。描く内容（`Frame`）・キーやマウスの符号化・貼り付け・選択は、ここで GPUI に依存しない純粋なロジックとして単体テストする。描画は `terminal/element.rs`。
  - 打った文字は入力の受け口（`EntityInputHandler`）から受ける（IME で日本語を打てるように）。`key_down` で符号化するのは、特殊なキーと Ctrl の組み合わせだけ（`terminal/keys.rs`）。macOS の Option は Meta として扱わない（JIS の `¥`・`\` などを打つため）。
  - PTY は Unix の仕組みで開くので、Windows には対応していない（ビルドも通らない）。
- 出力の URL とパスは、ターミナルと実行のどちらでも、⌘（macOS 以外は Ctrl）を押したクリックと右クリックのメニューでだけたどる（`terminal/links.rs` が探し、`terminal/link_actions.rs` が操作を受ける）。
  - 出力は信頼できない文字列として扱う。開く URL は `http`・`https`・`mailto` だけ（OSC 8 のリンクも同じ）。パスは実在するものを見せる（`Workbench::show_path`。プロジェクトの中ならツリー、外なら Finder）だけで、開いたり実行したりしない。
  - 実在するかは、⌘ を押して乗せたときと、クリック・右クリックしたときにだけ、バックグラウンドで確かめる。
  - マウスの報告を求めるプログラムには、右クリックと Ctrl を押したクリックを渡し、Shift を押したときだけこちらで受ける。⌘ は報告で表せないので、いつもこちらで受ける。
  - 右クリックのメニューは OS のメニュー（部品の `NativeMenu`。macOS のほかは部品が描く）で、項目はフォーカスのあるターミナルへのアクションにする。macOS ではテストのウィンドウに出ないので、項目とアクションを分けて確かめる。
