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

mod bindings;
mod render;

use self::bindings::{AggregateTimes, QueryBindings, parse_datetime, window};
use self::render::{aggregate_apl, example_apl};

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

fn probe_limit(requested: RequestedLimit, resource: &str) -> Result<i64, ContractError> {
    let requested = i64::try_from(requested.0).map_err(|error| {
        ContractError::new(
            "representational_limit",
            "$.normalized_plan",
            format!(
                "resource={resource} APL long configured_limit={} requested={}: {error}",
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
