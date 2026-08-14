use super::QueryBindings;

pub(super) fn aggregate_sql(binding: &QueryBindings<'_>) -> String {
    let QueryBindings {
        source,
        timestamp,
        span_kind,
        service_name,
        environment,
        tenant,
        route,
        status,
        duration,
        method_filter,
        ..
    } = binding;
    format!(
        r"WITH
  ({route}) AS route,
  ({status}) AS span_status
SELECT
  route,
  countIf(({timestamp}) >= {{baseline_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{baseline_end:DateTime64(9, 'UTC')}}) AS baseline_request_count,
  countIf(({timestamp}) >= {{baseline_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{baseline_end:DateTime64(9, 'UTC')}} AND span_status = {{error_status:String}}) AS baseline_error_count,
  if(baseline_request_count = 0, NULL, baseline_error_count / baseline_request_count) AS baseline_error_rate,
  if(baseline_request_count = 0, NULL, quantileExactHighIf(0.95)({duration}, ({timestamp}) >= {{baseline_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{baseline_end:DateTime64(9, 'UTC')}})) AS baseline_duration_p95_ns,
  countIf(({timestamp}) >= {{candidate_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{candidate_end:DateTime64(9, 'UTC')}}) AS candidate_request_count,
  countIf(({timestamp}) >= {{candidate_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{candidate_end:DateTime64(9, 'UTC')}} AND span_status = {{error_status:String}}) AS candidate_error_count,
  if(candidate_request_count = 0, NULL, candidate_error_count / candidate_request_count) AS candidate_error_rate,
  if(candidate_request_count = 0, NULL, quantileExactHighIf(0.95)({duration}, ({timestamp}) >= {{candidate_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{candidate_end:DateTime64(9, 'UTC')}})) AS candidate_duration_p95_ns
FROM {source}
WHERE (
    (({timestamp}) >= {{baseline_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{baseline_end:DateTime64(9, 'UTC')}})
    OR (({timestamp}) >= {{candidate_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{candidate_end:DateTime64(9, 'UTC')}})
  )
  AND ({span_kind}) = {{span_kind:String}}
  AND ({service_name}) = {{service_name:String}}
  AND ({environment}) = {{environment_name:String}}{method_filter}
  AND ({tenant}) = {{tenant_id:String}}
GROUP BY route
ORDER BY candidate_error_rate DESC NULLS LAST, route ASC NULLS FIRST
LIMIT {{group_limit:UInt64}}
FORMAT JSONEachRow",
    )
}

pub(super) fn examples_sql(binding: &QueryBindings<'_>) -> String {
    let QueryBindings {
        source,
        timestamp,
        span_kind,
        service_name,
        environment,
        tenant,
        route,
        status,
        duration,
        trace_id,
        method_filter,
        ..
    } = binding;
    format!(
        r"SELECT
  window_id,
  route,
  TraceId
FROM (
  SELECT
    'baseline' AS window_id,
    ({route}) AS route,
    ({trace_id}) AS TraceId,
    ({duration}) AS example_duration
  FROM {source}
  WHERE ({timestamp}) >= {{baseline_start:DateTime64(9, 'UTC')}}
    AND ({timestamp}) < {{baseline_end:DateTime64(9, 'UTC')}}
    AND ({span_kind}) = {{span_kind:String}}
    AND ({status}) = {{error_status:String}}
    AND ({service_name}) = {{service_name:String}}
    AND ({environment}) = {{environment_name:String}}{method_filter}
    AND ({tenant}) = {{tenant_id:String}}

  UNION ALL

  SELECT
    'candidate' AS window_id,
    ({route}) AS route,
    ({trace_id}) AS TraceId,
    ({duration}) AS example_duration
  FROM {source}
  WHERE ({timestamp}) >= {{candidate_start:DateTime64(9, 'UTC')}}
    AND ({timestamp}) < {{candidate_end:DateTime64(9, 'UTC')}}
    AND ({span_kind}) = {{span_kind:String}}
    AND ({status}) = {{error_status:String}}
    AND ({service_name}) = {{service_name:String}}
    AND ({environment}) = {{environment_name:String}}{method_filter}
    AND ({tenant}) = {{tenant_id:String}}
)
WHERE route IN {{selected_routes:Array(String)}}
  OR ({{include_missing_route:Bool}} AND route IS NULL)
ORDER BY window_id ASC, route ASC NULLS FIRST, example_duration DESC, TraceId ASC
LIMIT {{examples_per_group:UInt64}} BY window_id, route
FORMAT JSONEachRow",
    )
}
