---
paths:
  - ".github/**"
  - "macos/**"
  - "src/app_bundle.rs"
  - "src/open_source_licenses.rs"
  - "Cargo.toml"
---

# リリースビルドと CI

- release のビルドは `strip`・fat LTO にしている（バイナリの大きさのため）。
- アプリのアイコンは `macos/app-icon.svg` だけを正とし、`.icns` はリポジトリに置かない（`macos/bundle.sh` が macOS 標準の `sips`・`iconutil` で毎回作る）。アプリにアイコンが付くのはバンドルから起動したときだけで、`cargo run` では付かない。
- `macos/bundle.sh` は `macos/taso` も入れる（`Contents/Resources/taso`。場所は `src/command_line_tool.rs` とスクリプト自身が決め打ちにしている）。Info.plist の扱える種類は、既定のアプリを奪わないよう `Alternate` にする。
- 組み込んだオープンソースのライセンス文は、`macos/bundle.sh` が `macos/licenses/collect.py` で毎回集めて `Contents/Resources/THIRD_PARTY_LICENSES.txt` に入れる（リポジトリには置かない。名前は `src/open_source_licenses.rs` と揃える）。アプリはメニューから、エディタの読み取り専用で開く。
  - クレートの分は `cargo-about` が集める（入れておく。通信もする）。使ってよいライセンスは `about.toml` に書き、ほかのものが入ると組み立てが失敗する。
  - 本文のないパッケージは、上流の本文を `texts/` に写して `MISSING_TEXTS` に足す。クレートでないもの（配色・Zig など）を組み込んだら `OTHERS` に足す（こちらは、足し忘れても失敗しない）。
- 配布は `macos/release.sh`（`build` で署名・公証した dmg、`draft` で GitHub のリリースの下書き）。個人の Developer ID で署名する。ほかのチームの証明書を使わないよう、チームは `TASO_TEAM_ID` で必ず渡させ、署名の後にも照合する。
  - リリースノートは `macos/release-notes/<版>.md`。Bundle ID・タグ（`v<版>`）・dmg の名前（`Taso-Code-<版>-aarch64.dmg`）は変えない（配布済みのアプリのアップデートが頼りにする。`app-update.md`）。
  - 公証の結果は、dmg と中のアプリの両方に付ける（アプリだけを取り出しても、通信せずに確かめられるように）。
  - hardened runtime の例外（`macos/entitlements.plist`）は、ターミナルなどで動かすプログラムのためのもの。足すときは、利用目的の文を Info.plist（英語）と `macos/localization/` の 3 言語にも足す。
  - `LSMinimumSystemVersion` は、CI でテストしている macOS に合わせる。変えたら README とリリースノートも直す。
- CI は、共通の手順（`.github/workflows/check.yml`。fmt・clippy・`cargo test`）を 2 つの workflow から呼ぶ。
  - `ci.yml`（Linux）は、PR と main へのプッシュで動く。`macos.yml`（macOS）は、main へのプッシュ、`macos` ラベルの付いた PR、手動の実行（`gh workflow run macos.yml --ref <ブランチ>`）で動く。
  - `cargo perf` は、上限が手元の実測値でウィンドウも要るので、CI では動かさない。Zig の版を上げるときは、workflow の版と OS ごとのハッシュも揃える。Action はコミットの SHA で固定する。
