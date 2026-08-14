use std::path::Path;

use serde_json::json;

use super::{
    AXIOM_RESPONSE_BODY_LIMIT_BYTES, AggregateRow, AxiomResponse, AxiomStatus, ExampleRow,
    RouteBinding, axiom_body_read_error, compile_example_query, decode_tabular_rows,
    validate_axiom_endpoint, validate_axiom_status,
};
use crate::explain::build_explain;
use crate::load::{load_catalog, load_policy, load_profile, load_request};

#[test]
fn endpoint_rejects_credentials_paths_queries_and_remote_plaintext()
-> Result<(), crate::error::QueryboundError> {
    for endpoint in [
        "https://token@example.test",
        "https://example.test/path",
        "https://example.test?format=tabular",
        "http://example.test",
    ] {
        if validate_axiom_endpoint(endpoint).is_ok() {
            return Err(crate::error::QueryboundError::other(format!(
                "unsafe Axiom endpoint was accepted: {endpoint}"
            )));
        }
    }
    validate_axiom_endpoint("http://127.0.0.1:8080")?;
    validate_axiom_endpoint("https://api.axiom.co")?;
    Ok(())
}

#[test]
fn completion_rejects_partial_and_unknown_messages() -> Result<(), crate::error::QueryboundError> {
    let partial = status(true, Vec::new());
    if validate_axiom_status(&partial, "query", "sha256:test").is_ok() {
        return Err(crate::error::QueryboundError::other(
            "partial Axiom response was accepted",
        ));
    }
    let unknown = status(false, vec![json!({"code": "new_backend_warning"})]);
    if validate_axiom_status(&unknown, "query", "sha256:test").is_ok() {
        return Err(crate::error::QueryboundError::other(
            "unknown Axiom response message was accepted",
        ));
    }
    Ok(())
}

#[test]
fn completion_preserves_observed_range_alignment_message()
-> Result<(), crate::error::QueryboundError> {
    let message = json!({
        "priority": "warn",
        "count": 1,
        "code": "query_range_alignment",
        "msg": "Query range has been adjusted, to align to buckets"
    });
    let warnings =
        validate_axiom_status(&status(false, vec![message]), "aggregate", "sha256:test")?;
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("query_range_alignment"));
    Ok(())
}

#[test]
fn bound_route_is_escaped_without_apl_injection() -> Result<(), crate::error::QueryboundError> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let request = load_request(&root.join("examples/request.json"))?;
    let catalog = load_catalog(&root.join("catalog/v0/catalog.json"))?;
    let profile = load_profile(&root.join("profiles/v0/axiom.json"))?;
    let policy = load_policy(&root.join("policies/development-tenant-a.json"))?;
    let explain = build_explain(&request, &catalog, &profile, &policy)?;
    let query = compile_example_query(
        &explain.normalized_plan,
        &profile.value,
        "baseline",
        RouteBinding::Returned(Some("/quote\"\n| limit 1")),
    )?;

    assert!(
        query
            .apl
            .contains(r#"route_value:string = "/quote\"\n| limit 1""#)
    );
    assert!(!query.apl.contains("/quote\"\n| limit 1"));
    Ok(())
}

#[test]
fn fractional_example_duration_is_rejected() -> Result<(), crate::error::QueryboundError> {
    let response = json!({
        "format": "tabular",
        "status": {
            "elapsedTime": 1,
            "rowsExamined": 1,
            "rowsMatched": 1,
            "isPartial": false,
            "messages": []
        },
        "tables": [{
            "fields": [
                {"name": "example_duration_ns"},
                {"name": "trace_id"}
            ],
            "columns": [[1.5], ["trace"]]
        }]
    });
    let response: AxiomResponse = serde_json::from_value(response)
        .map_err(|error| crate::error::QueryboundError::other(error.to_string()))?;
    if decode_tabular_rows::<ExampleRow>(&response.tables, "query", "sha256:test", 2).is_ok() {
        return Err(crate::error::QueryboundError::other(
            "fractional example duration was accepted",
        ));
    }
    Ok(())
}

#[test]
fn fractional_aggregate_duration_is_rejected_after_compiler_normalization()
-> Result<(), crate::error::QueryboundError> {
    let response = json!({
        "format": "tabular",
        "status": {
            "elapsedTime": 1,
            "rowsExamined": 1,
            "rowsMatched": 1,
            "isPartial": false,
            "messages": []
        },
        "tables": [{
            "fields": [
                {"name": "http_route"},
                {"name": "baseline_request_count"},
                {"name": "baseline_error_count"},
                {"name": "baseline_error_rate"},
                {"name": "baseline_duration_p95_ns"},
                {"name": "candidate_request_count"},
                {"name": "candidate_error_count"},
                {"name": "candidate_error_rate"},
                {"name": "candidate_duration_p95_ns"}
            ],
            "columns": [
                [null], [1], [0], [0], [1_080_926.430_765_359_7],
                [0], [0], [null], [null]
            ]
        }]
    });
    let response: AxiomResponse = serde_json::from_value(response)
        .map_err(|error| crate::error::QueryboundError::other(error.to_string()))?;
    if decode_tabular_rows::<AggregateRow>(&response.tables, "query", "sha256:test", 2).is_ok() {
        return Err(crate::error::QueryboundError::other(
            "fractional aggregate duration was accepted",
        ));
    }
    Ok(())
}

#[test]
fn tabular_decoder_rejects_duplicate_fields_misaligned_columns_and_extra_rows()
-> Result<(), crate::error::QueryboundError> {
    let duplicate = json!([{
        "fields": [{"name": "trace_id"}, {"name": "trace_id"}],
        "columns": [["one"], ["two"]]
    }]);
    let tables: Vec<super::AxiomTable> = serde_json::from_value(duplicate)
        .map_err(|error| crate::error::QueryboundError::other(error.to_string()))?;
    if decode_tabular_rows::<ExampleRow>(&tables, "query", "sha256:test", 2).is_ok() {
        return Err(crate::error::QueryboundError::other(
            "duplicate Axiom fields were accepted",
        ));
    }

    let misaligned = json!([{
        "fields": [{"name": "example_duration_ns"}, {"name": "trace_id"}],
        "columns": [[1, 2], ["one"]]
    }]);
    let tables: Vec<super::AxiomTable> = serde_json::from_value(misaligned)
        .map_err(|error| crate::error::QueryboundError::other(error.to_string()))?;
    if decode_tabular_rows::<ExampleRow>(&tables, "query", "sha256:test", 2).is_ok() {
        return Err(crate::error::QueryboundError::other(
            "misaligned Axiom columns were accepted",
        ));
    }

    let extra = json!([{
        "fields": [{"name": "example_duration_ns"}, {"name": "trace_id"}],
        "columns": [[1, 2], ["one", "two"]]
    }]);
    let tables: Vec<super::AxiomTable> = serde_json::from_value(extra)
        .map_err(|error| crate::error::QueryboundError::other(error.to_string()))?;
    let Err(error) = decode_tabular_rows::<ExampleRow>(&tables, "query", "sha256:test", 1) else {
        return Err(crate::error::QueryboundError::other(
            "row limit accepted the response",
        ));
    };
    assert!(
        error
            .to_string()
            .contains("resource=Axiom decoded response rows")
    );
    assert!(error.to_string().contains("configured_limit=1"));
    assert!(error.to_string().contains("requested=2"));
    Ok(())
}

#[test]
fn response_limit_error_names_resource_limit_and_request() {
    let requested = AXIOM_RESPONSE_BODY_LIMIT_BYTES.saturating_add(1);
    let error = axiom_body_read_error(
        &ureq::Error::BodyExceedsLimit(requested),
        "aggregate",
        "sha256:test",
        requested,
    );
    assert_eq!(error.code(), "backend_response_limit");
    assert!(error.message().contains("resource=Axiom response body"));
    assert!(error.message().contains("configured_limit=1048576"));
    assert!(error.message().contains("requested=at_least_1048577"));
}

fn status(is_partial: bool, messages: Vec<serde_json::Value>) -> AxiomStatus {
    AxiomStatus {
        elapsed_time: 1,
        rows_examined: 1,
        rows_matched: 1,
        is_partial,
        messages,
    }
}
