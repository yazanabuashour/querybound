-- Raw ClickHouse baseline for the frozen ClickStack OTel v2 profile.
-- Parameters are typed ClickHouse query parameters. Windows are [start, end).
-- The tenant parameter is trusted runtime state, not agent input.

WITH
  if(
    mapContains(SpanAttributes, 'http.route'),
    SpanAttributes['http.route'],
    NULL
  ) AS route
SELECT
  route,
  countIf(Timestamp >= {baseline_start:DateTime64(9, 'UTC')} AND Timestamp < {baseline_end:DateTime64(9, 'UTC')}) AS baseline_request_count,
  countIf(Timestamp >= {baseline_start:DateTime64(9, 'UTC')} AND Timestamp < {baseline_end:DateTime64(9, 'UTC')} AND if(empty(StatusCode), 'unset', lowerUTF8(StatusCode)) = 'error') AS baseline_error_count,
  if(baseline_request_count = 0, NULL, baseline_error_count / baseline_request_count) AS baseline_error_rate,
  if(baseline_request_count = 0, NULL, quantileExactHighIf(0.95)(Duration, Timestamp >= {baseline_start:DateTime64(9, 'UTC')} AND Timestamp < {baseline_end:DateTime64(9, 'UTC')})) AS baseline_duration_p95_ns,
  countIf(Timestamp >= {candidate_start:DateTime64(9, 'UTC')} AND Timestamp < {candidate_end:DateTime64(9, 'UTC')}) AS candidate_request_count,
  countIf(Timestamp >= {candidate_start:DateTime64(9, 'UTC')} AND Timestamp < {candidate_end:DateTime64(9, 'UTC')} AND if(empty(StatusCode), 'unset', lowerUTF8(StatusCode)) = 'error') AS candidate_error_count,
  if(candidate_request_count = 0, NULL, candidate_error_count / candidate_request_count) AS candidate_error_rate,
  if(candidate_request_count = 0, NULL, quantileExactHighIf(0.95)(Duration, Timestamp >= {candidate_start:DateTime64(9, 'UTC')} AND Timestamp < {candidate_end:DateTime64(9, 'UTC')})) AS candidate_duration_p95_ns
FROM otel.otel_traces
WHERE (
    (Timestamp >= {baseline_start:DateTime64(9, 'UTC')} AND Timestamp < {baseline_end:DateTime64(9, 'UTC')})
    OR (Timestamp >= {candidate_start:DateTime64(9, 'UTC')} AND Timestamp < {candidate_end:DateTime64(9, 'UTC')})
  )
  AND multiIf(SpanKind IN ('Server', 'SERVER', 'SPAN_KIND_SERVER'), 'server', lowerUTF8(SpanKind)) = 'server'
  AND ServiceName = {service_name:String}
  AND ResourceAttributes['deployment.environment.name'] = {environment_name:String}
  AND ResourceAttributes['tenant.id'] = {tenant_id:String}
GROUP BY route
ORDER BY candidate_error_rate DESC NULLS LAST, route ASC NULLS FIRST
LIMIT {group_limit:UInt64};

-- Run after the aggregate query, passing only its selected routes. A missing
-- route is selected separately because Array(Nullable(String)) parameters are
-- not assumed by this frozen baseline. The union preserves membership when
-- the two requested windows overlap.
SELECT window_id, route, TraceId, Duration
FROM (
  SELECT
    'baseline' AS window_id,
    if(mapContains(SpanAttributes, 'http.route'), SpanAttributes['http.route'], NULL) AS route,
    TraceId,
    Duration
  FROM otel.otel_traces
  WHERE Timestamp >= {baseline_start:DateTime64(9, 'UTC')}
    AND Timestamp < {baseline_end:DateTime64(9, 'UTC')}
    AND multiIf(SpanKind IN ('Server', 'SERVER', 'SPAN_KIND_SERVER'), 'server', lowerUTF8(SpanKind)) = 'server'
    AND if(empty(StatusCode), 'unset', lowerUTF8(StatusCode)) = 'error'
    AND ServiceName = {service_name:String}
    AND ResourceAttributes['deployment.environment.name'] = {environment_name:String}
    AND ResourceAttributes['tenant.id'] = {tenant_id:String}

  UNION ALL

  SELECT
    'candidate' AS window_id,
    if(mapContains(SpanAttributes, 'http.route'), SpanAttributes['http.route'], NULL) AS route,
    TraceId,
    Duration
  FROM otel.otel_traces
  WHERE Timestamp >= {candidate_start:DateTime64(9, 'UTC')}
    AND Timestamp < {candidate_end:DateTime64(9, 'UTC')}
    AND multiIf(SpanKind IN ('Server', 'SERVER', 'SPAN_KIND_SERVER'), 'server', lowerUTF8(SpanKind)) = 'server'
    AND if(empty(StatusCode), 'unset', lowerUTF8(StatusCode)) = 'error'
    AND ServiceName = {service_name:String}
    AND ResourceAttributes['deployment.environment.name'] = {environment_name:String}
    AND ResourceAttributes['tenant.id'] = {tenant_id:String}
  )
WHERE route IN {selected_routes:Array(String)}
  OR ({include_missing_route:Bool} AND route IS NULL)
ORDER BY window_id ASC, route ASC NULLS FIRST, Duration DESC, TraceId ASC
LIMIT {examples_per_group:UInt64} BY window_id, route;
