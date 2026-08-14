use std::time::Instant;

use super::ClickHouseConfig;
use super::client::ClickHouseClient;
use super::compiler::{
    CompiledClickHouse, compile, example_response_row_limit, parameter, probe_limit,
};
use super::result::{AggregateRow, ExampleRow, merge_rows, scanned, trim_rows};
use crate::error::{ContractError, QueryboundError};
use crate::load::sha256;
use crate::model::{
    AppliedLimit, BackendProfile, ExecutedQuery, Explain, Plan, QueryResult, RESULT_VERSION,
    ResultExecution, ResultRow, Scanned,
};

struct BackendOutput {
    rows: Vec<ResultRow>,
    receipts: Vec<ExecutedQuery>,
    truncated: bool,
    scanned: Scanned,
}

pub fn execute(
    explain: Explain,
    profile: &BackendProfile,
    config: &ClickHouseConfig<'_>,
) -> Result<QueryResult, QueryboundError> {
    validate_execution(&explain, profile)?;
    let compiled_plan_digest = sha256(
        &serde_json::to_vec(&explain.normalized_plan).map_err(|error| {
            QueryboundError::other(format!("serialize normalized plan: {error}"))
        })?,
    );
    let compiled = compile(&explain.normalized_plan, profile)?;
    let client = ClickHouseClient::new(config)?;
    let started = Instant::now();
    let mut output = run_queries(&explain.normalized_plan, compiled, &client)?;
    if !explain.policy.compiled_query_disclosure {
        for receipt in &mut output.receipts {
            "<redacted by policy>".clone_into(&mut receipt.query);
        }
    }
    let backend = explain.semantics.backend.clone();
    Ok(QueryResult {
        schema_version: RESULT_VERSION,
        request: explain.request,
        semantics: explain.semantics,
        policy: explain.policy,
        schema: explain.expected_result_schema,
        rows: output.rows,
        execution: ResultExecution {
            backend,
            compiled_plan_digest,
            queries: output.receipts,
            partial: "unknown",
            truncated: output.truncated,
            sampling: "backend_not_reported",
            approximation: Vec::new(),
            warnings: Vec::new(),
            limits: vec![
                AppliedLimit {
                    resource: "groups",
                    requested: explain.normalized_plan.limit,
                },
                AppliedLimit {
                    resource: "examples per window and group",
                    requested: explain.normalized_plan.examples.per_group,
                },
            ],
            elapsed_ns: started.elapsed().as_nanos(),
            scanned: output.scanned,
        },
    })
}

fn validate_execution(explain: &Explain, profile: &BackendProfile) -> Result<(), ContractError> {
    if explain.semantics.status != "exact" || !explain.execution.eligible {
        return Err(ContractError::new(
            "unsupported_execution",
            "$.semantics.status",
            format!(
                "ClickHouse execution requires exact eligible semantics; status={:?} eligible={}",
                explain.semantics.status, explain.execution.eligible
            ),
        ));
    }
    if profile.backend.kind != "clickhouse" {
        return Err(ContractError::new(
            "unsupported_backend",
            "$.backend_profile.backend.kind",
            format!(
                "implemented=\"clickhouse\" requested={:?}",
                profile.backend.kind
            ),
        ));
    }
    Ok(())
}

fn run_queries(
    plan: &Plan,
    compiled: CompiledClickHouse,
    client: &ClickHouseClient<'_>,
) -> Result<BackendOutput, QueryboundError> {
    let aggregate_response_rows = probe_limit(plan.limit, "groups")?;
    let mut aggregate =
        client.query::<AggregateRow>(&compiled.aggregate, aggregate_response_rows)?;
    let groups_truncated = trim_rows(&mut aggregate.rows, plan.limit, "groups")?;
    let (example_rows, receipts) = if aggregate.rows.is_empty() {
        (Vec::new(), vec![aggregate.receipt])
    } else {
        let mut examples_query = compiled.examples;
        let routes = aggregate
            .rows
            .iter()
            .filter_map(|row| row.route.as_deref())
            .collect::<Vec<_>>();
        examples_query.parameters.extend([
            parameter("selected_routes", clickhouse_string_array(&routes)),
            parameter(
                "include_missing_route",
                aggregate
                    .rows
                    .iter()
                    .any(|row| row.route.is_none())
                    .to_string(),
            ),
        ]);
        let example_response_rows =
            example_response_row_limit(aggregate.rows.len(), plan.examples.per_group)?;
        let examples = client.query::<ExampleRow>(&examples_query, example_response_rows)?;
        (examples.rows, vec![aggregate.receipt, examples.receipt])
    };

    let (rows, examples_truncated) =
        merge_rows(aggregate.rows, example_rows, plan.examples.per_group)?;
    let scanned = scanned(&receipts)?;
    Ok(BackendOutput {
        rows,
        receipts,
        truncated: groups_truncated || examples_truncated,
        scanned,
    })
}

pub(super) fn clickhouse_string_array(values: &[&str]) -> String {
    let encoded = values
        .iter()
        .map(|value| format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'")))
        .collect::<Vec<_>>()
        .join(",");
    format!("[{encoded}]")
}
