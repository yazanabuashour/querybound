use serde::Serialize;

use super::{Backend, CapabilityResult, PhysicalMapping, RequestedLimit};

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
