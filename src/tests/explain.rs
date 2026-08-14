use super::{TestResult, load_build_inputs, load_v1_build_inputs};
use crate::explain::build_explain;

#[test]
fn clickhouse_explain_is_exact_and_injects_policy() -> TestResult {
    let (request, catalog, profile, policy) = load_build_inputs("clickhouse.json")?;
    let explain = build_explain(&request, &catalog, &profile, &policy)?;

    assert_eq!(explain.schema_version, "querybound-explain/v0");
    assert_eq!(explain.semantics.status, "exact");
    assert_eq!(explain.semantics.backend.kind, "clickhouse");
    assert_eq!(explain.semantics.backend.version, "26.7");
    assert!(explain.semantics.differences.is_empty());
    assert!(explain.execution.eligible);
    assert!(explain.execution.implemented);

    let policy_predicate = explain.normalized_plan.predicates.last();
    assert!(policy_predicate.is_some_and(|predicate| {
        predicate.origin == "policy"
            && predicate.field == "tenant.id"
            && predicate.value == "tenant-a"
    }));
    assert!(explain.request.digest.starts_with("sha256:"));
    assert!(explain.semantics.catalog.digest.starts_with("sha256:"));
    assert!(explain.policy.digest.starts_with("sha256:"));
    assert_eq!(
        explain.normalized_plan.measures[3]
            .quantile_method
            .as_deref(),
        Some("exact_high")
    );
    assert!(
        explain
            .expected_result_schema
            .fields
            .iter()
            .any(|field| field.name == "failed_trace_examples.candidate")
    );
    Ok(())
}

#[test]
fn axiom_explain_compiles_operator_queries_and_names_degradation() -> TestResult {
    let (request, catalog, profile, policy) = load_build_inputs("axiom.json")?;
    let explain = build_explain(&request, &catalog, &profile, &policy)?;

    assert_eq!(explain.schema_version, "querybound-explain/v2");
    assert_eq!(explain.semantics.status, "degraded");
    assert_eq!(explain.semantics.backend.kind, "axiom");
    assert_eq!(explain.semantics.differences.len(), 1);
    assert_eq!(
        explain.semantics.differences[0].id,
        "exact_duration_quantile"
    );
    assert!(explain.execution.implemented);
    assert!(!explain.execution.eligible);

    let compilation = explain
        .axiom_compilation
        .ok_or_else(|| std::io::Error::other("Axiom compilation is required"))?;
    assert_eq!(compilation.mode, "direct");
    assert_eq!(compilation.queries.len(), 3);
    assert_eq!(
        compilation.completion.partial,
        "unknown_until_backend_response"
    );
    assert_eq!(compilation.completion.sampling, "backend_not_reported");

    let aggregate = &compilation.queries[0];
    assert!(
        aggregate
            .apl
            .contains("tolong(round(percentileif((duration) / 1ns, 95")
    );
    assert!(
        aggregate
            .apl
            .contains("by http_route=(['attributes.http.route'])")
    );
    assert!(
        aggregate
            .apl
            .contains("(_time) >= datetime(2026-07-01T00:00:00Z)")
    );
    assert!(
        aggregate
            .apl
            .contains("(_time) < datetime(2026-07-01T01:00:00Z)")
    );
    assert!(aggregate.apl.contains("limit 11"));
    assert!(aggregate.apl.contains("service_name:string = \"payments\""));
    assert!(aggregate.apl.contains("tenant_id:string = \"tenant-a\""));
    assert!(aggregate.parameters.iter().any(|parameter| {
        parameter.name == "tenant_id"
            && parameter.source == "policy"
            && parameter.value == Some(serde_json::Value::String("tenant-a".to_owned()))
    }));

    let examples = &compilation.queries[1];
    assert!(examples.apl.contains("isnull(http_route)"));
    assert!(
        examples
            .apl
            .contains("example_duration_ns=((duration) / 1ns)")
    );
    assert!(
        examples
            .apl
            .contains("sort by example_duration_ns desc, trace_id asc")
    );
    assert!(examples.apl.contains("limit 3"));
    assert!(examples.parameters.iter().any(|parameter| {
        parameter.name == "route_value"
            && parameter.source == "operator_returned_group"
            && parameter.value.is_none()
    }));
    Ok(())
}

#[test]
fn axiom_degraded_opt_in_is_eligible_and_implemented() -> TestResult {
    let (mut request, catalog, profile, policy) = load_build_inputs("axiom.json")?;
    request.value.allow_degraded = Some(true);
    let explain = build_explain(&request, &catalog, &profile, &policy)?;

    assert!(explain.execution.eligible);
    assert_eq!(
        explain.execution.reason,
        "eligible after explicit degradation permission; backend execution is implemented"
    );
    Ok(())
}

#[test]
fn method_scoped_v1_normalizes_and_compiles_every_axiom_query() -> TestResult {
    let (mut request, catalog, profile, policy) = load_v1_build_inputs("axiom.json")?;
    request.value.allow_degraded = Some(true);
    let explain = build_explain(&request, &catalog, &profile, &policy)?;

    assert_eq!(explain.normalized_plan.plan_version, "querybound-plan/v1");
    assert!(explain.normalized_plan.predicates.iter().any(|predicate| {
        predicate.field == "http.request.method"
            && predicate.operation == "eq"
            && predicate.value == "GET"
            && predicate.origin == "request"
    }));
    assert!(explain.semantics.mappings.iter().any(|mapping| {
        mapping.semantic_field == "http.request.method"
            && mapping.physical_expression == "['attributes.http.request.method']"
    }));
    let compilation = explain
        .axiom_compilation
        .ok_or_else(|| std::io::Error::other("Axiom compilation is required"))?;
    assert!(compilation.queries.iter().all(|query| {
        query.apl.contains("http_method:string = \"GET\"")
            && query
                .apl
                .contains("(['attributes.http.request.method']) == http_method")
            && query.parameters.iter().any(|parameter| {
                parameter.name == "http_method"
                    && parameter.source == "request"
                    && parameter.value == Some(serde_json::Value::String("GET".to_owned()))
            })
    }));
    Ok(())
}
