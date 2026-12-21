#!/bin/zsh
# PostToolUse: Claude が編集した .rs ファイルを rustfmt で整形する。
set -u
file=$(jq -r '.tool_input.file_path // empty')
[[ "$file" == *.rs && -f "$file" ]] || exit 0
cd "${CLAUDE_PROJECT_DIR:-.}" || exit 0
if ! out=$(rustfmt "$file" 2>&1); then
  print -u2 "rustfmt が失敗しました: $file"
  print -u2 -- "$out"
  exit 2
fi
