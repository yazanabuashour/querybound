use std::fs;

use tempfile::tempdir;

use super::{TestResult, load_build_inputs, load_v1_build_inputs, repo_root};
use crate::explain::build_explain;
use crate::load::load_request;
use crate::model::{Measure, RequestPredicate};
use crate::validate::validate;

#[test]
fn request_versions_reject_missing_or_cross_version_method_semantics() -> TestResult {
    let (mut v0_request, catalog, profile, policy) = load_build_inputs("clickhouse.json")?;
    v0_request.value.r#where = Some(RequestPredicate {
        http_request_method: "GET".to_owned(),
    });
    let Err(error) = build_explain(&v0_request, &catalog, &profile, &policy) else {
        return Err(std::io::Error::other("V0 request predicates must be rejected").into());
    };
    assert_eq!(error.code, "unsupported_field");
    assert_eq!(error.path, "$.where");

    let (mut v1_request, v1_catalog, v1_profile, policy) = load_v1_build_inputs("clickhouse.json")?;
    v1_request.value.r#where = None;
    let Err(error) = build_explain(&v1_request, &v1_catalog, &v1_profile, &policy) else {
        return Err(std::io::Error::other("V1 must require an HTTP method").into());
    };
    assert_eq!(error.code, "missing_field");
    assert_eq!(error.path, "$.where.http.request.method");

    let (v1_request, _, _, policy) = load_v1_build_inputs("clickhouse.json")?;
    let (_, v0_catalog, v0_profile, _) = load_build_inputs("clickhouse.json")?;
    let Err(error) = build_explain(&v1_request, &v0_catalog, &v0_profile, &policy) else {
        return Err(std::io::Error::other("cross-version catalog use must be rejected").into());
    };
    assert_eq!(error.code, "incompatible_config");
    assert_eq!(error.path, "$.catalog.catalog_version");
    Ok(())
}

#[test]
fn axiom_compilation_obeys_query_disclosure_policy() -> TestResult {
    let (request, catalog, profile, mut policy) = load_build_inputs("axiom.json")?;
    policy.value.disclose_compiled_queries = false;
    let explain = build_explain(&request, &catalog, &profile, &policy)?;
    let compilation = explain
        .axiom_compilation
        .ok_or_else(|| std::io::Error::other("Axiom compilation is required"))?;

    assert!(compilation.queries.iter().all(|query| {
        query.apl == "<redacted by policy>"
            && query.start_time == "<redacted by policy>"
            && query.end_time == "<redacted by policy>"
            && query.parameters.iter().all(|parameter| {
                parameter
                    .value
                    .as_ref()
                    .is_none_or(|value| value == "<redacted by policy>")
            })
    }));
    Ok(())
}

#[test]
fn axiom_compiler_escapes_bound_string_defaults() -> TestResult {
    let (mut request, catalog, profile, policy) = load_build_inputs("axiom.json")?;
    request.value.scope.service_name = "pay\"ments\n| limit 1".to_owned();
    let explain = build_explain(&request, &catalog, &profile, &policy)?;
    let compilation = explain
        .axiom_compilation
        .ok_or_else(|| std::io::Error::other("Axiom compilation is required"))?;
    let apl = &compilation.queries[0].apl;

    assert!(apl.contains(r#"service_name:string = "pay\"ments\n| limit 1""#));
    assert!(!apl.contains("pay\"ments\n| limit 1"));
    Ok(())
}

#[test]
fn axiom_compiler_reports_apl_probe_limit_overflow() -> TestResult {
    let (mut request, catalog, profile, policy) = load_build_inputs("axiom.json")?;
    request.value.limit = crate::model::RequestedLimit(u64::try_from(i64::MAX)?);
    let Err(error) = build_explain(&request, &catalog, &profile, &policy) else {
        return Err(std::io::Error::other("APL probe limit must be representable").into());
    };

    assert_eq!(error.code, "representational_limit");
    assert!(error.message.contains("resource=groups probe"));
    assert!(
        error
            .message
            .contains(&format!("configured_limit={}", i64::MAX))
    );
    assert!(error.message.contains("requested=9223372036854775808"));
    Ok(())
}

#[test]
fn degraded_clickhouse_plan_is_not_execution_eligible() -> TestResult {
    let (mut request, catalog, mut profile, policy) = load_build_inputs("clickhouse.json")?;
    request.value.allow_degraded = Some(true);
    let Some(capability) = profile.value.capabilities.first_mut() else {
        return Err(std::io::Error::other("ClickHouse capability is required").into());
    };
    capability.status = "degraded".to_owned();
    capability.requested = "exact behavior".to_owned();
    capability.available = "degraded behavior".to_owned();
    capability.effect = "result differs".to_owned();

    let explain = build_explain(&request, &catalog, &profile, &policy)?;
    assert!(explain.execution.implemented);
    assert!(!explain.execution.eligible);
    assert_eq!(
        explain.execution.reason,
        "the ClickHouse executor supports exact semantics only"
    );
    Ok(())
}

#[test]
fn explain_redacts_physical_mappings_when_policy_forbids_disclosure() -> TestResult {
    let (request, catalog, profile, mut policy) = load_build_inputs("clickhouse.json")?;
    policy.value.disclose_compiled_queries = false;
    let explain = build_explain(&request, &catalog, &profile, &policy)?;

    assert!(
        explain
            .semantics
            .mappings
            .iter()
            .all(|mapping| { mapping.physical_expression == "<redacted by policy>" })
    );
    Ok(())
}

#[test]
fn request_rejects_agent_tenant_scope() -> TestResult {
    let original = fs::read_to_string(repo_root().join("examples/request.json"))?;
    let changed = original.replacen(
        "\"service.name\": \"payments\",",
        "\"service.name\": \"payments\", \"tenant.id\": \"tenant-b\",",
        1,
    );
    let directory = tempdir()?;
    let path = directory.path().join("request.json");
    fs::write(&path, changed)?;

    let Err(error) = load_request(&path) else {
        return Err(std::io::Error::other("tenant.id must not be agent-controlled").into());
    };
    assert_eq!(error.code(), "invalid_json");
    assert!(error.message().contains("tenant.id"));
    Ok(())
}

#[test]
fn request_reports_representational_limit() -> TestResult {
    let original = fs::read_to_string(repo_root().join("examples/request.json"))?;
    let changed = original.replacen("\"limit\": 10", "\"limit\": 18446744073709551616", 1);
    let directory = tempdir()?;
    let path = directory.path().join("request.json");
    fs::write(&path, changed)?;

    let Err(error) = load_request(&path) else {
        return Err(std::io::Error::other("out-of-range limit must fail").into());
    };
    assert!(error.message().contains("resource=requested result count"));
    assert!(
        error
            .message()
            .contains("configured_limit=18446744073709551615")
    );
    assert!(error.message().contains("requested=18446744073709551616"));
    Ok(())
}

#[test]
fn validation_requires_exact_first_slice() -> TestResult {
    let (mut request, catalog, profile, policy) = load_build_inputs("clickhouse.json")?;
    if let Measure::Quantile(quantile) = &mut request.value.measures[3] {
        quantile.quantile = 0.99;
    }
    let Err(error) = validate(
        &request.value,
        &catalog.value,
        &profile.value,
        &policy.value,
    ) else {
        return Err(std::io::Error::other("only the frozen p95 request is supported").into());
    };
    assert_eq!(error.code, "unsupported_measures");

    let (mut request, catalog, profile, policy) = load_build_inputs("clickhouse.json")?;
    request.value.allow_degraded = None;
    let Err(error) = validate(
        &request.value,
        &catalog.value,
        &profile.value,
        &policy.value,
    ) else {
        return Err(std::io::Error::other("degradation permission must be explicit").into());
    };
    assert_eq!(error.code, "missing_field");
    Ok(())
}

#[test]
fn canonical_request_digest_ignores_whitespace() -> TestResult {
    let path = repo_root().join("examples/request.json");
    let original = load_request(&path)?;
    let data = fs::read_to_string(path)?;
    let directory = tempdir()?;
    let reformatted_path = directory.path().join("request.json");
    fs::write(&reformatted_path, format!("\n \t{data}\n"))?;
    let reformatted = load_request(&reformatted_path)?;

    assert_eq!(original.digest, reformatted.digest);
    Ok(())
}
