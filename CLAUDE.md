# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## プロジェクトの現状と目標

- 現状: `gpui-kit`（GPUI と UI コンポーネント集 `gpui-component` をまとめたクレート）で、ウィンドウに Hello World を表示するだけの状態。Rust edition 2024。
- 目標: GPUI ベースの超軽量 IDE。予定している主要機能は次の 3 つ。
  - ファイルツリー
  - Git ツリー（変更ファイル・ステータスの表示）
  - ファイルの閲覧・編集（LSP 連動）
- 「超軽量」が設計上の最優先事項。依存クレートの追加は、起動時間・バイナリサイズ・メモリへの影響を考えてから行う。

## コマンド

```sh
cargo build                 # ビルド
cargo run                   # 起動
cargo test                  # 全テスト
cargo test <名前の一部>      # 名前でテストを絞り込んで実行
cargo clippy --all-targets --all-features -- -D warnings  # lint（警告もエラー扱い）
cargo fmt                   # 整形
```

- macOS でビルドするには、Xcode 本体と Metal Toolchain（`xcodebuild -downloadComponent MetalToolchain`）が要る。GPUI がビルド時に Metal のシェーダーをコンパイルするため。
- GPUI は `gpui-kit` 経由でだけ使う（`gpui`・`gpui_platform` を直接依存に加えず、`gpui_kit::*` から import する）。`gpui-kit` は既定フィーチャーを切り、`gpui-pre`・`component`・`assets` だけを有効にしている。`x11`・`web-threads` は Linux・wasm 向けなので入れていない。
- 起動時は `gpui_kit::application().with_assets(gpui_kit::assets::Assets)` → `gpui_kit::init` → `gpui_kit::open_window` の順に呼ぶ。`Assets` がないとコンポーネントのアイコンが描かれず、`open_window` を使わないと `gpui-component` が要るルートビューが入らない。
- lint の設定は `Cargo.toml` の `[lints]`（clippy は `pedantic` まで有効）、整形の設定は `rustfmt.toml` に置く。
- `.claude/settings.json` の hook が、`.rs` を編集するたびに rustfmt を実行し、Rust の未コミットの変更があれば応答の終了時に `cargo fmt --check` と clippy を実行する。失敗すると Claude は止まらずに修正を続ける。

## コーディングスタイル

- SOLID 原則に従う。特に単一責任（1 つの型・モジュールが変わる理由は 1 つ）と依存性逆転（UI 層は Git・LSP・ファイルシステムの具体実装ではなく trait に依存する）を重視する。
- YAGNI を守る。いま必要な機能だけを実装し、将来の拡張を見越した抽象化・設定項目・汎用化を先回りで入れない。抽象化は 2 つ目の具体的な使い道が現れてから導入する。
- SOLID と YAGNI がぶつかるときは YAGNI を優先する。差し替え先が 1 つしかない trait は作らない。

## アーキテクチャ

`src/main.rs` だけの段階で、構成は未確定。

## CLAUDE.md・ルールの運用

- CLAUDE.md や `.claude/rules/` などのルールは、コードを読むだけでは分からない、いま成り立っている不変条件（守るべき制約・境界・規約）を置く場所とする。
- 設計判断の経緯・検討した代替案・変更履歴は書き足していかない。それらはコミットメッセージや PR に残す。
- 更新するときは追記で済ませず、全体を整理し直す。古くなった記述・重複・コードと食い違う記述はその場で削除・統合し、常に短く正しい状態を保つ。
