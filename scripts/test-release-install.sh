#!/bin/sh

set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
binary=${1:-$root/target/release/querybound}
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$root/Cargo.toml" | head -n 1)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/querybound-release-install.XXXXXX")
trap 'rm -rf "$tmp"' 0
trap 'exit 1' 1 2 3 15

fail() {
    printf 'test-release-install: %s\n' "$*" >&2
    exit 1
}

case "$(uname -s)" in
    Linux) platform=unknown-linux-gnu ;;
    Darwin) platform=apple-darwin ;;
    *) fail "unsupported test operating system" ;;
esac
case "$(uname -m)" in
    x86_64|amd64) architecture=x86_64 ;;
    arm64|aarch64) architecture=aarch64 ;;
    *) fail "unsupported test architecture" ;;
esac
asset="querybound-$architecture-$platform"
release="$tmp/releases/download/v$version"
mkdir -p "$release" "$tmp/home"
cp "$binary" "$release/$asset"
if command -v sha256sum >/dev/null 2>&1; then
    (cd "$release" && sha256sum "$asset" > SHA256SUMS)
else
    (cd "$release" && shasum -a 256 "$asset" > SHA256SUMS)
fi

HOME="$tmp/home" "$root/install.sh" \
    --release-base "file://$tmp/releases" \
    --version "$version"

installed="$tmp/home/.local/bin/querybound"
"$root/scripts/test-release-binary.sh" "$installed"

printf 'release install test passed\n'

