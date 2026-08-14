#![expect(
    clippy::panic_in_result_fn,
    reason = "contract tests return Result for setup while assertions report boundary failures"
)]

use std::error::Error;

use querybound::{ExecutionConfig, JsonDocument, Planner};

const REQUEST: &[u8] = include_bytes!("../examples/request.json");
const CATALOG: &[u8] = include_bytes!("../catalog/v0/catalog.json");
const CLICKHOUSE_PROFILE: &[u8] = include_bytes!("../profiles/v0/clickhouse.json");
const POLICY: &str = include_str!("../policies/development-tenant-a.json");

#[test]
fn planner_rejects_catalog_profile_mismatch_before_request() -> Result<(), Box<dyn Error>> {
    let mismatched_profile = String::from_utf8(CLICKHOUSE_PROFILE.to_vec())?.replace(
        "\"catalog_id\": \"otel-http-server-spans/v0\"",
        "\"catalog_id\": \"different-catalog/v0\"",
    );
    let error = planner(&mismatched_profile, POLICY)
        .err()
        .ok_or("catalog/profile mismatch was accepted")?;

    assert_eq!(error.code(), "incompatible_config");
    assert_eq!(error.path(), Some("$.backend_profile.catalog_id"));
    Ok(())
}

#[test]
fn planner_rejects_write_capable_policy_before_request() -> Result<(), Box<dyn Error>> {
    let write_capable_policy = POLICY.replace("\"read_only\": true", "\"read_only\": false");
    let error = planner(CLICKHOUSE_PROFILE, &write_capable_policy)
        .err()
        .ok_or("write-capable policy was accepted")?;

    assert_eq!(error.code(), "unsafe_policy");
    assert_eq!(error.path(), Some("$.policy.read_only"));
    Ok(())
}

#[test]
fn request_contract_and_runtime_backend_mismatch_fail_closed() -> Result<(), Box<dyn Error>> {
    let planner = planner(CLICKHOUSE_PROFILE, POLICY)?;

    let unsupported = String::from_utf8(REQUEST.to_vec())?
        .replace("querybound-query/v0", "querybound-query/unsupported");
    let error = planner
        .prepare(JsonDocument::new(unsupported, "unsupported-request.json"))
        .err()
        .ok_or("unsupported request version was accepted")?;
    assert_eq!(error.code(), "unsupported_schema_version");
    assert_eq!(error.path(), Some("$.schema_version"));

    let mut unknown: serde_json::Value = serde_json::from_slice(REQUEST)?;
    unknown
        .as_object_mut()
        .ok_or("request fixture must be a JSON object")?
        .insert("tenant_id".to_owned(), serde_json::json!("agent-owned"));
    let error = planner
        .prepare(JsonDocument::new(
            serde_json::to_vec(&unknown)?,
            "unknown-field-request.json",
        ))
        .err()
        .ok_or("unknown request field was accepted")?;
    assert_eq!(error.code(), "invalid_json");
    assert_eq!(error.path(), Some("$"));

    let prepared = planner.prepare(JsonDocument::new(REQUEST, "examples/request.json"))?;
    let error = prepared
        .execute(ExecutionConfig::Axiom {
            endpoint: "not a URL and must not be inspected",
            organization_id: "synthetic-org",
            token: "synthetic-token",
        })
        .err()
        .ok_or("mismatched runtime backend was accepted")?;
    assert_eq!(error.code(), "unsupported_backend");
    assert_eq!(error.path(), Some("$.backend_profile.backend.kind"));
    Ok(())
}

fn planner(
    profile: impl AsRef<[u8]>,
    policy: impl AsRef<[u8]>,
) -> Result<Planner, querybound::QueryboundError> {
    Planner::new(
        JsonDocument::new(CATALOG, "catalog/v0/catalog.json"),
        JsonDocument::new(profile, "profiles/v0/clickhouse.json"),
        JsonDocument::new(policy, "policies/development-tenant-a.json"),
    )
}
