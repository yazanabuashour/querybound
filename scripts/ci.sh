#!/usr/bin/env bash
set -Eeuo pipefail

repo_root="$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

scripts/check-rust-toolchain.sh
case "${1:-all}" in
  all) shellcheck install.sh scripts/*.sh ;;
  macos) ;;
  *) printf 'usage: scripts/ci.sh [all|macos]\n' >&2; exit 2 ;;
esac

scripts/check-policy.sh
scripts/check-rust-source-size.sh
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo build --locked --release

target/release/querybound fixture verify >/dev/null
cargo test --locked
scripts/test-install.sh
scripts/test-release-install.sh target/release/querybound

output_dir="$(mktemp -d "${TMPDIR:-/tmp}/querybound-ci.XXXXXX")"
trap 'find "$output_dir" -type f -delete 2>/dev/null || true; rmdir "$output_dir" 2>/dev/null || true' EXIT

target/release/querybound explain >"$output_dir/clickhouse.json"
cargo run --locked --release --example explain >"$output_dir/library-example.json"
jq -S . "$output_dir/clickhouse.json" >"$output_dir/clickhouse.canonical.json"
jq -S . "$output_dir/library-example.json" >"$output_dir/library-example.canonical.json"
cmp "$output_dir/clickhouse.canonical.json" "$output_dir/library-example.canonical.json"

target/release/querybound explain \
  --profile profiles/v0/axiom.json \
  --policy policies/development-tenant-a.json \
  >"$output_dir/axiom.json"
target/release/querybound explain \
  --request examples/request-v1.json \
  --catalog catalog/v1/catalog.json \
  --profile profiles/v1/clickhouse.json \
  >"$output_dir/clickhouse-v1.json"
target/release/querybound explain \
  --request examples/request-v1.json \
  --catalog catalog/v1/catalog.json \
  --profile profiles/v1/axiom.json \
  --policy policies/development-tenant-a.json \
  >"$output_dir/axiom-v1.json"
jq -e . \
  schema/query-v0.schema.json \
  schema/query-v1.schema.json \
  schema/result-v0.schema.json \
  schema/result-v1.schema.json \
  >/dev/null

jq -e '
  .schema_version == "querybound-explain/v2"
  and (.axiom_compilation.queries | length) == 3
' "$output_dir/axiom.json" >/dev/null

jq -e '
  .normalized_plan.plan_version == "querybound-plan/v1"
  and (.normalized_plan.predicates | any(
    .field == "http.request.method"
    and .operation == "eq"
    and .value == "GET"
    and .origin == "request"
  ))
  and .execution.eligible == true
' "$output_dir/clickhouse-v1.json" >/dev/null

jq -e '
  .normalized_plan.plan_version == "querybound-plan/v1"
  and (.axiom_compilation.queries | all(
    .apl | contains("http_method:string = \"GET\"")
  ))
  and .execution.eligible == false
' "$output_dir/axiom-v1.json" >/dev/null

if target/release/querybound execute \
  --profile profiles/v0/axiom.json \
  --policy policies/development-tenant-a.json \
  >"$output_dir/axiom-degraded-output.json" \
  2>"$output_dir/axiom-degraded-error.json"; then
  printf 'error: Axiom degradation executed without explicit request permission\n' >&2
  exit 1
fi
jq -e '
  .error.code == "unsupported_execution"
  and .error.path == "$.semantics.status"
' "$output_dir/axiom-degraded-error.json" >/dev/null
