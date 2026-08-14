use std::time::Instant;

use super::client::AxiomClient;
use super::compiler::{RouteBinding, compile, compile_example_query};
use super::result::{
    AggregateRow, ExampleRow, decoded_response_limit, normalize_aggregate_order, result_row,
    scanned, trim_rows,
};
use super::{AxiomConfig, REDACTED};
use crate::error::{ContractError, QueryboundError};
use crate::load::sha256;
use crate::model::{
    AXIOM_RESULT_VERSION, AppliedLimit, AxiomCompiledQuery, BackendProfile, ExecutedQuery, Explain,
    Plan, QueryResult, ResultExecution, ResultRow, Scanned,
};

struct BackendOutput {
    rows: Vec<ResultRow>,
    receipts: Vec<ExecutedQuery>,
    warnings: Vec<String>,
    truncated: bool,
    scanned: Scanned,
}

pub fn execute(
    explain: Explain,
    profile: &BackendProfile,
    config: &AxiomConfig<'_>,
) -> Result<QueryResult, QueryboundError> {
    validate_execution(&explain, profile)?;
    let compiled_plan_digest = sha256(
        &serde_json::to_vec(&explain.normalized_plan).map_err(|error| {
            QueryboundError::other(format!("serialize normalized plan: {error}"))
        })?,
    );
    let aggregate_query = compile(&explain.normalized_plan, profile, true)?
        .queries
        .into_iter()
        .find(|query| query.id == "aggregate")
        .ok_or_else(|| {
            QueryboundError::other("Axiom compilation did not produce the required aggregate query")
        })?;
    let client = AxiomClient::new(config)?;
    let started = Instant::now();
    let mut output = run_queries(&explain.normalized_plan, profile, &aggregate_query, &client)?;
    if !explain.policy.compiled_query_disclosure {
        for receipt in &mut output.receipts {
            REDACTED.clone_into(&mut receipt.query);
        }
    }
    let backend = explain.semantics.backend.clone();
    Ok(QueryResult {
        schema_version: AXIOM_RESULT_VERSION,
        request: explain.request,
        semantics: explain.semantics,
        policy: explain.policy,
        schema: explain.expected_result_schema,
        rows: output.rows,
        execution: ResultExecution {
            backend,
            compiled_plan_digest,
            queries: output.receipts,
            partial: "false",
            truncated: output.truncated,
            sampling: "backend_not_reported",
            approximation: vec![
                "duration_p95: Axiom percentileif is estimated rather than exact_high and rounded to the nearest integer nanosecond".to_owned(),
            ],
            warnings: output.warnings,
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
    if explain.semantics.status == "unsupported" || !explain.execution.eligible {
        return Err(ContractError::new(
            "unsupported_execution",
            "$.semantics.status",
            format!(
                "Axiom execution requires eligible semantics with every degradation explicitly permitted; status={:?} eligible={}",
                explain.semantics.status, explain.execution.eligible
            ),
        ));
    }
    if profile.backend.kind != "axiom" {
        return Err(ContractError::new(
            "unsupported_backend",
            "$.backend_profile.backend.kind",
            format!("implemented=\"axiom\" requested={:?}", profile.backend.kind),
        ));
    }
    Ok(())
}

fn run_queries(
    plan: &Plan,
    profile: &BackendProfile,
    aggregate_query: &AxiomCompiledQuery,
    client: &AxiomClient<'_>,
) -> Result<BackendOutput, QueryboundError> {
    let aggregate_response_rows = decoded_response_limit(plan.limit, "groups")?;
    let aggregate =
        client.query::<AggregateRow>(aggregate_query, "aggregate", aggregate_response_rows)?;
    let mut aggregate_rows = normalize_aggregate_order(aggregate.rows)?;
    let groups_truncated = trim_rows(&mut aggregate_rows, plan.limit, "groups")?;
    let mut receipts = vec![aggregate.receipt];
    let mut warnings = aggregate.warnings;
    let mut examples_truncated = false;
    let mut rows = Vec::with_capacity(aggregate_rows.len());

    for (group_index, aggregate) in aggregate_rows.into_iter().enumerate() {
        let baseline = if aggregate.baseline_error_count == 0 {
            ExampleOutcome::default()
        } else {
            execute_examples(
                client,
                plan,
                profile,
                "baseline",
                aggregate.http_route.as_deref(),
                group_index,
            )?
        };
        let candidate = if aggregate.candidate_error_count == 0 {
            ExampleOutcome::default()
        } else {
            execute_examples(
                client,
                plan,
                profile,
                "candidate",
                aggregate.http_route.as_deref(),
                group_index,
            )?
        };
        examples_truncated |= baseline.truncated || candidate.truncated;
        let row = result_row(aggregate, baseline.trace_ids, candidate.trace_ids);
        receipts.extend([baseline.receipt, candidate.receipt].into_iter().flatten());
        warnings.extend(baseline.warnings);
        warnings.extend(candidate.warnings);
        rows.push(row);
    }

    let scanned = scanned(&receipts)?;
    Ok(BackendOutput {
        rows,
        receipts,
        warnings,
        truncated: groups_truncated || examples_truncated,
        scanned,
    })
}

#[derive(Default)]
struct ExampleOutcome {
    trace_ids: Vec<String>,
    receipt: Option<ExecutedQuery>,
    warnings: Vec<String>,
    truncated: bool,
}

fn execute_examples(
    client: &AxiomClient<'_>,
    plan: &Plan,
    profile: &BackendProfile,
    window_id: &'static str,
    route: Option<&str>,
    group_index: usize,
) -> Result<ExampleOutcome, QueryboundError> {
    let query = compile_example_query(plan, profile, window_id, RouteBinding::Returned(route))?;
    let receipt_id = format!("{}[{group_index}]", query.id);
    let response_rows =
        decoded_response_limit(plan.examples.per_group, "examples per window and group")?;
    let mut outcome = client.query::<ExampleRow>(&query, &receipt_id, response_rows)?;
    outcome.rows.sort_by(|left, right| {
        right
            .example_duration_ns
            .cmp(&left.example_duration_ns)
            .then_with(|| left.trace_id.cmp(&right.trace_id))
    });
    let truncated = trim_rows(
        &mut outcome.rows,
        plan.examples.per_group,
        "examples per window and group",
    )?;
    Ok(ExampleOutcome {
        trace_ids: outcome
            .rows
            .into_iter()
            .map(|example| example.trace_id)
            .collect(),
        receipt: Some(outcome.receipt),
        warnings: outcome.warnings,
        truncated,
    })
}
