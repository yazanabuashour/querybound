use std::collections::HashSet;

use super::contract;
use crate::error::ContractError;
use crate::model::{
    CATALOG_V1_VERSION, CATALOG_VERSION, Catalog, Measure, QUERY_V1_VERSION, QUERY_VERSION, Request,
};

pub(super) fn validate_request_context(
    request: &Request,
    catalog: &Catalog,
) -> Result<(), ContractError> {
    if request.from.signal != catalog.source_type.signal {
        return Err(contract(
            "unsupported_source",
            "$.from.signal",
            format!(
                "supported={:?} requested={:?}",
                catalog.source_type.signal, request.from.signal
            ),
        ));
    }
    if request.from.semantic_type != catalog.source_type.semantic_type {
        return Err(contract(
            "unsupported_source",
            "$.from.semantic_type",
            format!(
                "supported={:?} requested={:?}",
                catalog.source_type.semantic_type, request.from.semantic_type
            ),
        ));
    }
    if request.scope.service_name.trim().is_empty() {
        return Err(contract(
            "invalid_scope",
            "$.scope.service.name",
            "a non-empty service name is required",
        ));
    }
    if request.scope.environment.trim().is_empty() {
        return Err(contract(
            "invalid_scope",
            "$.scope.deployment.environment.name",
            "a non-empty environment name is required",
        ));
    }
    if request.schema_version == QUERY_V1_VERSION
        && request
            .r#where
            .as_ref()
            .is_none_or(|predicate| predicate.http_request_method.trim().is_empty())
    {
        return Err(contract(
            "missing_field",
            "$.where.http.request.method",
            "a non-empty HTTP request method is required by querybound-query/v1",
        ));
    }
    Ok(())
}

pub(super) fn validate_result_shape(request: &Request) -> Result<(), ContractError> {
    if request.group_by != ["http.route"] {
        return Err(contract(
            "unsupported_grouping",
            "$.group_by",
            format!(
                "supported=[\"http.route\"] requested={:?}",
                request.group_by
            ),
        ));
    }
    validate_measures(&request.measures)?;
    if request.examples.relation != "trace" {
        return Err(contract(
            "unsupported_examples",
            "$.examples.relation",
            format!(
                "supported=\"trace\" requested={:?}",
                request.examples.relation
            ),
        ));
    }
    if request.examples.r#where.outcome != "error" {
        return Err(contract(
            "unsupported_examples",
            "$.examples.where.request.outcome",
            format!(
                "supported=\"error\" requested={:?}",
                request.examples.r#where.outcome
            ),
        ));
    }
    let expected_selection = [("span.duration", "desc"), ("trace.id", "asc")];
    if request.examples.selection.len() != expected_selection.len()
        || request
            .examples
            .selection
            .iter()
            .zip(expected_selection)
            .any(|(actual, expected)| actual.field != expected.0 || actual.direction != expected.1)
    {
        return Err(contract(
            "unsupported_examples",
            "$.examples.selection",
            "required ordering is span.duration desc, trace.id asc",
        ));
    }
    if request.examples.per_group.0 == 0 {
        return Err(contract(
            "invalid_limit",
            "$.examples.per_group",
            format!(
                "positive integer required; requested={}",
                request.examples.per_group
            ),
        ));
    }
    if !matches!(
        request.order_by.as_slice(),
        [order] if order.field == "candidate.request.error.rate" && order.direction == "desc"
    ) {
        return Err(contract(
            "unsupported_ordering",
            "$.order_by",
            "required ordering is candidate.request.error.rate desc",
        ));
    }
    if request.limit.0 == 0 {
        return Err(contract(
            "invalid_limit",
            "$.limit",
            format!("positive integer required; requested={}", request.limit),
        ));
    }
    if request.allow_degraded.is_none() {
        return Err(contract(
            "missing_field",
            "$.allow_degraded",
            "explicit degradation permission is required",
        ));
    }
    Ok(())
}

pub(super) fn validate_request_version(
    request: &Request,
    catalog: &Catalog,
) -> Result<(), ContractError> {
    let expected_catalog_version = match request.schema_version.as_str() {
        QUERY_VERSION => {
            if request.r#where.is_some() {
                return Err(contract(
                    "unsupported_field",
                    "$.where",
                    "querybound-query/v0 does not support request predicates",
                ));
            }
            CATALOG_VERSION
        }
        QUERY_V1_VERSION => CATALOG_V1_VERSION,
        _ => {
            return Err(contract(
                "unsupported_schema_version",
                "$.schema_version",
                format!(
                    "supported=[{QUERY_VERSION:?}, {QUERY_V1_VERSION:?}] requested={:?}",
                    request.schema_version
                ),
            ));
        }
    };
    if catalog.catalog_version != expected_catalog_version {
        return Err(contract(
            "incompatible_config",
            "$.catalog.catalog_version",
            format!(
                "request={:?} requires catalog_version={expected_catalog_version:?}; requested={:?}",
                request.schema_version, catalog.catalog_version
            ),
        ));
    }
    Ok(())
}

#[expect(
    clippy::float_cmp,
    reason = "the versioned request contract requires the exact JSON value 0.95"
)]
fn validate_measures(measures: &[Measure]) -> Result<(), ContractError> {
    if measures.len() != 4 {
        return Err(contract(
            "unsupported_measures",
            "$.measures",
            format!(
                "the first slice requires exactly four measures; requested={}",
                measures.len()
            ),
        ));
    }
    let expected = ["request.count", "request.error.count", "request.error.rate"];
    let mut seen = HashSet::new();
    let mut quantile = None;
    for (index, measure) in measures.iter().enumerate() {
        match measure {
            Measure::Id(id) if expected.contains(&id.as_str()) && seen.insert(id.as_str()) => {}
            Measure::Id(id) => {
                return Err(contract(
                    "unsupported_measures",
                    format!("$.measures[{index}]"),
                    format!("unexpected or duplicate measure {id:?}"),
                ));
            }
            Measure::Quantile(value) if quantile.is_none() => quantile = Some(value),
            Measure::Quantile(_) => {
                return Err(contract(
                    "unsupported_measures",
                    format!("$.measures[{index}]"),
                    "only one quantile measure is supported",
                ));
            }
        }
    }
    if let Some(missing) = expected.into_iter().find(|id| !seen.contains(id)) {
        return Err(contract(
            "unsupported_measures",
            "$.measures",
            format!("required measure {missing:?} is missing"),
        ));
    }
    let Some(quantile) = quantile else {
        return Err(contract(
            "unsupported_measures",
            "$.measures",
            "duration_p95 quantile is required",
        ));
    };
    if quantile.operation != "quantile"
        || quantile.field != "span.duration"
        || quantile.quantile != 0.95
        || quantile.alias != "duration_p95"
    {
        return Err(contract(
            "unsupported_measures",
            "$.measures",
            "required quantile is quantile(span.duration, 0.95) as duration_p95",
        ));
    }
    Ok(())
}
