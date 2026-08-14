use std::collections::HashSet;

use super::contract;
use crate::error::ContractError;
use crate::model::{
    BackendProfile, CATALOG_V1_VERSION, CATALOG_VERSION, Catalog, POLICY_VERSION, PROFILE_VERSION,
    Policy,
};

pub fn validate_planner_config(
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
