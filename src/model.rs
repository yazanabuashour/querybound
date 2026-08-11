use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

pub const QUERY_VERSION: &str = "querybound-query/v0";
pub const QUERY_V1_VERSION: &str = "querybound-query/v1";
pub const PLAN_VERSION: &str = "querybound-plan/v0";
pub const PLAN_V1_VERSION: &str = "querybound-plan/v1";
pub const EXPLAIN_VERSION: &str = "querybound-explain/v0";
pub const AXIOM_EXPLAIN_VERSION: &str = "querybound-explain/v2";
pub const RESULT_VERSION: &str = "querybound-result/v0";
pub const AXIOM_RESULT_VERSION: &str = "querybound-result/v1";
pub const CATALOG_VERSION: &str = "querybound-catalog/v0";
pub const CATALOG_V1_VERSION: &str = "querybound-catalog/v1";
pub const PROFILE_VERSION: &str = "querybound-backend-profile/v0";
pub const POLICY_VERSION: &str = "querybound-policy/v0";
pub const MANIFEST_VERSION: &str = "querybound-fixture-manifest/v0";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub schema_version: String,
    pub from: Source,
    pub scope: Scope,
    #[serde(default)]
    pub r#where: Option<RequestPredicate>,
    pub compare: Comparison,
    pub group_by: Vec<String>,
    pub measures: Vec<Measure>,
    pub examples: Examples,
    pub order_by: Vec<Order>,
    pub limit: RequestedLimit,
    pub allow_degraded: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestPredicate {
    #[serde(rename = "http.request.method")]
    pub http_request_method: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub signal: String,
    pub semantic_type: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    #[serde(rename = "service.name")]
    pub service_name: String,
    #[serde(rename = "deployment.environment.name")]
    pub environment: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    pub baseline: TimeWindow,
    pub candidate: TimeWindow,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeWindow {
    pub start: String,
    pub end: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct RequestedLimit(pub u64);

impl<'de> Deserialize<'de> for RequestedLimit {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let number = serde_json::Number::deserialize(deserializer)?;
        let requested = number.to_string();
        requested.parse::<u64>().map(Self).map_err(|_| {
            serde::de::Error::custom(format_args!(
                "resource=requested result count configured_limit={} requested={requested}: positive base-10 integer required",
                u64::MAX
            ))
        })
    }
}

#[derive(Debug)]
pub enum Measure {
    Id(String),
    Quantile(QuantileMeasure),
}

impl<'de> Deserialize<'de> for Measure {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        match value {
            serde_json::Value::String(id) => Ok(Self::Id(id)),
            value => serde_json::from_value(value)
                .map(Self::Quantile)
                .map_err(serde::de::Error::custom),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuantileMeasure {
    pub operation: String,
    pub field: String,
    pub quantile: f64,
    #[serde(rename = "as")]
    pub alias: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Examples {
    pub relation: String,
    pub r#where: ExamplePredicate,
    pub selection: Vec<ExampleSelection>,
    pub per_group: RequestedLimit,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExamplePredicate {
    #[serde(rename = "request.outcome")]
    pub outcome: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExampleSelection {
    pub field: String,
    pub direction: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    pub field: String,
    pub direction: String,
}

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

#[derive(Debug, Serialize)]
#[expect(
    clippy::struct_field_names,
    reason = "plan_version is the versioned JSON contract field"
)]
pub struct Plan {
    pub plan_version: &'static str,
    pub source_type: String,
    pub windows: Vec<PlanWindow>,
    pub predicates: Vec<Predicate>,
    pub grouping: Vec<Grouping>,
    pub measures: Vec<PlanMeasure>,
    pub examples: PlanExamples,
    pub order_by: Vec<Order>,
    pub limit: RequestedLimit,
    pub required_capabilities: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct PlanWindow {
    pub id: &'static str,
    pub start: String,
    pub end: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Predicate {
    pub field: String,
    pub operation: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub origin: String,
}

#[derive(Debug, Serialize)]
pub struct Grouping {
    pub field: &'static str,
    pub missing: &'static str,
}

#[derive(Debug, Serialize)]
pub struct PlanMeasure {
    pub id: &'static str,
    pub operation: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantile: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantile_method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub predicate: Option<Predicate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub numerator: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub denominator: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zero_denominator: Option<&'static str>,
    pub result_type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct PlanExamples {
    pub relation: &'static str,
    pub predicate: Predicate,
    pub selection: Vec<ExampleSelection>,
    pub per_group: RequestedLimit,
}

#[derive(Debug, Serialize)]
pub struct Explain {
    pub schema_version: &'static str,
    pub request: DigestIdentity,
    pub semantics: ExplainSemantics,
    pub policy: ExplainPolicy,
    pub normalized_plan: Plan,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub axiom_compilation: Option<AxiomCompilation>,
    pub expected_result_schema: ExpectedResultSchema,
    pub execution: ExecutionDecision,
}

#[derive(Debug, Serialize)]
pub struct AxiomCompilation {
    pub mode: &'static str,
    pub queries: Vec<AxiomCompiledQuery>,
    pub completion: AxiomCompletion,
    pub notes: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct AxiomCompiledQuery {
    pub id: &'static str,
    pub apl: String,
    pub start_time: String,
    pub end_time: String,
    pub parameters: Vec<AxiomParameter>,
    pub run: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct AxiomParameter {
    pub name: &'static str,
    #[serde(rename = "type")]
    pub parameter_type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    pub source: &'static str,
}

#[derive(Debug, Serialize)]
pub struct AxiomCompletion {
    pub partial: &'static str,
    pub sampling: &'static str,
    pub required_receipts: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct QueryResult {
    pub schema_version: &'static str,
    pub request: DigestIdentity,
    pub semantics: ExplainSemantics,
    pub policy: ExplainPolicy,
    pub schema: ExpectedResultSchema,
    pub rows: Vec<ResultRow>,
    pub execution: ResultExecution,
}

#[derive(Debug, Serialize)]
pub struct ResultRow {
    #[serde(rename = "http.route")]
    pub route: Option<String>,
    pub baseline: WindowResult,
    pub candidate: WindowResult,
    pub failed_trace_examples: FailedTraceExamples,
}

#[derive(Debug, Serialize)]
pub struct WindowResult {
    pub request_count: u64,
    pub error_count: u64,
    pub error_rate: Option<serde_json::Number>,
    pub duration_p95_ns: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct FailedTraceExamples {
    pub baseline: Vec<String>,
    pub candidate: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct ResultExecution {
    pub backend: Backend,
    pub compiled_plan_digest: String,
    pub queries: Vec<ExecutedQuery>,
    pub partial: &'static str,
    pub truncated: bool,
    pub sampling: &'static str,
    pub approximation: Vec<String>,
    pub warnings: Vec<String>,
    pub limits: Vec<AppliedLimit>,
    pub elapsed_ns: u128,
    pub scanned: Scanned,
}

#[derive(Debug, Serialize)]
pub struct ExecutedQuery {
    pub id: String,
    pub digest: String,
    pub query: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_query_id: Option<String>,
    pub elapsed_ns: u128,
    pub read_rows: Option<u128>,
    pub read_bytes: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_rows: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_elapsed: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_elapsed_unit: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct AppliedLimit {
    pub resource: &'static str,
    pub requested: RequestedLimit,
}

#[derive(Debug, Serialize)]
pub struct Scanned {
    pub rows: Option<u128>,
    pub bytes: Option<u128>,
}

#[derive(Debug, Serialize)]
pub struct DigestIdentity {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub digest: String,
}

#[derive(Debug, Serialize)]
pub struct ExplainSemantics {
    pub status: &'static str,
    pub catalog: DigestIdentity,
    pub backend_profile: DigestIdentity,
    pub backend: Backend,
    pub mappings: Vec<PhysicalMapping>,
    pub differences: Vec<CapabilityResult>,
}

#[derive(Debug, Serialize)]
pub struct ExplainPolicy {
    pub identity: String,
    pub tenant_scope: String,
    pub digest: String,
    pub read_only: bool,
    pub compiled_query_disclosure: bool,
}

#[derive(Debug, Serialize)]
pub struct ExpectedResultSchema {
    pub fields: Vec<ResultField>,
    pub notes: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct ResultField {
    pub name: String,
    #[serde(rename = "type")]
    pub field_type: &'static str,
    pub nullable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct ExecutionDecision {
    pub implemented: bool,
    pub eligible: bool,
    pub reason: &'static str,
}

#[derive(Debug)]
pub struct Loaded<T> {
    pub value: T,
    pub digest: String,
}

impl fmt::Display for RequestedLimit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}
