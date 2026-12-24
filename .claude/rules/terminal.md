---
paths:
  - "src/terminal_tabs.rs"
  - "src/terminal.rs"
  - "src/terminal/**"
  - "src/run_tabs.rs"
---

# ターミナル

- ターミナルは `src/terminal_tabs.rs` の `TerminalTabs`（下パネル。タブごとに `src/terminal.rs` の `TerminalView`）。`ToggleTerminal`（JetBrains の組では ⌥F12）で開いてフォーカスを移し、フォーカスがあれば閉じる。シェルが終わるとタブを閉じ、最後のタブが閉じるとパネルも閉じる。
  - PTY は `terminal/pty.rs` が rustix で開き、利用者のログインシェルを新しいセッションで起動する（アプリの `unsafe` は、ここの `pre_exec`・`resource_usage.rs` のメモリの読み取り・`settings/fonts.rs` の文字の幅の問い合わせだけ）。アプリがシグナルを無視する状態で起動されても Ctrl+C が効くよう、シェルのシグナルの扱いは既定に戻す。出力はバックグラウンドのスレッドで読み、解釈は main スレッドで行う（libghostty-vt の端末は `Send` でない）。
  - タブを閉じると、シェルとフォアグラウンドのジョブに SIGHUP を送り、猶予の後も残れば SIGKILL で止める。バックグラウンドのジョブはシェルが送る SIGHUP に任せ、残っても追わない（`nohup`・`disown` で切り離したものと見分けられない）。
  - エミュレーションは `terminal/emulator.rs` が libghostty-vt を包む。描く内容（`Frame`）・キーやマウスの符号化・貼り付け・選択は、ここで GPUI に依存しない純粋なロジックとして単体テストする。描画は `terminal/element.rs`。
  - 打った文字は入力の受け口（`EntityInputHandler`）から受ける（IME で日本語を打てるように）。`key_down` で符号化するのは、特殊なキーと Ctrl の組み合わせだけ（`terminal/keys.rs`）。macOS の Option は Meta として扱わない（JIS の `¥`・`\` などを打つため）。
  - PTY は Unix の仕組みで開くので、Windows には対応していない（ビルドも通らない）。
