use chrono::{DateTime, Utc};

use super::apl_string;
use crate::error::ContractError;
use crate::model::{BackendProfile, Plan};

pub(super) struct QueryBindings<'a> {
    pub source: &'a str,
    pub timestamp: &'a str,
    pub span_kind: &'a str,
    pub service_name: &'a str,
    pub environment: &'a str,
    pub tenant: &'a str,
    pub route: &'a str,
    pub status: &'a str,
    pub duration: &'a str,
    pub trace_id: &'a str,
    pub kind_value: &'a str,
    pub service_value: &'a str,
    pub environment_value: &'a str,
    pub method_value: Option<&'a str>,
    pub tenant_value: &'a str,
    pub error_value: &'a str,
    pub method_declaration: String,
    pub method_filter: String,
}

impl<'a> QueryBindings<'a> {
    pub(super) fn new(plan: &'a Plan, profile: &'a BackendProfile) -> Result<Self, ContractError> {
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

pub(super) struct AggregateTimes {
    pub baseline_start: DateTime<Utc>,
    pub baseline_end: DateTime<Utc>,
    pub candidate_start: DateTime<Utc>,
    pub candidate_end: DateTime<Utc>,
    pub outer_start: DateTime<Utc>,
    pub outer_end: DateTime<Utc>,
}

impl AggregateTimes {
    pub(super) fn new(plan: &Plan) -> Result<Self, ContractError> {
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

pub(super) fn window<'a>(
    plan: &'a Plan,
    id: &str,
) -> Result<&'a crate::model::PlanWindow, ContractError> {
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

pub(super) fn predicate<'a>(plan: &'a Plan, field: &str) -> Result<&'a str, ContractError> {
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

pub(super) fn optional_predicate<'a>(plan: &'a Plan, field: &str) -> Option<&'a str> {
    plan.predicates
        .iter()
        .find(|predicate| predicate.field == field && predicate.operation == "eq")
        .map(|predicate| predicate.value.as_str())
}

pub(super) fn mapping<'a>(
    profile: &'a BackendProfile,
    field: &str,
) -> Result<&'a str, ContractError> {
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

pub(super) fn parse_datetime(value: &str) -> Result<DateTime<Utc>, ContractError> {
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
