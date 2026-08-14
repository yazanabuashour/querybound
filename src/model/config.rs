use serde::{Deserialize, Serialize};

use super::Predicate;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    clippy::struct_field_names,
    reason = "catalog_version is the versioned JSON contract field"
)]
pub struct Catalog {
    pub catalog_version: String,
    pub id: String,
    #[serde(rename = "source")]
    pub _source: CatalogSource,
    pub source_type: CatalogSourceType,
    pub fields: Vec<CatalogField>,
    #[serde(rename = "measures")]
    pub _measures: Vec<CatalogMeasure>,
    pub quantile_methods: Vec<QuantileMethod>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogSource {
    #[serde(rename = "registry")]
    pub _registry: String,
    #[serde(rename = "specification_version")]
    pub _specification_version: String,
    #[serde(rename = "http_span_status")]
    pub _http_span_status: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogSourceType {
    pub id: String,
    pub signal: String,
    pub semantic_type: String,
    pub classification: Predicate,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogField {
    pub id: String,
    #[serde(rename = "type")]
    pub _field_type: String,
    #[serde(default, rename = "identity_domain")]
    pub _identity_domain: Option<String>,
    #[serde(rename = "unit")]
    pub _unit: Option<String>,
    #[serde(rename = "missing")]
    pub _missing: String,
    #[serde(rename = "cardinality")]
    pub _cardinality: String,
    #[serde(rename = "sensitivity")]
    pub _sensitivity: String,
    #[serde(rename = "allowed_filters")]
    pub _allowed_filters: Vec<String>,
    #[serde(rename = "groupable")]
    pub _groupable: bool,
    #[serde(rename = "selectable")]
    pub _selectable: bool,
    #[serde(rename = "agent_scope")]
    pub _agent_scope: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogMeasure {
    #[serde(rename = "id")]
    pub _id: String,
    #[serde(rename = "operation")]
    pub _operation: String,
    #[serde(default, rename = "predicate")]
    pub _predicate: Option<Predicate>,
    #[serde(default, rename = "numerator")]
    pub _numerator: Option<String>,
    #[serde(default, rename = "denominator")]
    pub _denominator: Option<String>,
    #[serde(default, rename = "zero_denominator")]
    pub _zero_denominator: Option<String>,
    #[serde(rename = "result_type")]
    pub _result_type: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuantileMethod {
    pub id: String,
    pub definition: String,
    pub empty: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendProfile {
    pub profile_version: String,
    pub id: String,
    pub backend: Backend,
    pub catalog_id: String,
    pub source: String,
    pub mappings: Vec<PhysicalMapping>,
    pub capabilities: Vec<CapabilityResult>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Backend {
    pub kind: String,
    pub version: String,
    pub storage_schema: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicalMapping {
    pub semantic_field: String,
    pub physical_expression: String,
    pub classification: String,
    pub null_behavior: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityResult {
    pub id: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub requested: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub available: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effect: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    clippy::struct_field_names,
    reason = "policy_version is the versioned JSON contract field"
)]
pub struct Policy {
    pub policy_version: String,
    pub id: String,
    pub tenant_scope: TenantScope,
    pub read_only: bool,
    pub disclose_compiled_queries: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TenantScope {
    pub identity: String,
    pub field: String,
    pub operation: String,
    pub value: String,
}
