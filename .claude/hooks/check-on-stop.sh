#!/bin/zsh
# Stop: Rust のコードに変更があれば fmt と clippy を通し、失敗したら Claude に直させる。
set -u
cd "${CLAUDE_PROJECT_DIR:-.}" || exit 0
changed=$(git status --porcelain -- '*.rs' Cargo.toml Cargo.lock rustfmt.toml clippy.toml 2>/dev/null)
[[ -n "$changed" ]] || exit 0

if ! out=$(cargo fmt --all -- --check 2>&1); then
  print -u2 "cargo fmt --check が失敗しました。cargo fmt で整形してください。"
  print -u2 -- "$out"
  exit 2
fi
if ! out=$(cargo clippy --all-targets --all-features --quiet -- -D warnings 2>&1); then
  print -u2 "cargo clippy が警告またはエラーを出しました。修正してください。"
  print -u2 -- "$out"
  exit 2
fi
