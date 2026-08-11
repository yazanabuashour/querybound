#!/bin/sh

set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
binary=${1:-$root/target/release/querybound}
case "$binary" in
    /*) ;;
    *) binary=$(pwd)/$binary ;;
esac
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$root/Cargo.toml" | head -n 1)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/querybound-release-binary.XXXXXX")
trap 'rm -rf "$tmp"' 0
trap 'exit 1' 1 2 3 15

fail() {
    printf 'test-release-binary: %s\n' "$*" >&2
    exit 1
}

[ -n "$version" ] || fail "Cargo package version is missing"
[ -x "$binary" ] || fail "release binary is not executable: $binary"
[ "$("$binary" --version)" = "querybound $version" ] || fail "version output is wrong"
(cd "$tmp" && "$binary" explain > explain.json)
jq -e '
  .semantics.status == "exact"
  and .execution.implemented == true
  and .policy.read_only == true
' "$tmp/explain.json" >/dev/null

printf 'release binary test passed\n'
