use std::net::TcpListener;
use std::path::Path;
use std::thread;
use std::time::Duration;

use super::{
    CLICKHOUSE_RESPONSE_BODY_LIMIT_BYTES, ClickHouseClient, ClickHouseConfig, CompiledQuery,
    clickhouse_body_read_error, clickhouse_string_array, clickhouse_transport_error, compile,
    decode_json_each_row, validate_endpoint,
};
use crate::error::AppError;
use crate::explain::build_explain;
use crate::load::{load_catalog, load_policy, load_profile, load_request};

#[test]
fn string_array_escapes_clickhouse_literals() {
    assert_eq!(
        clickhouse_string_array(&["/checkout", "/quote'\\path"]),
        "['/checkout','/quote\\'\\\\path']"
    );
}

#[test]
fn endpoint_rejects_url_credentials_and_query_parameters() {
    assert!(validate_endpoint("http://default:secret@example.test:8123").is_err());
    assert!(validate_endpoint("http://example.test:8123/?password=secret").is_err());
    assert!(validate_endpoint("http://example.test:8123").is_err());
    assert!(validate_endpoint("https://example.test:8443").is_ok());
    assert!(validate_endpoint("http://127.0.0.1:8123").is_ok());
}

#[test]
fn response_body_limit_names_resource_limit_and_request() -> Result<(), crate::error::AppError> {
    let requested = CLICKHOUSE_RESPONSE_BODY_LIMIT_BYTES.saturating_add(1);
    let error = clickhouse_body_read_error(
        &ureq::Error::BodyExceedsLimit(requested),
        "aggregate",
        "sha256:test",
        requested,
    );
    let AppError::Contract(error) = error else {
        return Err(crate::error::AppError::other(
            "response limit must be a contract error",
        ));
    };
    assert!(error.message.contains("resource=ClickHouse response body"));
    assert!(error.message.contains("configured_limit=1048576"));
    assert!(error.message.contains("requested=at_least_1048577"));
    Ok(())
}

#[test]
fn decoded_row_limit_names_resource_limit_and_request() -> Result<(), crate::error::AppError> {
    let bytes = b"{\"row\":1}\n{\"row\":2}\n";
    let Err(error) =
        decode_json_each_row::<serde_json::Value>(bytes, "aggregate", "sha256:test", 1)
    else {
        return Err(crate::error::AppError::other(
            "the second row must trip the one-row response limit",
        ));
    };
    let AppError::Contract(error) = error else {
        return Err(crate::error::AppError::other(
            "row limit must be a contract error",
        ));
    };
    assert!(
        error
            .message
            .contains("resource=ClickHouse decoded response rows")
    );
    assert!(error.message.contains("configured_limit=1"));
    assert!(error.message.contains("requested=at_least_2"));
    Ok(())
}

#[test]
fn timeout_names_resource_limit_and_request() -> Result<(), crate::error::AppError> {
    let error = clickhouse_transport_error(
        &ureq::Error::Timeout(ureq::Timeout::Global),
        "aggregate",
        "sha256:test",
    );
    let AppError::Contract(error) = error else {
        return Err(crate::error::AppError::other(
            "timeout must be a contract error",
        ));
    };
    assert!(error.message.contains("resource=ClickHouse request"));
    assert!(error.message.contains("configured_limit_seconds=60"));
    assert!(error.message.contains("requested=at_least_60"));
    Ok(())
}

#[test]
fn stalled_backend_hits_the_configured_client_timeout() -> Result<(), crate::error::AppError> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| AppError::other(format!("bind test server: {error}")))?;
    let address = listener
        .local_addr()
        .map_err(|error| AppError::other(format!("read test server address: {error}")))?;
    thread::spawn(move || {
        if let Ok((_stream, _)) = listener.accept() {
            thread::sleep(Duration::from_secs(1));
        }
    });
    let endpoint = format!("http://{address}");
    let config = ClickHouseConfig {
        endpoint: &endpoint,
        user: "readonly",
        password: "test-only",
    };
    let client = ClickHouseClient::new_with_timeout(&config, Duration::from_millis(20))?;
    let query = CompiledQuery {
        id: "aggregate",
        sql: "SELECT 1 FORMAT JSONEachRow".to_owned(),
        parameters: Vec::new(),
    };
    let Err(error) = client.query::<serde_json::Value>(&query, 1) else {
        return Err(crate::error::AppError::other(
            "stalled backend must time out",
        ));
    };
    let AppError::Contract(error) = error else {
        return Err(crate::error::AppError::other(
            "timeout must be a contract error",
        ));
    };
    assert_eq!(error.code, "backend_timeout");
    assert!(error.message.contains("resource=ClickHouse request"));
    Ok(())
}

#[test]
fn compiler_binds_policy_tenant_and_backend_timestamps() -> Result<(), crate::error::AppError> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let request = load_request(&root.join("examples/request.json"))?;
    let catalog = load_catalog(&root.join("catalog/v0/catalog.json"))?;
    let profile = load_profile(&root.join("profiles/v0/clickhouse.json"))?;
    let policy = load_policy(&root.join("policies/development-tenant-a.json"))?;
    let explain = build_explain(&request, &catalog, &profile, &policy)?;
    let compiled = compile(&explain.normalized_plan, &profile.value)?;

    assert!(
        compiled
            .aggregate
            .parameters
            .iter()
            .any(|parameter| parameter.name == "tenant_id" && parameter.value == "tenant-a")
    );
    assert!(compiled.aggregate.parameters.iter().any(|parameter| {
        parameter.name == "baseline_start" && parameter.value == "2026-07-01 00:00:00"
    }));
    Ok(())
}

#[test]
fn method_scoped_compiler_binds_filter_in_aggregate_and_examples()
-> Result<(), crate::error::AppError> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let request = load_request(&root.join("examples/request-v1.json"))?;
    let catalog = load_catalog(&root.join("catalog/v1/catalog.json"))?;
    let profile = load_profile(&root.join("profiles/v1/clickhouse.json"))?;
    let policy = load_policy(&root.join("policies/development-tenant-a.json"))?;
    let explain = build_explain(&request, &catalog, &profile, &policy)?;
    let compiled = compile(&explain.normalized_plan, &profile.value)?;

    assert!(
        compiled
            .aggregate
            .parameters
            .iter()
            .any(|parameter| { parameter.name == "http_method" && parameter.value == "GET" })
    );
    assert!(
        compiled
            .aggregate
            .sql
            .contains("(SpanAttributes['http.request.method'])")
    );
    assert_eq!(
        compiled
            .examples
            .sql
            .matches("(SpanAttributes['http.request.method'])")
            .count(),
        2
    );
    Ok(())
}

#[test]
fn compiler_reports_probe_limit_overflow() -> Result<(), crate::error::AppError> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut request = load_request(&root.join("examples/request.json"))?;
    request.value.limit = crate::model::RequestedLimit(u64::MAX);
    let catalog = load_catalog(&root.join("catalog/v0/catalog.json"))?;
    let profile = load_profile(&root.join("profiles/v0/clickhouse.json"))?;
    let policy = load_policy(&root.join("policies/development-tenant-a.json"))?;
    let explain = build_explain(&request, &catalog, &profile, &policy)?;
    let Err(error) = compile(&explain.normalized_plan, &profile.value) else {
        return Err(crate::error::AppError::other(
            "probe limit must be representable",
        ));
    };

    assert_eq!(error.code, "representational_limit");
    assert!(error.message.contains("resource=groups probe"));
    assert!(
        error
            .message
            .contains(&format!("configured_limit={}", u64::MAX))
    );
    assert!(error.message.contains("requested=18446744073709551616"));
    Ok(())
}
