mod config;
mod references;
mod request;
mod window;

pub use self::config::{
    validate_catalog, validate_planner_config, validate_policy, validate_profile,
};
use self::references::validate_references;
use self::request::{validate_request_context, validate_request_version, validate_result_shape};
use self::window::validate_window;
use crate::error::ContractError;
use crate::model::{BackendProfile, Catalog, Policy, Request};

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
    validate_request_context(request, catalog)?;
    validate_window("baseline", &request.compare.baseline)?;
    validate_window("candidate", &request.compare.candidate)?;
    validate_result_shape(request)?;
    validate_references(request, catalog, profile, policy)
}

fn contract(
    code: &'static str,
    path: impl Into<String>,
    message: impl Into<String>,
) -> ContractError {
    ContractError::new(code, path, message)
}
