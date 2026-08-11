use std::collections::HashSet;

use chrono::DateTime;

use crate::error::ContractError;
use crate::model::{
    BackendProfile, CATALOG_V1_VERSION, CATALOG_VERSION, Catalog, MANIFEST_VERSION, Measure,
    POLICY_VERSION, PROFILE_VERSION, Policy, QUERY_V1_VERSION, QUERY_VERSION, Request,
};

pub const REQUIRED_CAPABILITIES: [&str; 8] = [
    "aggregate_by_window",
    "group_by_string",
    "missing_group_as_null",
    "conditional_count",
    "exact_duration_quantile",
    "deterministic_trace_examples",
    "half_open_time_window",
    "policy_predicate_pushdown",
];

pub fn validate(
    request: &Request,
    catalog: &Catalog,
    profile: &BackendProfile,
    policy: &Policy,
) -> Result<(), ContractError> {
    validate_request_version(request, catalog)?;
    validate_context(request, catalog, profile, policy)?;
    validate_window("baseline", &request.compare.baseline)?;
    validate_window("candidate", &request.compare.candidate)?;
    validate_result_shape(request)?;
    validate_references(request, catalog, profile, policy)
}

fn validate_context(
    request: &Request,
    catalog: &Catalog,
    profile: &BackendProfile,
    policy: &Policy,
) -> Result<(), ContractError> {
    if profile.catalog_id != catalog.id {
        return Err(contract(
            "incompatible_config",
            "$.backend_profile.catalog_id",
            format!(
                "catalog={:?} profile_catalog={:?}",
                catalog.id, profile.catalog_id
            ),
        ));
    }
    if !policy.read_only {
        return Err(contract(
            "unsafe_policy",
            "$.policy.read_only",
            "read-only access is required",
        ));
    }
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

fn validate_result_shape(request: &Request) -> Result<(), ContractError> {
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

fn validate_request_version(request: &Request, catalog: &Catalog) -> Result<(), ContractError> {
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

fn validate_window(id: &str, window: &crate::model::TimeWindow) -> Result<(), ContractError> {
    let start = DateTime::parse_from_rfc3339(&window.start).map_err(|error| {
        contract(
            "invalid_time_window",
            format!("$.compare.{id}.start"),
            format!("RFC3339 timestamp required: {error}"),
        )
    })?;
    let end = DateTime::parse_from_rfc3339(&window.end).map_err(|error| {
        contract(
            "invalid_time_window",
            format!("$.compare.{id}.end"),
            format!("RFC3339 timestamp required: {error}"),
        )
    })?;
    if start >= end {
        return Err(contract(
            "invalid_time_window",
            format!("$.compare.{id}"),
            format!(
                "half-open window requires start < end; start={:?} end={:?}",
                window.start, window.end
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

pub fn validate_catalog(catalog: &Catalog) -> Result<(), ContractError> {
    if ![CATALOG_VERSION, CATALOG_V1_VERSION].contains(&catalog.catalog_version.as_str())
        || catalog.id.is_empty()
    {
        return Err(contract(
            "invalid_config",
            "$.catalog",
            "unsupported or missing catalog identity",
        ));
    }
    let mut ids = HashSet::new();
    for field in &catalog.fields {
        if field.id.is_empty() || !ids.insert(field.id.as_str()) {
            return Err(contract(
                "invalid_config",
                "$.catalog.fields",
                format!("field IDs must be non-empty and unique; id={:?}", field.id),
            ));
        }
    }
    if !matches!(
        catalog.quantile_methods.as_slice(),
        [method]
            if method.id == "exact_high"
                && !method.definition.is_empty()
                && method.empty == "null"
    ) {
        return Err(contract(
            "invalid_config",
            "$.catalog.quantile_methods",
            "build 1 requires the exact_high method with a definition and null empty behavior",
        ));
    }
    Ok(())
}

pub fn validate_profile(profile: &BackendProfile) -> Result<(), ContractError> {
    if profile.profile_version != PROFILE_VERSION || profile.id.is_empty() {
        return Err(contract(
            "invalid_config",
            "$.backend_profile",
            "unsupported or missing backend profile identity",
        ));
    }
    if profile.backend.kind.is_empty()
        || profile.backend.version.is_empty()
        || profile.backend.storage_schema.is_empty()
        || profile.catalog_id.is_empty()
        || profile.source.is_empty()
    {
        return Err(contract(
            "invalid_config",
            "$.backend_profile",
            "backend kind, version, storage schema, catalog, and source are required",
        ));
    }
    let mut mappings = HashSet::new();
    for mapping in &profile.mappings {
        if mapping.semantic_field.is_empty()
            || mapping.physical_expression.is_empty()
            || mapping.null_behavior.is_empty()
            || mapping.classification != "exact"
        {
            return Err(contract(
                "invalid_config",
                "$.backend_profile.mappings",
                format!(
                    "mapping fields are required and build 1 supports only exact mappings; field={:?} classification={:?}",
                    mapping.semantic_field, mapping.classification
                ),
            ));
        }
        if !mappings.insert(mapping.semantic_field.as_str()) {
            return Err(contract(
                "invalid_config",
                "$.backend_profile.mappings",
                format!("duplicate mapping for {:?}", mapping.semantic_field),
            ));
        }
    }
    let mut capabilities = HashSet::new();
    for capability in &profile.capabilities {
        if capability.id.is_empty()
            || !capabilities.insert(capability.id.as_str())
            || !["exact", "degraded", "unsupported"].contains(&capability.status.as_str())
        {
            return Err(contract(
                "invalid_config",
                "$.backend_profile.capabilities",
                format!(
                    "capability IDs must be unique and statuses must be exact, degraded, or unsupported; id={:?} status={:?}",
                    capability.id, capability.status
                ),
            ));
        }
        if capability.status != "exact"
            && (capability.requested.is_empty()
                || capability.available.is_empty()
                || capability.effect.is_empty())
        {
            return Err(contract(
                "invalid_config",
                "$.backend_profile.capabilities",
                format!(
                    "non-exact capability {:?} must name requested, available, and effect",
                    capability.id
                ),
            ));
        }
    }
    Ok(())
}

pub fn validate_policy(policy: &Policy) -> Result<(), ContractError> {
    if policy.policy_version != POLICY_VERSION || policy.id.is_empty() {
        return Err(contract(
            "invalid_config",
            "$.policy",
            "unsupported or missing policy identity",
        ));
    }
    let scope = &policy.tenant_scope;
    if scope.identity.is_empty()
        || scope.field.is_empty()
        || scope.operation.is_empty()
        || scope.value.is_empty()
    {
        return Err(contract(
            "invalid_config",
            "$.policy.tenant_scope",
            "identity, field, operation, and value are required",
        ));
    }
    if scope.field != "tenant.id" || scope.operation != "eq" {
        return Err(contract(
            "invalid_config",
            "$.policy.tenant_scope",
            "build 1 requires tenant.id eq policy scope",
        ));
    }
    Ok(())
}

fn validate_references(
    request: &Request,
    catalog: &Catalog,
    profile: &BackendProfile,
    policy: &Policy,
) -> Result<(), ContractError> {
    let mut required_fields = vec![
        "span.timestamp",
        "span.kind",
        "service.name",
        "deployment.environment.name",
        policy.tenant_scope.field.as_str(),
        "http.route",
        "span.status",
        "span.duration",
        "trace.id",
    ];
    if request.schema_version == QUERY_V1_VERSION {
        required_fields.push("http.request.method");
    }
    let fields: HashSet<&str> = catalog
        .fields
        .iter()
        .map(|field| field.id.as_str())
        .collect();
    let mappings: HashSet<&str> = profile
        .mappings
        .iter()
        .map(|mapping| mapping.semantic_field.as_str())
        .collect();
    for id in required_fields {
        if !fields.contains(id) {
            return Err(contract(
                "invalid_config",
                "$.catalog.fields",
                format!("required field {id:?} is missing"),
            ));
        }
        if !mappings.contains(id) {
            return Err(contract(
                "invalid_config",
                "$.backend_profile.mappings",
                format!("required mapping {id:?} is missing"),
            ));
        }
    }
    let capabilities: HashSet<&str> = profile
        .capabilities
        .iter()
        .map(|capability| capability.id.as_str())
        .collect();
    for id in REQUIRED_CAPABILITIES {
        if !capabilities.contains(id) {
            return Err(contract(
                "invalid_config",
                "$.backend_profile.capabilities",
                format!("required capability {id:?} is missing"),
            ));
        }
    }
    Ok(())
}

pub fn validate_manifest_version(version: &str) -> Result<(), ContractError> {
    if version != MANIFEST_VERSION {
        return Err(contract(
            "invalid_manifest",
            "$.manifest_version",
            format!("unsupported version {version:?}"),
        ));
    }
    Ok(())
}

fn contract(
    code: &'static str,
    path: impl Into<String>,
    message: impl Into<String>,
) -> ContractError {
    ContractError::new(code, path, message)
}
