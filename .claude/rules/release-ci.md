---
paths:
  - ".github/**"
  - "macos/**"
  - "Cargo.toml"
---

# リリースビルドと CI

- release のビルドは `strip`・fat LTO にしている（バイナリの大きさのため）。
- アプリのアイコンは `macos/app-icon.svg` だけを正とし、`.icns` はリポジトリに置かない（`macos/bundle.sh` が macOS 標準の `sips`・`iconutil` で毎回作る）。アプリにアイコンが付くのはバンドルから起動したときだけで、`cargo run` では付かない。
- `macos/bundle.sh` は `macos/taso` も入れる（`Contents/Resources/taso`。場所は `src/command_line_tool.rs` とスクリプト自身が決め打ちにしている）。Info.plist の扱える種類は、既定のアプリを奪わないよう `Alternate` にする。
- CI は、共通の手順（`.github/workflows/check.yml`。fmt・clippy・`cargo test`）を 2 つの workflow から呼ぶ。
  - `ci.yml`（Linux）は、PR と main へのプッシュで動く。`macos.yml`（macOS）は、main へのプッシュ、`macos` ラベルの付いた PR、手動の実行（`gh workflow run macos.yml --ref <ブランチ>`）で動く。
  - `cargo perf` は、上限が手元の実測値でウィンドウも要るので、CI では動かさない。Zig の版を上げるときは、workflow の版と OS ごとのハッシュも揃える。Action はコミットの SHA で固定する。
