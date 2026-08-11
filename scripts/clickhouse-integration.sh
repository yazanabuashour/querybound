#!/usr/bin/env bash
set -Eeuo pipefail

repo_root="$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root" || exit 1

for command in cargo docker jq; do
  if ! command -v "$command" >/dev/null 2>&1; then
    printf 'error: %s is required\n' "$command" >&2
    exit 127
  fi
done

clickhouse_image="${QUERYBOUND_CLICKHOUSE_IMAGE:-clickhouse/clickhouse-server@sha256:4fe3351f643fec83f751b1991077b50354aaa8789c044ef1afe11098ec8b289a}"
if ! docker image inspect "$clickhouse_image" >/dev/null 2>&1; then
  printf 'error: required ClickHouse image is unavailable: %s\n' "$clickhouse_image" >&2
  printf 'pull it explicitly before running this live integration\n' >&2
  exit 1
fi

container_name="querybound-clickhouse-integration-$$"
output_dir="$(mktemp -d "${TMPDIR:-/tmp}/querybound-clickhouse-integration.XXXXXX")"

cleanup() {
  docker rm -f "$container_name" >/dev/null 2>&1 || true
  find "$output_dir" -type f -delete 2>/dev/null || true
  rmdir "$output_dir" 2>/dev/null || true
}
trap cleanup EXIT

docker run -d --name "$container_name" -p 127.0.0.1::8123 "$clickhouse_image" >/dev/null
until docker exec "$container_name" clickhouse-client --query 'SELECT 1' >/dev/null 2>&1; do
  if [ "$(docker inspect --format '{{.State.Running}}' "$container_name")" != "true" ]; then
    docker logs "$container_name" >&2
    printf 'error: ClickHouse container stopped before becoming ready\n' >&2
    exit 1
  fi
done

backend_version="$(docker exec "$container_name" clickhouse-client --query 'SELECT version()')"
case "$backend_version" in
26.7.*) ;;
*)
  printf 'error: backend version configured=26.7 requested=%s\n' "$backend_version" >&2
  exit 1
  ;;
esac

docker exec "$container_name" clickhouse-client --multiquery --query "
  CREATE DATABASE otel;
  CREATE TABLE otel.otel_traces (
    Timestamp DateTime64(9, 'UTC'),
    TraceId String,
    SpanId String,
    ParentSpanId String,
    SpanKind String,
    StatusCode String,
    Duration UInt64,
    ServiceName String,
    ResourceAttributes Map(String, String),
    SpanAttributes Map(String, String)
  ) ENGINE = MergeTree ORDER BY (Timestamp, TraceId, SpanId);
  CREATE USER stq_readonly IDENTIFIED WITH plaintext_password BY 'development-only';
  GRANT SELECT ON otel.otel_traces TO stq_readonly;
"

jq -c '{
  Timestamp: .timestamp,
  TraceId: .trace_id,
  SpanId: .span_id,
  ParentSpanId: .parent_span_id,
  SpanKind: .span_kind,
  StatusCode: .status_code,
  Duration: .duration_ns,
  ServiceName: .resource["service.name"],
  ResourceAttributes: .resource,
  SpanAttributes: .attributes
}' fixtures/v0/development/spans.jsonl |
  docker exec -i "$container_name" clickhouse-client \
    --query 'INSERT INTO otel.otel_traces FORMAT JSONEachRow'

fixture_records="$(wc -l <fixtures/v0/development/spans.jsonl)"
loaded_records="$(docker exec "$container_name" clickhouse-client --query 'SELECT count() FROM otel.otel_traces')"
if [ "$loaded_records" != "$fixture_records" ]; then
  printf 'error: resource=development fixture rows configured=%s requested=%s\n' \
    "$fixture_records" "$loaded_records" >&2
  exit 1
fi

docker exec -i "$container_name" clickhouse-client --multiquery --format JSONEachRow \
  --param_baseline_start='2026-07-01 00:00:00' \
  --param_baseline_end='2026-07-01 01:00:00' \
  --param_candidate_start='2026-07-01 02:00:00' \
  --param_candidate_end='2026-07-01 03:00:00' \
  --param_service_name='payments' \
  --param_environment_name='production' \
  --param_tenant_id='tenant-a' \
  --param_group_limit=10 \
  --param_selected_routes="['/checkout','/refund']" \
  --param_include_missing_route=true \
  --param_examples_per_group=2 \
  <fixtures/v0/baselines/clickhouse.sql >"$output_dir/raw-baseline.jsonl"
raw_response_bytes="$(wc -c <"$output_dir/raw-baseline.jsonl")"

jq -s -S '
  .[0:3] as $metrics |
  .[3:] as $examples |
  [
    $metrics[] as $metric |
    {
      "http.route": $metric.route,
      baseline: {
        request_count: $metric.baseline_request_count,
        error_count: $metric.baseline_error_count,
        error_rate: $metric.baseline_error_rate,
        duration_p95_ns: $metric.baseline_duration_p95_ns
      },
      candidate: {
        request_count: $metric.candidate_request_count,
        error_count: $metric.candidate_error_count,
        error_rate: $metric.candidate_error_rate,
        duration_p95_ns: $metric.candidate_duration_p95_ns
      },
      failed_trace_examples: {
        baseline: [
          $examples[] |
          select(.window_id == "baseline" and .route == $metric.route) |
          .TraceId
        ],
        candidate: [
          $examples[] |
          select(.window_id == "candidate" and .route == $metric.route) |
          .TraceId
        ]
      }
    }
  ]
' "$output_dir/raw-baseline.jsonl" >"$output_dir/raw-groups.json"
diff -u \
  <(jq -S .groups fixtures/v0/development/expected.json) \
  "$output_dir/raw-groups.json"

if docker exec "$container_name" clickhouse-client \
  --user stq_readonly --password development-only \
  --query "INSERT INTO otel.otel_traces (TraceId) VALUES ('forbidden')" >/dev/null 2>&1; then
  printf 'error: read-only integration identity unexpectedly wrote telemetry\n' >&2
  exit 1
fi

backend_port="$(docker port "$container_name" 8123/tcp | sed 's/.*://')"
backend_url="http://127.0.0.1:${backend_port}"

cargo build --locked
QUERYBOUND_CLICKHOUSE_PASSWORD=development-only target/debug/querybound execute \
  --clickhouse-url "$backend_url" \
  --clickhouse-user stq_readonly >"$output_dir/development.json"
QUERYBOUND_CLICKHOUSE_PASSWORD=development-only target/debug/querybound execute \
  --request examples/no-data-request.json \
  --clickhouse-url "$backend_url" \
  --clickhouse-user stq_readonly >"$output_dir/no-data.json"
QUERYBOUND_CLICKHOUSE_PASSWORD=development-only target/debug/querybound execute \
  --request examples/request-v1.json \
  --catalog catalog/v1/catalog.json \
  --profile profiles/v1/clickhouse.json \
  --clickhouse-url "$backend_url" \
  --clickhouse-user stq_readonly >"$output_dir/method-scoped.json"
jq '
  .compare.candidate = {
    "start": "2026-07-01T00:00:00Z",
    "end": "2026-07-01T00:30:00Z"
  }
' examples/request.json >"$output_dir/overlap-request.json"
QUERYBOUND_CLICKHOUSE_PASSWORD=development-only target/debug/querybound execute \
  --request "$output_dir/overlap-request.json" \
  --clickhouse-url "$backend_url" \
  --clickhouse-user stq_readonly >"$output_dir/overlap.json"
jq '.disclose_compiled_queries = false' policies/development-tenant-a.json \
  >"$output_dir/redacted-policy.json"
QUERYBOUND_CLICKHOUSE_PASSWORD=development-only target/debug/querybound execute \
  --policy "$output_dir/redacted-policy.json" \
  --clickhouse-url "$backend_url" \
  --clickhouse-user stq_readonly >"$output_dir/redacted.json"

jq -e '
  .schema_version == "querybound-result/v0"
  and .semantics.status == "exact"
  and .execution.backend.kind == "clickhouse"
  and (.execution.queries | map(.id)) == ["aggregate", "failed_trace_examples"]
  and (.execution.queries | all(.read_rows != null and .read_bytes != null))
  and .execution.truncated == true
  and .execution.scanned.rows != null
  and .execution.scanned.bytes != null
' "$output_dir/development.json" >/dev/null

jq -e '
  (.execution.queries | map(.id)) == ["aggregate"]
  and .execution.truncated == false
' "$output_dir/no-data.json" >/dev/null

jq -e '
  .semantics.status == "exact"
  and .execution.backend.kind == "clickhouse"
  and ([.rows[].baseline.request_count] | add) == 3
  and ([.rows[].candidate.request_count] | add) == 3
  and ([.rows[]."http.route"] | sort) == [null, "/checkout"]
  and ([.rows[] | select(."http.route" == "/refund")] | length) == 0
' "$output_dir/method-scoped.json" >/dev/null

jq -e '
  ([.rows[].baseline.request_count] | add) == 6
  and ([.rows[].candidate.request_count] | add) == 5
  and ([.rows[] | select(."http.route" == "/checkout") | .failed_trace_examples.baseline[]] | index("00000000000000000000000000000002")) != null
  and ([.rows[] | select(."http.route" == "/checkout") | .failed_trace_examples.candidate[]] | index("00000000000000000000000000000002")) != null
' "$output_dir/overlap.json" >/dev/null

jq -e --slurpfile disclosed "$output_dir/development.json" '
  (.execution.queries | all(.query == "<redacted by policy>"))
  and .rows == $disclosed[0].rows
' "$output_dir/redacted.json" >/dev/null

jq -n -S \
  --slurpfile result "$output_dir/development.json" \
  --slurpfile no_data "$output_dir/no-data.json" \
  --argjson records "$fixture_records" '
  $result[0] as $result |
  $no_data[0] as $no_data |
  {
    fixture: "development",
    population: {
      baseline_eligible_spans: ([$result.rows[].baseline.request_count] | add // 0),
      candidate_eligible_spans: ([$result.rows[].candidate.request_count] | add // 0),
      excluded_spans: (
        $records - ([$result.rows[].baseline.request_count, $result.rows[].candidate.request_count] | add // 0)
      )
    },
    groups: $result.rows,
    no_data: {groups: $no_data.rows, error_rate: null}
  }
' >"$output_dir/observed.json"

diff -u \
  <(jq -S . fixtures/v0/development/expected.json) \
  "$output_dir/observed.json"

jq -c '{
  backend: .execution.backend,
  queries: [.execution.queries[] | {
    id,
    elapsed_ns,
    read_rows,
    read_bytes
  }],
  scanned: .execution.scanned,
  elapsed_ns: .execution.elapsed_ns
}' "$output_dir/development.json" |
  jq -c --argjson raw_response_bytes "$raw_response_bytes" \
    '. + {synthetic_raw_response_bytes: $raw_response_bytes}'
printf 'ClickHouse development fixture: exact\n'
