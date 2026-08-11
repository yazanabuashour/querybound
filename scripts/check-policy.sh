#!/usr/bin/env bash
set -Eeuo pipefail

repo_root="$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

metadata="$(cargo metadata --locked --no-deps --format-version 1)"
if [ -e src/lib.rs ] ||
  printf '%s\n' "$metadata" |
    grep -Eq '"kind":\[[^]]*"(lib|rlib|dylib|cdylib|staticlib|proc-macro)"'; then
  printf 'error: querybound is binary-only; remove the Rust library target\n' >&2
  exit 1
fi

if grep -REq '^[[:space:]]*pub[[:space:]]+(unsafe[[:space:]]+)?mod[[:space:]]' src --include='*.rs'; then
  printf 'error: querybound Rust modules must remain private\n' >&2
  exit 1
fi
