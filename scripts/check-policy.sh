#!/usr/bin/env bash
set -Eeuo pipefail

repo_root="$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

metadata="$(cargo metadata --locked --no-deps --format-version 1)"
if ! jq -e '
  [.packages[] | select(.name == "querybound")] as $packages
  | ($packages | length) == 1
    and $packages[0].publish == []
    and ([$packages[0].targets[] | select(.kind | index("lib"))] | length) == 1
' <<<"$metadata" >/dev/null; then
  printf 'error: querybound must have one non-published Rust library target\n' >&2
  exit 1
fi

if grep -REq '^[[:space:]]*pub[[:space:]]+(unsafe[[:space:]]+)?mod[[:space:]]' src --include='*.rs'; then
  printf 'error: querybound Rust modules must remain private\n' >&2
  exit 1
fi

expected_exports='pub use error::QueryboundError;
pub use planner::{ExecutionConfig, ExecutionResult, JsonDocument, Planner, PreparedQuery};'
actual_exports="$(grep -E '^pub[[:space:]]' src/lib.rs || true)"
if [ "$actual_exports" != "$expected_exports" ]; then
  printf 'error: src/lib.rs must expose only the curated planner API\n' >&2
  diff -u <(printf '%s\n' "$expected_exports") <(printf '%s\n' "$actual_exports") >&2 || true
  exit 1
fi
