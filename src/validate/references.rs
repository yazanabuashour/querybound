use std::collections::HashSet;

use super::{REQUIRED_CAPABILITIES, contract};
use crate::error::ContractError;
use crate::model::{BackendProfile, Catalog, Policy, QUERY_V1_VERSION, Request};

pub(super) fn validate_references(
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
