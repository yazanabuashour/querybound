#!/usr/bin/env bash
set -Eeuo pipefail

repo_root="$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

readonly max_lines=300
paths_file="$(mktemp)"
trap 'rm -f -- "$paths_file"' EXIT

{
  git ls-files --cached -z -- src tests examples benches
  git ls-files --others --exclude-standard -z -- src tests examples benches
} >"$paths_file"

violations=0

while IFS= read -r -d '' path; do
  [[ "$path" == *.rs ]] || continue
  [[ -f "$path" ]] || continue
  if grep -Fq 'too_many_lines' "$path"; then
    printf 'error: inline function-size bypass is forbidden: %s\n' "$path" >&2
    violations=$((violations + 1))
  fi
  lines="$(awk 'END { print NR + 0 }' "$path")"
  if (( lines > max_lines )); then
    printf 'error: Rust source exceeds %d physical lines: %s (%d)\n' \
      "$max_lines" "$path" "$lines" >&2
    violations=$((violations + 1))
  fi
done <"$paths_file"

if (( violations > 0 )); then
  exit 1
fi
