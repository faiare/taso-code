---
paths:
  - "src/keymap.rs"
  - "src/keymap/**"
  - "src/settings/keymap_view.rs"
  - "src/quick_search/commands.rs"
---

# キーマップ

- 割り当ては、組（`KeymapScheme`）と `settings.json` の `keys`（操作の `id` ごとのキー）から `src/keymap.rs` が作る。設定が変わると `clear_key_bindings` で全部を消し、起動時に写しておいた部品の割り当てから作り直す。そのため `keymap::init` は、`gpui_kit::init` の後、ほかの割り当てより先に呼ぶ。
- vim の組（`KeymapScheme::Vim`）は、`JetBrains` と同じ割り当てに、エディタの中のモードを足したもの。vim のキーと重なる操作だけは、表で `.vim(...)` を付けて別のキーにする（Ctrl+V など）。モードのキーは割り当てにせず、`vim.md` のとおりに受ける。
- 操作は `keymap/operations.rs` の表に足す（JetBrains と VS Code の両方のキーを書く）。`id` は保存に使うので変えない。
  - VS Code のキーは公式の資料で確かめる。公式にキーのない操作は、VS Code の組の中で重ならなければ JetBrains のキーを残し、重なるなら空にする。
  - 部品のアクションを操作にすると、部品が入れたそのアクションの割り当ては外れる（外さないと、利用者が外せない）。残すキーは表に書く。
  - 一覧の中の移動などの変えられないキーは `fixed` に置く。
- 動いているターミナルの中では、Ctrl・Esc などシェルが使うキーを割り当てない（`contexts` が外す）。利用者が選んだキーも同じ。ターミナルだけの操作に利用者が選んだキーは、そのまま効かせる。
- 重なりは、フォーカスを置ける場所ごとの文脈の並び（`conflicts.rs` の `places`）で判定する。`key_context` を足す・入れ子を変えるときは `places` も直す（テストは `places` の中だけを確かめる）。
- Shift と記号のキーは、GPUI が macOS で Shift を外した記号（⇧⌘] は `cmd-}`）として届けるので、両方の書き方で割り当てる。
- 画面の文にキーを書くときは、決め打ちにせず `keymap::label` で出す。メニューのキーは渡したときに決まるので、`Keymap` が変わるたびに `set_menus` を呼ぶ。
