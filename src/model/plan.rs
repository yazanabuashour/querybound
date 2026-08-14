use serde::{Deserialize, Serialize};

use super::{
    DigestIdentity, ExampleSelection, ExecutionDecision, ExpectedResultSchema, ExplainPolicy,
    ExplainSemantics, Order, RequestedLimit,
};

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
