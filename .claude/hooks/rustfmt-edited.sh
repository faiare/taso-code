#!/bin/sh
# PostToolUse: Claude が編集した .rs ファイルを rustfmt で整形する。
set -u
file=$(jq -r '.tool_input.file_path // empty')
case "$file" in
  *.rs) [ -f "$file" ] || exit 0 ;;
  *) exit 0 ;;
esac
cd "${CLAUDE_PROJECT_DIR:-.}" || exit 0
if ! out=$(rustfmt "$file" 2>&1); then
  printf '%s\n' "rustfmt が失敗しました: $file" >&2
  printf '%s\n' "$out" >&2
  exit 2
fi
