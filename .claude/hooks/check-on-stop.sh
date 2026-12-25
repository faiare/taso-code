#!/bin/sh
# Stop: Rust のコードに変更があれば fmt を確かめ、失敗したら Claude に直させる。
# clippy は重く、書きかけのコードでも止まるので、コミット前のフック（.githooks/pre-commit）で行う。
set -u
cd "${CLAUDE_PROJECT_DIR:-.}" || exit 0
changed=$(git status --porcelain -- '*.rs' Cargo.toml Cargo.lock rustfmt.toml clippy.toml 2>/dev/null)
[ -n "$changed" ] || exit 0

# GUI のアプリから動くと PATH に cargo がないことがあるので、そのときだけ rustup の設定を読む。
if ! command -v cargo >/dev/null 2>&1 && [ -f "$HOME/.cargo/env" ]; then
  . "$HOME/.cargo/env"
fi
if ! out=$(cargo fmt --all -- --check 2>&1); then
  printf '%s\n' "cargo fmt --check が失敗しました。cargo fmt で整形してください。" >&2
  printf '%s\n' "$out" >&2
  exit 2
fi
