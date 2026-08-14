use chrono::{DateTime, Utc};

use super::bindings::{AggregateTimes, QueryBindings};
use super::{apl_string, axiom_datetime};
use crate::error::ContractError;

pub(super) fn aggregate_apl(
    binding: &QueryBindings<'_>,
    times: &AggregateTimes,
    group_probe: i64,
) -> Result<String, ContractError> {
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
        method_declaration,
        method_filter,
        ..
    } = binding;
    Ok(format!(
        r"declare query_parameters (
  span_kind:string = {kind_literal},
  service_name:string = {service_literal},
  environment_name:string = {environment_literal},
{method_declaration}  tenant_id:string = {tenant_literal},
  error_status:string = {error_literal}
);
{source}
| where ({timestamp}) >= {outer_start} and ({timestamp}) < {outer_end}
  and ({span_kind}) == span_kind
  and ({service_name}) == service_name
  and ({environment}) == environment_name{method_filter}
  and ({tenant}) == tenant_id
| summarize
    baseline_request_count=countif(({timestamp}) >= {baseline_start} and ({timestamp}) < {baseline_end}),
    baseline_error_count=countif(({timestamp}) >= {baseline_start} and ({timestamp}) < {baseline_end} and ({status}) == error_status),
    baseline_duration_p95_ns=tolong(round(percentileif(({duration}) / 1ns, 95, ({timestamp}) >= {baseline_start} and ({timestamp}) < {baseline_end}), 0)),
    candidate_request_count=countif(({timestamp}) >= {candidate_start} and ({timestamp}) < {candidate_end}),
    candidate_error_count=countif(({timestamp}) >= {candidate_start} and ({timestamp}) < {candidate_end} and ({status}) == error_status),
    candidate_duration_p95_ns=tolong(round(percentileif(({duration}) / 1ns, 95, ({timestamp}) >= {candidate_start} and ({timestamp}) < {candidate_end}), 0))
  by http_route=({route})
| extend
    baseline_error_rate=iff(baseline_request_count == 0, real(null), todouble(baseline_error_count) / todouble(baseline_request_count)),
    candidate_error_rate=iff(candidate_request_count == 0, real(null), todouble(candidate_error_count) / todouble(candidate_request_count))
| where baseline_request_count > 0 or candidate_request_count > 0
| project
    http_route,
    baseline_request_count,
    baseline_error_count,
    baseline_error_rate,
    baseline_duration_p95_ns,
    candidate_request_count,
    candidate_error_count,
    candidate_error_rate,
    candidate_duration_p95_ns
| sort by candidate_error_rate desc nulls last, http_route asc nulls first
| limit {group_probe}",
        kind_literal = apl_string(binding.kind_value)?,
        service_literal = apl_string(binding.service_value)?,
        environment_literal = apl_string(binding.environment_value)?,
        tenant_literal = apl_string(binding.tenant_value)?,
        error_literal = apl_string(binding.error_value)?,
        baseline_start = axiom_datetime(&times.baseline_start),
        baseline_end = axiom_datetime(&times.baseline_end),
        candidate_start = axiom_datetime(&times.candidate_start),
        candidate_end = axiom_datetime(&times.candidate_end),
        outer_start = axiom_datetime(&times.outer_start),
        outer_end = axiom_datetime(&times.outer_end),
    ))
}

pub(super) fn example_apl(
    binding: &QueryBindings<'_>,
    start_time: &DateTime<Utc>,
    end_time: &DateTime<Utc>,
    route_value: &str,
    route_missing: bool,
    example_probe: i64,
) -> Result<String, ContractError> {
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
        method_declaration,
        method_filter,
        ..
    } = binding;
    Ok(format!(
        r"declare query_parameters (
  span_kind:string = {kind_literal},
  service_name:string = {service_literal},
  environment_name:string = {environment_literal},
{method_declaration}  tenant_id:string = {tenant_literal},
  error_status:string = {error_literal},
  route_value:string = {route_value_literal},
  route_missing:bool = {route_missing}
);
{source}
| where ({timestamp}) >= {window_start} and ({timestamp}) < {window_end}
  and ({span_kind}) == span_kind
  and ({service_name}) == service_name
  and ({environment}) == environment_name{method_filter}
  and ({tenant}) == tenant_id
  and ({status}) == error_status
| extend http_route=({route})
| where (route_missing == true and isnull(http_route))
    or (route_missing == false and http_route == route_value)
| project example_duration_ns=(({duration}) / 1ns), trace_id=({trace_id})
| sort by example_duration_ns desc, trace_id asc
| limit {example_probe}",
        kind_literal = apl_string(binding.kind_value)?,
        service_literal = apl_string(binding.service_value)?,
        environment_literal = apl_string(binding.environment_value)?,
        tenant_literal = apl_string(binding.tenant_value)?,
        error_literal = apl_string(binding.error_value)?,
        route_value_literal = apl_string(route_value)?,
        window_start = axiom_datetime(start_time),
        window_end = axiom_datetime(end_time),
    ))
}
