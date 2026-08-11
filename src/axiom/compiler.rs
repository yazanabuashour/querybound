use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::Value;

use super::REDACTED;
use crate::error::ContractError;
use crate::model::{
    AxiomCompilation, AxiomCompiledQuery, AxiomCompletion, AxiomParameter, BackendProfile, Plan,
    RequestedLimit,
};

#[derive(Clone, Copy)]
pub(super) enum RouteBinding<'a> {
    Operator,
    Returned(Option<&'a str>),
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
    method_declaration: String,
    method_filter: String,
}

impl<'a> QueryBindings<'a> {
    fn new(plan: &'a Plan, profile: &'a BackendProfile) -> Result<Self, ContractError> {
        let method_value = optional_predicate(plan, "http.request.method");
        let method_mapping = method_value
            .map(|_| mapping(profile, "http.request.method"))
            .transpose()?;
        let method_declaration = match method_value {
            Some(value) => format!("  http_method:string = {},\n", apl_string(value)?),
            None => String::new(),
        };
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
            method_declaration,
            method_filter: method_mapping.map_or_else(String::new, |mapping| {
                format!("\n  and ({mapping}) == http_method")
            }),
        })
    }
}

struct AggregateTimes {
    baseline_start: DateTime<Utc>,
    baseline_end: DateTime<Utc>,
    candidate_start: DateTime<Utc>,
    candidate_end: DateTime<Utc>,
    outer_start: DateTime<Utc>,
    outer_end: DateTime<Utc>,
}

impl AggregateTimes {
    fn new(plan: &Plan) -> Result<Self, ContractError> {
        let baseline = window(plan, "baseline")?;
        let candidate = window(plan, "candidate")?;
        let baseline_start = parse_datetime(&baseline.start)?;
        let baseline_end = parse_datetime(&baseline.end)?;
        let candidate_start = parse_datetime(&candidate.start)?;
        let candidate_end = parse_datetime(&candidate.end)?;
        Ok(Self {
            outer_start: baseline_start.min(candidate_start),
            outer_end: baseline_end.max(candidate_end),
            baseline_start,
            baseline_end,
            candidate_start,
            candidate_end,
        })
    }
}

pub fn compile(
    plan: &Plan,
    profile: &BackendProfile,
    disclose: bool,
) -> Result<AxiomCompilation, ContractError> {
    if profile.backend.kind != "axiom" {
        return Err(ContractError::new(
            "unsupported_backend",
            "$.backend_profile.backend.kind",
            format!("implemented=\"axiom\" requested={:?}", profile.backend.kind),
        ));
    }
    let bindings = QueryBindings::new(plan, profile)?;
    let mut queries = vec![
        compile_aggregate_query(plan, &bindings)?,
        compile_example_query_with_bindings(plan, &bindings, "baseline", RouteBinding::Operator)?,
        compile_example_query_with_bindings(plan, &bindings, "candidate", RouteBinding::Operator)?,
    ];
    if !disclose {
        redact(&mut queries);
    }
    Ok(AxiomCompilation {
        mode: "direct",
        queries,
        completion: AxiomCompletion {
            partial: "unknown_until_backend_response",
            sampling: "backend_not_reported",
            required_receipts: vec![
                "status.isPartial",
                "every status.messages entry",
                "status.rowsExamined and status.rowsMatched",
                "status.elapsedTime with unit unavailable",
            ],
        },
        notes: vec![
            "Axiom percentileif is estimated and rounded to the nearest integer nanosecond; duration p95 is degraded from exact_high",
            "validated RFC3339 windows are rendered as datetime literals because Axiom query variables do not preserve datetime comparison types",
            "bound string values are rendered as escaped query-parameter defaults because Axiom REST variables did not bind declared parameters in the live probe",
            "the aggregate scans the smallest enclosing interval because Axiom rejects an OR of timestamp ranges; gap rows cannot contribute to either window",
            "run a failed-trace template only when its returned group and window has a nonzero aggregate error count; bind route_value or route_missing",
            "failed-trace duration is projected as numeric nanoseconds so response normalization does not depend on formatted timespan strings",
            "retain the requested example limit and use the extra row only to report truncation",
            "do not claim completion when isPartial is true or a response message names a limiting condition",
        ],
    })
}

fn redact(queries: &mut [AxiomCompiledQuery]) {
    for query in queries {
        REDACTED.clone_into(&mut query.apl);
        REDACTED.clone_into(&mut query.start_time);
        REDACTED.clone_into(&mut query.end_time);
        for parameter in &mut query.parameters {
            if parameter.value.is_some() {
                parameter.value = Some(Value::String(REDACTED.to_owned()));
            }
        }
    }
}

fn compile_aggregate_query(
    plan: &Plan,
    bindings: &QueryBindings<'_>,
) -> Result<AxiomCompiledQuery, ContractError> {
    let times = AggregateTimes::new(plan)?;
    Ok(AxiomCompiledQuery {
        id: "aggregate",
        apl: aggregate_apl(bindings, &times, probe_limit(plan.limit, "groups")?)?,
        start_time: times
            .outer_start
            .to_rfc3339_opts(SecondsFormat::AutoSi, true),
        end_time: times.outer_end.to_rfc3339_opts(SecondsFormat::AutoSi, true),
        parameters: common_parameters(bindings),
        run: "once; retain the requested group limit and use the extra row only to report truncation",
    })
}

fn aggregate_apl(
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

pub(super) fn compile_example_query(
    plan: &Plan,
    profile: &BackendProfile,
    window_id: &'static str,
    route_binding: RouteBinding<'_>,
) -> Result<AxiomCompiledQuery, ContractError> {
    let bindings = QueryBindings::new(plan, profile)?;
    compile_example_query_with_bindings(plan, &bindings, window_id, route_binding)
}

fn compile_example_query_with_bindings(
    plan: &Plan,
    bindings: &QueryBindings<'_>,
    window_id: &'static str,
    route_binding: RouteBinding<'_>,
) -> Result<AxiomCompiledQuery, ContractError> {
    let window = window(plan, window_id)?;
    let start_time = parse_datetime(&window.start)?;
    let end_time = parse_datetime(&window.end)?;
    let route_value = match route_binding {
        RouteBinding::Operator | RouteBinding::Returned(None) => "",
        RouteBinding::Returned(Some(route)) => route,
    };
    let route_missing = matches!(route_binding, RouteBinding::Returned(None));
    let example_probe = probe_limit(plan.examples.per_group, "examples per window and group")?;
    Ok(AxiomCompiledQuery {
        id: match window_id {
            "baseline" => "baseline_failed_trace_examples",
            "candidate" => "candidate_failed_trace_examples",
            _ => {
                return Err(ContractError::new(
                    "invalid_plan",
                    "$.normalized_plan.windows",
                    format!("unsupported example window {window_id:?}"),
                ));
            }
        },
        apl: example_apl(
            bindings,
            &start_time,
            &end_time,
            route_value,
            route_missing,
            example_probe,
        )?,
        start_time: start_time.to_rfc3339_opts(SecondsFormat::AutoSi, true),
        end_time: end_time.to_rfc3339_opts(SecondsFormat::AutoSi, true),
        parameters: example_parameters(bindings, route_binding, route_value, route_missing),
        run: "once per returned group and window with a nonzero aggregate error count; bind the group route and discard the extra probe row",
    })
}

fn example_apl(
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

fn common_parameters(binding: &QueryBindings<'_>) -> Vec<AxiomParameter> {
    let mut parameters = vec![
        string_parameter("span_kind", binding.kind_value, "semantic_catalog"),
        string_parameter("service_name", binding.service_value, "request"),
        string_parameter("environment_name", binding.environment_value, "request"),
    ];
    if let Some(value) = binding.method_value {
        parameters.push(string_parameter("http_method", value, "request"));
    }
    parameters.extend([
        string_parameter("tenant_id", binding.tenant_value, "policy"),
        string_parameter("error_status", binding.error_value, "semantic_catalog"),
    ]);
    parameters
}

fn example_parameters(
    binding: &QueryBindings<'_>,
    route_binding: RouteBinding<'_>,
    route_value: &str,
    route_missing: bool,
) -> Vec<AxiomParameter> {
    let mut parameters = common_parameters(binding);
    parameters.extend([
        AxiomParameter {
            name: "route_value",
            parameter_type: "string",
            value: match route_binding {
                RouteBinding::Operator => None,
                RouteBinding::Returned(_) => Some(Value::String(route_value.to_owned())),
            },
            source: "operator_returned_group",
        },
        AxiomParameter {
            name: "route_missing",
            parameter_type: "bool",
            value: match route_binding {
                RouteBinding::Operator => None,
                RouteBinding::Returned(_) => Some(Value::Bool(route_missing)),
            },
            source: "operator_returned_group",
        },
    ]);
    parameters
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

fn probe_limit(requested: RequestedLimit, resource: &str) -> Result<i64, ContractError> {
    let requested = i64::try_from(requested.0).map_err(|_| {
        ContractError::new(
            "representational_limit",
            "$.normalized_plan",
            format!(
                "resource={resource} APL long configured_limit={} requested={}",
                i64::MAX,
                requested.0
            ),
        )
    })?;
    requested.checked_add(1).ok_or_else(|| {
        ContractError::new(
            "representational_limit",
            "$.normalized_plan",
            format!(
                "resource={resource} probe configured_limit={} requested={}",
                i64::MAX,
                i128::from(requested).saturating_add(1)
            ),
        )
    })
}
fn parse_datetime(value: &str) -> Result<DateTime<Utc>, ContractError> {
    DateTime::parse_from_rfc3339(value)
        .map(|timestamp| timestamp.with_timezone(&Utc))
        .map_err(|error| {
            ContractError::new(
                "invalid_plan",
                "$.normalized_plan.windows",
                format!("RFC3339 timestamp required for Axiom compilation: {error}"),
            )
        })
}

fn axiom_datetime(value: &DateTime<Utc>) -> String {
    format!(
        "datetime({})",
        value.to_rfc3339_opts(SecondsFormat::AutoSi, true)
    )
}

fn apl_string(value: &str) -> Result<String, ContractError> {
    serde_json::to_string(value).map_err(|error| {
        ContractError::new(
            "invalid_plan",
            "$.normalized_plan.predicates",
            format!("encode APL string literal: {error}"),
        )
    })
}

fn string_parameter(name: &'static str, value: &str, source: &'static str) -> AxiomParameter {
    AxiomParameter {
        name,
        parameter_type: "string",
        value: Some(Value::String(value.to_owned())),
        source,
    }
}
