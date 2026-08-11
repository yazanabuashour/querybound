use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use tempfile::tempdir;

use crate::error::AppError;
use crate::explain::build_explain;
use crate::fixture::verify_fixture;
use crate::load::{load_catalog, load_policy, load_profile, load_request};
use crate::model::{BackendProfile, Catalog, Loaded, Measure, Policy, Request, RequestPredicate};
use crate::validate::validate;

type TestResult = Result<(), Box<dyn Error>>;
type BuildInputs = (
    Loaded<Request>,
    Loaded<Catalog>,
    Loaded<BackendProfile>,
    Loaded<Policy>,
);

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
fn explain_rejects_non_read_only_policy() -> TestResult {
    let (request, catalog, profile, mut policy) = load_build_inputs("clickhouse.json")?;
    policy.value.read_only = false;

    let Err(error) = build_explain(&request, &catalog, &profile, &policy) else {
        return Err(std::io::Error::other("write-capable policy must be rejected").into());
    };
    assert_eq!(error.code, "unsafe_policy");
    assert_eq!(error.path, "$.policy.read_only");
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
    assert!(matches!(
        error,
        AppError::Contract(contract)
            if contract.code == "invalid_json" && contract.message.contains("tenant.id")
    ));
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
    assert!(matches!(
        error,
        AppError::Contract(contract)
            if contract.message.contains("resource=requested result count")
                && contract.message.contains("configured_limit=18446744073709551615")
                && contract.message.contains("requested=18446744073709551616")
    ));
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

#[test]
fn frozen_fixture_manifest_verifies() -> TestResult {
    let root = repo_root();
    let receipt = verify_fixture(&root, &root.join("fixtures/v0/manifest.json"))?;
    let value = serde_json::to_value(receipt)?;

    assert_eq!(value["status"], "verified");
    assert!(value["files"].as_u64().is_some_and(|files| files > 0));
    assert!(
        value["digest"]
            .as_str()
            .is_some_and(|digest| digest.starts_with("sha256:"))
    );
    Ok(())
}

#[test]
fn fixture_manifest_rejects_parent_paths() -> TestResult {
    let directory = tempdir()?;
    let manifest_path = directory.path().join("manifest.json");
    let manifest = serde_json::json!({
        "manifest_version": "querybound-fixture-manifest/v0",
        "id": "path-test/v0",
        "frozen_at": "2026-07-30",
        "files": [{
            "path": "../outside",
            "sha256": "unused",
            "bytes": 0
        }],
        "measurements": {
            "test": {
                "records": 1,
                "eligible_baseline_spans": 1,
                "eligible_candidate_spans": 0,
                "excluded_spans": 0,
                "groups": 1
            }
        },
        "versions": {"fixture": "test"}
    });
    fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;

    let Err(error) = verify_fixture(directory.path(), &manifest_path) else {
        return Err(std::io::Error::other("fixture paths must stay under the root").into());
    };
    assert!(matches!(
        error,
        AppError::Contract(contract)
            if contract.code == "invalid_manifest" && contract.path == "../outside"
    ));
    Ok(())
}

fn load_build_inputs(profile_name: &str) -> Result<BuildInputs, AppError> {
    let root = repo_root();
    Ok((
        load_request(&root.join("examples/request.json"))?,
        load_catalog(&root.join("catalog/v0/catalog.json"))?,
        load_profile(&root.join("profiles/v0").join(profile_name))?,
        load_policy(&root.join("policies/development-tenant-a.json"))?,
    ))
}

fn load_v1_build_inputs(profile_name: &str) -> Result<BuildInputs, AppError> {
    let root = repo_root();
    Ok((
        load_request(&root.join("examples/request-v1.json"))?,
        load_catalog(&root.join("catalog/v1/catalog.json"))?,
        load_profile(&root.join("profiles/v1").join(profile_name))?,
        load_policy(&root.join("policies/development-tenant-a.json"))?,
    ))
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}
