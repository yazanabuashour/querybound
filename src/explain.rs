mod normalize;
mod schema;

use self::normalize::normalize;
use self::schema::expected_result_schema;
use crate::axiom;
use crate::error::ContractError;
use crate::model::{
    AXIOM_EXPLAIN_VERSION, BackendProfile, CapabilityResult, Catalog, DigestIdentity,
    EXPLAIN_VERSION, ExecutionDecision, Explain, ExplainPolicy, ExplainSemantics, Loaded,
    PhysicalMapping, Plan, Policy, Request,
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
