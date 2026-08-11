use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::error::ContractError;
use crate::model::{BackendProfile, Plan, RequestedLimit};

#[derive(Clone, Debug, Serialize)]
pub(super) struct QueryParameter {
    pub(super) name: &'static str,
    pub(super) value: String,
}

#[derive(Debug, Serialize)]
pub(super) struct CompiledQuery {
    pub(super) id: &'static str,
    pub(super) sql: String,
    pub(super) parameters: Vec<QueryParameter>,
}

#[derive(Debug)]
pub(super) struct CompiledClickHouse {
    pub(super) aggregate: CompiledQuery,
    pub(super) examples: CompiledQuery,
}

struct QueryBindings<'a> {
    source: &'a str,
    timestamp: &'a str,
    span_kind: &'a str,
    service_name: &'a str,
    environment: &'a str,
    tenant: &'a str,
    route: &'a str,
    status: &'a str,
    duration: &'a str,
    trace_id: &'a str,
    kind_value: &'a str,
    service_value: &'a str,
    environment_value: &'a str,
    method_value: Option<&'a str>,
    tenant_value: &'a str,
    error_value: &'a str,
    method_filter: String,
}

impl<'a> QueryBindings<'a> {
    fn new(plan: &'a Plan, profile: &'a BackendProfile) -> Result<Self, ContractError> {
        let method_value = optional_predicate(plan, "http.request.method");
        let method_mapping = method_value
            .map(|_| mapping(profile, "http.request.method"))
            .transpose()?;
        Ok(Self {
            source: &profile.source,
            timestamp: mapping(profile, "span.timestamp")?,
            span_kind: mapping(profile, "span.kind")?,
            service_name: mapping(profile, "service.name")?,
            environment: mapping(profile, "deployment.environment.name")?,
            tenant: mapping(profile, "tenant.id")?,
            route: mapping(profile, "http.route")?,
            status: mapping(profile, "span.status")?,
            duration: mapping(profile, "span.duration")?,
            trace_id: mapping(profile, "trace.id")?,
            kind_value: predicate(plan, "span.kind")?,
            service_value: predicate(plan, "service.name")?,
            environment_value: predicate(plan, "deployment.environment.name")?,
            method_value,
            tenant_value: predicate(plan, "tenant.id")?,
            error_value: plan.examples.predicate.value.as_str(),
            method_filter: method_mapping.map_or_else(String::new, |mapping| {
                format!("\n  AND ({mapping}) = {{http_method:String}}")
            }),
        })
    }
}

pub(super) fn compile(
    plan: &Plan,
    profile: &BackendProfile,
) -> Result<CompiledClickHouse, ContractError> {
    let bindings = QueryBindings::new(plan, profile)?;
    let common = common_parameters(plan, &bindings)?;
    let mut aggregate_parameters = common.clone();
    aggregate_parameters.push(parameter(
        "group_limit",
        probe_limit(plan.limit, "groups")?.to_string(),
    ));
    let mut example_parameters = common;
    example_parameters.push(parameter(
        "examples_per_group",
        probe_limit(plan.examples.per_group, "examples per window and group")?.to_string(),
    ));
    Ok(CompiledClickHouse {
        aggregate: CompiledQuery {
            id: "aggregate",
            sql: aggregate_sql(&bindings),
            parameters: aggregate_parameters,
        },
        examples: CompiledQuery {
            id: "failed_trace_examples",
            sql: examples_sql(&bindings),
            parameters: example_parameters,
        },
    })
}

fn common_parameters(
    plan: &Plan,
    bindings: &QueryBindings<'_>,
) -> Result<Vec<QueryParameter>, ContractError> {
    let baseline = window(plan, "baseline")?;
    let candidate = window(plan, "candidate")?;
    let mut parameters = vec![
        parameter("baseline_start", clickhouse_datetime(&baseline.start)?),
        parameter("baseline_end", clickhouse_datetime(&baseline.end)?),
        parameter("candidate_start", clickhouse_datetime(&candidate.start)?),
        parameter("candidate_end", clickhouse_datetime(&candidate.end)?),
        parameter("span_kind", bindings.kind_value.to_owned()),
        parameter("service_name", bindings.service_value.to_owned()),
        parameter("environment_name", bindings.environment_value.to_owned()),
    ];
    if let Some(value) = bindings.method_value {
        parameters.push(parameter("http_method", value.to_owned()));
    }
    parameters.extend([
        parameter("tenant_id", bindings.tenant_value.to_owned()),
        parameter("error_status", bindings.error_value.to_owned()),
    ]);
    Ok(parameters)
}

fn aggregate_sql(binding: &QueryBindings<'_>) -> String {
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

fn examples_sql(binding: &QueryBindings<'_>) -> String {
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

fn window<'a>(plan: &'a Plan, id: &str) -> Result<&'a crate::model::PlanWindow, ContractError> {
    plan.windows
        .iter()
        .find(|window| window.id == id)
        .ok_or_else(|| {
            ContractError::new(
                "invalid_plan",
                "$.normalized_plan.windows",
                format!("required window {id:?} is missing"),
            )
        })
}

fn predicate<'a>(plan: &'a Plan, field: &str) -> Result<&'a str, ContractError> {
    plan.predicates
        .iter()
        .find(|predicate| predicate.field == field && predicate.operation == "eq")
        .map(|predicate| predicate.value.as_str())
        .ok_or_else(|| {
            ContractError::new(
                "invalid_plan",
                "$.normalized_plan.predicates",
                format!("required equality predicate for {field:?} is missing"),
            )
        })
}

fn optional_predicate<'a>(plan: &'a Plan, field: &str) -> Option<&'a str> {
    plan.predicates
        .iter()
        .find(|predicate| predicate.field == field && predicate.operation == "eq")
        .map(|predicate| predicate.value.as_str())
}

fn mapping<'a>(profile: &'a BackendProfile, field: &str) -> Result<&'a str, ContractError> {
    profile
        .mappings
        .iter()
        .find(|mapping| mapping.semantic_field == field)
        .map(|mapping| mapping.physical_expression.as_str())
        .ok_or_else(|| {
            ContractError::new(
                "invalid_config",
                "$.backend_profile.mappings",
                format!("required physical mapping for {field:?} is missing"),
            )
        })
}

pub(super) const fn parameter(name: &'static str, value: String) -> QueryParameter {
    QueryParameter { name, value }
}

pub(super) fn probe_limit(requested: RequestedLimit, resource: &str) -> Result<u64, ContractError> {
    requested.0.checked_add(1).ok_or_else(|| {
        ContractError::new(
            "representational_limit",
            "$.normalized_plan",
            format!(
                "resource={resource} probe configured_limit={} requested={}",
                u64::MAX,
                u128::from(requested.0).saturating_add(1)
            ),
        )
    })
}

pub(super) fn example_response_row_limit(
    groups: usize,
    per_group: RequestedLimit,
) -> Result<u64, ContractError> {
    let groups = u64::try_from(groups).map_err(|error| {
        ContractError::new(
            "representational_limit",
            "$.normalized_plan",
            format!(
                "resource=example response groups configured_limit={} requested={groups}: {error}",
                u64::MAX
            ),
        )
    })?;
    let probe = probe_limit(per_group, "examples per window and group")?;
    groups
        .checked_mul(2)
        .and_then(|windows| windows.checked_mul(probe))
        .ok_or_else(|| {
            ContractError::new(
                "representational_limit",
                "$.normalized_plan",
                format!(
                    "resource=example response rows configured_limit={} requested={groups}*2*{probe}",
                    u64::MAX
                ),
            )
        })
}

fn clickhouse_datetime(value: &str) -> Result<String, ContractError> {
    DateTime::parse_from_rfc3339(value)
        .map(|timestamp| {
            timestamp
                .with_timezone(&Utc)
                .format("%Y-%m-%d %H:%M:%S%.f")
                .to_string()
        })
        .map_err(|error| {
            ContractError::new(
                "invalid_plan",
                "$.normalized_plan.windows",
                format!("RFC3339 timestamp required for ClickHouse compilation: {error}"),
            )
        })
}
