use chrono::{DateTime, SecondsFormat, Utc};

use crate::axiom;
use crate::error::ContractError;
use crate::model::{
    AXIOM_EXPLAIN_VERSION, BackendProfile, CapabilityResult, Catalog, DigestIdentity,
    EXPLAIN_VERSION, ExecutionDecision, ExpectedResultSchema, Explain, ExplainPolicy,
    ExplainSemantics, Grouping, Loaded, PLAN_V1_VERSION, PLAN_VERSION, PhysicalMapping, Plan,
    PlanExamples, PlanMeasure, PlanWindow, Policy, Predicate, QUERY_V1_VERSION, Request,
    ResultField,
};
use crate::validate::{REQUIRED_CAPABILITIES, validate};

pub fn build_explain(
    request: &Loaded<Request>,
    catalog: &Loaded<Catalog>,
    profile: &Loaded<BackendProfile>,
    policy: &Loaded<Policy>,
) -> Result<Explain, ContractError> {
    validate(
        &request.value,
        &catalog.value,
        &profile.value,
        &policy.value,
    )?;
    let plan = normalize(&request.value, &catalog.value, &policy.value);
    let (status, differences) = analyze(&profile.value);
    let (implemented, eligible, reason) = execution_decision(
        status,
        request.value.allow_degraded == Some(true),
        &profile.value.backend.kind,
    );
    let axiom_compilation = if profile.value.backend.kind == "axiom" {
        Some(axiom::compile(
            &plan,
            &profile.value,
            policy.value.disclose_compiled_queries,
        )?)
    } else {
        None
    };
    Ok(Explain {
        schema_version: if axiom_compilation.is_some() {
            AXIOM_EXPLAIN_VERSION
        } else {
            EXPLAIN_VERSION
        },
        request: DigestIdentity {
            id: None,
            digest: request.digest.clone(),
        },
        semantics: ExplainSemantics {
            status,
            catalog: DigestIdentity {
                id: Some(catalog.value.id.clone()),
                digest: catalog.digest.clone(),
            },
            backend_profile: DigestIdentity {
                id: Some(profile.value.id.clone()),
                digest: profile.digest.clone(),
            },
            backend: profile.value.backend.clone(),
            mappings: required_mappings(
                &profile.value,
                &plan,
                policy.value.disclose_compiled_queries,
            ),
            differences,
        },
        policy: ExplainPolicy {
            identity: policy.value.id.clone(),
            tenant_scope: policy.value.tenant_scope.identity.clone(),
            digest: policy.digest.clone(),
            read_only: policy.value.read_only,
            compiled_query_disclosure: policy.value.disclose_compiled_queries,
        },
        normalized_plan: plan,
        axiom_compilation,
        expected_result_schema: expected_result_schema(),
        execution: ExecutionDecision {
            implemented,
            eligible,
            reason,
        },
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "the normalized plan is one explicit, field-for-field contract projection"
)]
fn normalize(request: &Request, catalog: &Catalog, policy: &Policy) -> Plan {
    let mut predicates = vec![
        Predicate {
            field: catalog.source_type.classification.field.clone(),
            operation: catalog.source_type.classification.operation.clone(),
            value: catalog.source_type.classification.value.clone(),
            origin: "semantic_catalog".to_owned(),
        },
        Predicate {
            field: "service.name".to_owned(),
            operation: "eq".to_owned(),
            value: request.scope.service_name.clone(),
            origin: "request".to_owned(),
        },
        Predicate {
            field: "deployment.environment.name".to_owned(),
            operation: "eq".to_owned(),
            value: request.scope.environment.clone(),
            origin: "request".to_owned(),
        },
    ];
    if let Some(predicate) = &request.r#where {
        predicates.push(Predicate {
            field: "http.request.method".to_owned(),
            operation: "eq".to_owned(),
            value: predicate.http_request_method.clone(),
            origin: "request".to_owned(),
        });
    }
    predicates.push(Predicate {
        field: policy.tenant_scope.field.clone(),
        operation: policy.tenant_scope.operation.clone(),
        value: policy.tenant_scope.value.clone(),
        origin: "policy".to_owned(),
    });
    Plan {
        plan_version: if request.schema_version == QUERY_V1_VERSION {
            PLAN_V1_VERSION
        } else {
            PLAN_VERSION
        },
        source_type: catalog.source_type.id.clone(),
        windows: vec![
            PlanWindow {
                id: "baseline",
                start: normalize_time(&request.compare.baseline.start),
                end: normalize_time(&request.compare.baseline.end),
            },
            PlanWindow {
                id: "candidate",
                start: normalize_time(&request.compare.candidate.start),
                end: normalize_time(&request.compare.candidate.end),
            },
        ],
        predicates,
        grouping: vec![Grouping {
            field: "http.route",
            missing: "null",
        }],
        measures: vec![
            PlanMeasure {
                id: "request_count",
                operation: "count",
                field: None,
                quantile: None,
                quantile_method: None,
                predicate: None,
                numerator: None,
                denominator: None,
                zero_denominator: None,
                result_type: "count",
                unit: None,
            },
            PlanMeasure {
                id: "error_count",
                operation: "count_where",
                field: None,
                quantile: None,
                quantile_method: None,
                predicate: Some(Predicate {
                    field: "span.status".to_owned(),
                    operation: "eq".to_owned(),
                    value: "error".to_owned(),
                    origin: String::new(),
                }),
                numerator: None,
                denominator: None,
                zero_denominator: None,
                result_type: "count",
                unit: None,
            },
            PlanMeasure {
                id: "error_rate",
                operation: "divide",
                field: None,
                quantile: None,
                quantile_method: None,
                predicate: None,
                numerator: Some("error_count"),
                denominator: Some("request_count"),
                zero_denominator: Some("null"),
                result_type: "ratio",
                unit: None,
            },
            PlanMeasure {
                id: "duration_p95",
                operation: "quantile",
                field: Some("span.duration"),
                quantile: Some(0.95),
                quantile_method: catalog
                    .quantile_methods
                    .first()
                    .map(|method| method.id.clone()),
                predicate: None,
                numerator: None,
                denominator: None,
                zero_denominator: None,
                result_type: "duration",
                unit: Some("ns"),
            },
        ],
        examples: PlanExamples {
            relation: "trace",
            predicate: Predicate {
                field: "span.status".to_owned(),
                operation: "eq".to_owned(),
                value: "error".to_owned(),
                origin: String::new(),
            },
            selection: request.examples.selection.clone(),
            per_group: request.examples.per_group,
        },
        order_by: request.order_by.clone(),
        limit: request.limit,
        required_capabilities: REQUIRED_CAPABILITIES.to_vec(),
    }
}

fn normalize_time(value: &str) -> String {
    DateTime::parse_from_rfc3339(value).map_or_else(
        |_| value.to_owned(),
        |timestamp| {
            timestamp
                .with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::AutoSi, true)
        },
    )
}

fn analyze(profile: &BackendProfile) -> (&'static str, Vec<CapabilityResult>) {
    let mut status = "exact";
    let mut differences = Vec::new();
    for id in REQUIRED_CAPABILITIES {
        if let Some(capability) = profile
            .capabilities
            .iter()
            .find(|capability| capability.id == id)
        {
            match capability.status.as_str() {
                "unsupported" => status = "unsupported",
                "degraded" if status == "exact" => status = "degraded",
                _ => {}
            }
            if capability.status != "exact" {
                differences.push(capability.clone());
            }
        }
    }
    (status, differences)
}

fn required_mappings(
    profile: &BackendProfile,
    plan: &Plan,
    disclose: bool,
) -> Vec<PhysicalMapping> {
    let mut required = vec![
        "span.timestamp",
        "span.kind",
        "service.name",
        "deployment.environment.name",
        "tenant.id",
        "http.route",
        "span.status",
        "span.duration",
        "trace.id",
    ];
    if plan
        .predicates
        .iter()
        .any(|predicate| predicate.field == "http.request.method")
    {
        required.insert(5, "http.request.method");
    }
    required
        .iter()
        .filter_map(|id| {
            profile
                .mappings
                .iter()
                .find(|mapping| mapping.semantic_field == *id)
                .cloned()
        })
        .map(|mut mapping| {
            if !disclose {
                mapping.physical_expression = String::from("<redacted by policy>");
            }
            mapping
        })
        .collect()
}

fn execution_decision(
    status: &str,
    allow_degraded: bool,
    backend_kind: &str,
) -> (bool, bool, &'static str) {
    let implemented = matches!(backend_kind, "clickhouse" | "axiom");
    let (eligible, reason) = match (status, allow_degraded, backend_kind) {
        ("unsupported", _, _) => (
            false,
            "required semantics are unsupported by this backend profile",
        ),
        ("degraded", false, _) => (false, "degraded execution was not permitted by the request"),
        ("degraded", true, "axiom") => (
            true,
            "eligible after explicit degradation permission; backend execution is implemented",
        ),
        ("degraded", true, "clickhouse") => (
            false,
            "the ClickHouse executor supports exact semantics only",
        ),
        ("degraded", true, _) => (
            true,
            "eligible after explicit degradation permission; backend execution is not implemented",
        ),
        (_, _, "clickhouse" | "axiom") => (
            true,
            "semantically eligible; backend execution is implemented",
        ),
        _ => (
            true,
            "semantically eligible; backend execution is not implemented",
        ),
    };
    (implemented, eligible, reason)
}

fn expected_result_schema() -> ExpectedResultSchema {
    let mut fields = vec![ResultField {
        name: "http.route".to_owned(),
        field_type: "string",
        nullable: true,
        unit: None,
    }];
    for window in ["baseline", "candidate"] {
        fields.extend([
            result_field(format!("{window}.request_count"), "count", false, None),
            result_field(format!("{window}.error_count"), "count", false, None),
            result_field(format!("{window}.error_rate"), "ratio", true, None),
            result_field(
                format!("{window}.duration_p95_ns"),
                "duration",
                true,
                Some("ns"),
            ),
        ]);
    }
    fields.extend([
        result_field(
            "failed_trace_examples.baseline".to_owned(),
            "list<trace_reference>",
            false,
            None,
        ),
        result_field(
            "failed_trace_examples.candidate".to_owned(),
            "list<trace_reference>",
            false,
            None,
        ),
    ]);
    ExpectedResultSchema {
        fields,
        notes: vec![
            "windows are half-open: start is inclusive and end is exclusive",
            "the request.count value for the null http.route group is the missing-route count",
            "error rate is null when request count is zero",
        ],
    }
}

const fn result_field(
    name: String,
    field_type: &'static str,
    nullable: bool,
    unit: Option<&'static str>,
) -> ResultField {
    ResultField {
        name,
        field_type,
        nullable,
        unit,
    }
}
