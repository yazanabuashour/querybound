use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

use crate::error::{AppError, ContractError};
use crate::load::sha256;
use crate::model::{
    AXIOM_RESULT_VERSION, AppliedLimit, AxiomCompiledQuery, BackendProfile, ExecutedQuery, Explain,
    FailedTraceExamples, Plan, QueryResult, RequestedLimit, ResultExecution, ResultRow, Scanned,
    WindowResult,
};

const REDACTED: &str = "<redacted by policy>";
// Owner-private controlled-backend receipts support these public tripwires.
const AXIOM_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const AXIOM_RESPONSE_BODY_LIMIT_BYTES: u64 = 1_048_576;

mod compiler;

pub use self::compiler::compile;
use self::compiler::{RouteBinding, compile_example_query};

pub struct AxiomConfig<'a> {
    pub endpoint: &'a str,
    pub org_id: &'a str,
    pub token: &'a str,
}

#[derive(Debug, Deserialize)]
struct AggregateRow {
    http_route: Option<String>,
    baseline_request_count: u64,
    baseline_error_count: u64,
    baseline_error_rate: Option<Number>,
    baseline_duration_p95_ns: Option<u64>,
    candidate_request_count: u64,
    candidate_error_count: u64,
    candidate_error_rate: Option<Number>,
    candidate_duration_p95_ns: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct ExampleRow {
    example_duration_ns: u64,
    trace_id: String,
}

#[derive(Debug, Deserialize)]
struct AxiomResponse {
    format: String,
    status: AxiomStatus,
    tables: Vec<AxiomTable>,
}

#[derive(Debug, Deserialize)]
struct AxiomTable {
    fields: Vec<AxiomField>,
    columns: Vec<Vec<Value>>,
}

#[derive(Debug, Deserialize)]
struct AxiomField {
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AxiomStatus {
    elapsed_time: u128,
    rows_examined: u128,
    rows_matched: u128,
    is_partial: bool,
    #[serde(default)]
    messages: Vec<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AxiomRequest<'a> {
    apl: &'a str,
    start_time: &'a str,
    end_time: &'a str,
}

struct AxiomOutcome<T> {
    rows: Vec<T>,
    receipt: ExecutedQuery,
    warnings: Vec<String>,
}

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
) -> Result<QueryResult, AppError> {
    validate_execution(&explain, profile)?;
    let compiled_plan_digest = sha256(
        &serde_json::to_vec(&explain.normalized_plan)
            .map_err(|error| AppError::other(format!("serialize normalized plan: {error}")))?,
    );
    let aggregate_query = compile(&explain.normalized_plan, profile, true)?
        .queries
        .into_iter()
        .find(|query| query.id == "aggregate")
        .ok_or_else(|| {
            AppError::other("Axiom compilation did not produce the required aggregate query")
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
) -> Result<BackendOutput, AppError> {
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

fn result_row(
    aggregate: AggregateRow,
    baseline_trace_ids: Vec<String>,
    candidate_trace_ids: Vec<String>,
) -> ResultRow {
    ResultRow {
        route: aggregate.http_route,
        baseline: WindowResult {
            request_count: aggregate.baseline_request_count,
            error_count: aggregate.baseline_error_count,
            error_rate: aggregate.baseline_error_rate,
            duration_p95_ns: aggregate.baseline_duration_p95_ns,
        },
        candidate: WindowResult {
            request_count: aggregate.candidate_request_count,
            error_count: aggregate.candidate_error_count,
            error_rate: aggregate.candidate_error_rate,
            duration_p95_ns: aggregate.candidate_duration_p95_ns,
        },
        failed_trace_examples: FailedTraceExamples {
            baseline: baseline_trace_ids,
            candidate: candidate_trace_ids,
        },
    }
}

fn execute_examples(
    client: &AxiomClient<'_>,
    plan: &Plan,
    profile: &BackendProfile,
    window_id: &'static str,
    route: Option<&str>,
    group_index: usize,
) -> Result<ExampleOutcome, AppError> {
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

fn normalize_aggregate_order(rows: Vec<AggregateRow>) -> Result<Vec<AggregateRow>, AppError> {
    let mut rows = rows
        .into_iter()
        .map(|row| {
            normalized_rate(row.baseline_error_rate.as_ref(), "baseline_error_rate")?;
            let candidate =
                normalized_rate(row.candidate_error_rate.as_ref(), "candidate_error_rate")?;
            Ok((candidate, row))
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    rows.sort_by(|left, right| {
        compare_optional_rate(left.0, right.0)
            .then_with(|| left.1.http_route.cmp(&right.1.http_route))
    });
    Ok(rows.into_iter().map(|(_, row)| row).collect())
}

fn normalized_rate(rate: Option<&Number>, field: &str) -> Result<Option<f64>, AppError> {
    let Some(rate) = rate else {
        return Ok(None);
    };
    let rate = rate.as_f64().ok_or_else(|| {
        AppError::other(format!(
            "decode Axiom aggregate field={field}: finite ratio required"
        ))
    })?;
    if !(0.0..=1.0).contains(&rate) {
        return Err(AppError::other(format!(
            "decode Axiom aggregate field={field}: ratio in [0,1] required"
        )));
    }
    Ok(Some(rate))
}

fn compare_optional_rate(left: Option<f64>, right: Option<f64>) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => right.partial_cmp(&left).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

struct AxiomClient<'a> {
    agent: ureq::Agent,
    endpoint: String,
    config: &'a AxiomConfig<'a>,
}

impl<'a> AxiomClient<'a> {
    fn new(config: &'a AxiomConfig<'a>) -> Result<Self, ContractError> {
        validate_axiom_config(config)?;
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(AXIOM_REQUEST_TIMEOUT))
            .max_redirects(0)
            .proxy(None)
            .build()
            .into();
        Ok(Self {
            agent,
            endpoint: format!("{}/v1/datasets/_apl", config.endpoint.trim_end_matches('/')),
            config,
        })
    }

    fn query<T: DeserializeOwned>(
        &self,
        query: &AxiomCompiledQuery,
        receipt_id: &str,
        response_row_limit: u64,
    ) -> Result<AxiomOutcome<T>, AppError> {
        let digest = axiom_query_digest(query)?;
        let body = serde_json::to_vec(&AxiomRequest {
            apl: &query.apl,
            start_time: &query.start_time,
            end_time: &query.end_time,
        })
        .map_err(|error| {
            AppError::other(format!(
                "encode Axiom request query_id={receipt_id}: {error}"
            ))
        })?;
        let started = Instant::now();
        let mut response = self
            .agent
            .post(&self.endpoint)
            .header("Authorization", &format!("Bearer {}", self.config.token))
            .header("X-AXIOM-ORG-ID", self.config.org_id)
            .header("Content-Type", "application/json")
            .query("format", "tabular")
            .send(&body)
            .map_err(|error| {
                if matches!(&error, ureq::Error::Timeout(_)) {
                    return ContractError::new(
                        "backend_timeout",
                        "$.backend",
                        format!(
                            "resource=Axiom request configured_limit_seconds={} requested=at_least_{} query_id={receipt_id} digest={digest}",
                            AXIOM_REQUEST_TIMEOUT.as_secs(),
                            AXIOM_REQUEST_TIMEOUT.as_secs()
                        ),
                    )
                    .into();
                }
                AppError::other(format!(
                    "Axiom transport failed for query_id={receipt_id} digest={digest}: {error}"
                ))
            })?;
        let status = response.status();
        if !status.is_success() {
            return Err(ContractError::new(
                "backend_error",
                "$.backend",
                format!(
                    "query_id={receipt_id} digest={digest} http_status={}",
                    status.as_u16()
                ),
            )
            .into());
        }
        let reader_limit = AXIOM_RESPONSE_BODY_LIMIT_BYTES.saturating_add(1);
        let bytes = response
            .body_mut()
            .with_config()
            .limit(reader_limit)
            .read_to_vec()
            .map_err(|error| axiom_body_read_error(error, receipt_id, &digest, reader_limit))?;
        let response_bytes = u64::try_from(bytes.len()).map_err(|error| {
            AppError::other(format!(
                "measure Axiom response for query_id={receipt_id} digest={digest}: {error}"
            ))
        })?;
        if response_bytes > AXIOM_RESPONSE_BODY_LIMIT_BYTES {
            return Err(axiom_response_limit_error(
                receipt_id,
                &digest,
                response_bytes,
            ));
        }
        let response: AxiomResponse = serde_json::from_slice(&bytes).map_err(|error| {
            AppError::other(format!(
                "decode Axiom tabular response for query_id={receipt_id} digest={digest}: {error}"
            ))
        })?;
        if response.format != "tabular" {
            return Err(AppError::other(format!(
                "decode Axiom tabular response for query_id={receipt_id} digest={digest}: expected format=\"tabular\" received={:?}",
                response.format
            )));
        }
        let warnings = validate_axiom_status(&response.status, receipt_id, &digest)?;
        let rows = decode_tabular_rows(&response.tables, receipt_id, &digest, response_row_limit)?;
        Ok(AxiomOutcome {
            rows,
            receipt: ExecutedQuery {
                id: receipt_id.to_owned(),
                digest,
                query: query.apl.clone(),
                backend_query_id: None,
                elapsed_ns: started.elapsed().as_nanos(),
                read_rows: Some(response.status.rows_examined),
                read_bytes: None,
                matched_rows: Some(response.status.rows_matched),
                backend_elapsed: Some(response.status.elapsed_time),
                backend_elapsed_unit: Some("unavailable"),
            },
            warnings,
        })
    }
}

fn decode_tabular_rows<T: DeserializeOwned>(
    tables: &[AxiomTable],
    query_id: &str,
    digest: &str,
    response_row_limit: u64,
) -> Result<Vec<T>, AppError> {
    let [table] = tables else {
        return Err(AppError::other(format!(
            "decode Axiom tabular response for query_id={query_id} digest={digest}: exactly one table required, received={}",
            tables.len()
        )));
    };
    if table.fields.len() != table.columns.len() {
        return Err(AppError::other(format!(
            "decode Axiom tabular response for query_id={query_id} digest={digest}: fields={} columns={}",
            table.fields.len(),
            table.columns.len()
        )));
    }
    let mut field_names = BTreeSet::new();
    for field in &table.fields {
        if !field_names.insert(field.name.as_str()) {
            return Err(AppError::other(format!(
                "decode Axiom tabular response for query_id={query_id} digest={digest}: duplicate field name {:?}",
                field.name
            )));
        }
    }
    let row_count = table.columns.first().map_or(0, Vec::len);
    if table.columns.iter().any(|column| column.len() != row_count) {
        return Err(AppError::other(format!(
            "decode Axiom tabular response for query_id={query_id} digest={digest}: columns have different row counts"
        )));
    }
    let requested = u64::try_from(row_count).map_err(|error| {
        AppError::other(format!(
            "measure Axiom response rows for query_id={query_id} digest={digest}: {error}"
        ))
    })?;
    if requested > response_row_limit {
        return Err(ContractError::new(
            "backend_response_limit",
            "$.backend.response",
            format!(
                "resource=Axiom decoded response rows configured_limit={response_row_limit} requested={requested} query_id={query_id} digest={digest}"
            ),
        )
        .into());
    }

    (0..row_count)
        .map(|row_index| {
            let mut row = serde_json::Map::with_capacity(table.fields.len());
            for (field, column) in table.fields.iter().zip(&table.columns) {
                let value = column.get(row_index).ok_or_else(|| {
                    AppError::other(format!(
                        "decode Axiom tabular response for query_id={query_id} digest={digest}: field={:?} row={} missing",
                        field.name, row_index
                    ))
                })?;
                row.insert(field.name.clone(), value.clone());
            }
            serde_json::from_value(Value::Object(row)).map_err(|error| {
                AppError::other(format!(
                    "decode Axiom tabular row for query_id={query_id} digest={digest} row={row_index}: {error}"
                ))
            })
        })
        .collect()
}

fn axiom_body_read_error(
    error: ureq::Error,
    query_id: &str,
    digest: &str,
    requested_at_least: u64,
) -> AppError {
    match error {
        ureq::Error::BodyExceedsLimit(_) => {
            axiom_response_limit_error(query_id, digest, requested_at_least)
        }
        ureq::Error::Timeout(_) => ContractError::new(
            "backend_timeout",
            "$.backend",
            format!(
                "resource=Axiom response configured_limit_seconds={} requested=at_least_{} query_id={query_id} digest={digest}",
                AXIOM_REQUEST_TIMEOUT.as_secs(),
                AXIOM_REQUEST_TIMEOUT.as_secs()
            ),
        )
        .into(),
        error => AppError::other(format!(
            "read Axiom response for query_id={query_id} digest={digest}: {error}"
        )),
    }
}

fn axiom_response_limit_error(query_id: &str, digest: &str, requested: u64) -> AppError {
    ContractError::new(
        "backend_response_limit",
        "$.backend.response",
        format!(
            "resource=Axiom response body configured_limit={AXIOM_RESPONSE_BODY_LIMIT_BYTES} requested=at_least_{requested} query_id={query_id} digest={digest}"
        ),
    )
    .into()
}

fn validate_axiom_status(
    status: &AxiomStatus,
    query_id: &str,
    digest: &str,
) -> Result<Vec<String>, AppError> {
    if status.is_partial {
        return Err(ContractError::new(
            "incomplete_backend_response",
            "$.backend.status.isPartial",
            format!("query_id={query_id} digest={digest} isPartial=true"),
        )
        .into());
    }
    status
        .messages
        .iter()
        .map(|message| {
            let code = message.get("code").and_then(Value::as_str);
            if code != Some("query_range_alignment") {
                return Err(ContractError::new(
                    "incomplete_backend_response",
                    "$.backend.status.messages",
                    format!(
                        "query_id={query_id} digest={digest} limiting_or_unknown_message_code={code:?}"
                    ),
                )
                .into());
            }
            serde_json::to_string(message)
                .map(|message| format!("query_id={query_id} backend_message={message}"))
                .map_err(|error| {
                    AppError::other(format!(
                        "encode Axiom message for query_id={query_id} digest={digest}: {error}"
                    ))
                })
        })
        .collect()
}

fn validate_axiom_config(config: &AxiomConfig<'_>) -> Result<(), ContractError> {
    validate_axiom_endpoint(config.endpoint)?;
    for (path, name, value) in [
        ("$.backend.axiom_org_id", "organization ID", config.org_id),
        ("$.backend.axiom_token", "token", config.token),
    ] {
        if value.trim().is_empty() {
            return Err(ContractError::new(
                "invalid_backend_config",
                path,
                format!("non-empty Axiom {name} required"),
            ));
        }
        if value.contains(['\r', '\n']) {
            return Err(ContractError::new(
                "unsafe_backend_config",
                path,
                format!("Axiom {name} must not contain line breaks"),
            ));
        }
    }
    Ok(())
}

fn validate_axiom_endpoint(endpoint: &str) -> Result<(), ContractError> {
    let uri = endpoint.parse::<ureq::http::Uri>().map_err(|error| {
        ContractError::new(
            "invalid_backend_config",
            "$.backend.axiom_url",
            format!("absolute HTTP(S) base URL required: {error}"),
        )
    })?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) || uri.authority().is_none() {
        return Err(ContractError::new(
            "invalid_backend_config",
            "$.backend.axiom_url",
            "absolute HTTP(S) base URL required",
        ));
    }
    if uri
        .authority()
        .is_some_and(|authority| authority.as_str().contains('@'))
    {
        return Err(ContractError::new(
            "unsafe_backend_config",
            "$.backend.axiom_url",
            "URL user information is forbidden; supply credentials through trusted runtime configuration",
        ));
    }
    if uri
        .path_and_query()
        .is_some_and(|value| value.query().is_some() || !matches!(value.path(), "" | "/"))
    {
        return Err(ContractError::new(
            "invalid_backend_config",
            "$.backend.axiom_url",
            "base URL paths and query parameters are forbidden",
        ));
    }
    if uri.scheme_str() == Some("http") {
        let is_loopback = uri.host().is_some_and(|host| {
            host.trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|address| address.is_loopback())
        });
        if !is_loopback {
            return Err(ContractError::new(
                "unsafe_backend_config",
                "$.backend.axiom_url",
                "unencrypted HTTP is allowed only for a literal loopback address; use HTTPS for remote backends",
            ));
        }
    }
    Ok(())
}

fn axiom_query_digest(query: &AxiomCompiledQuery) -> Result<String, AppError> {
    serde_json::to_vec(query)
        .map(|value| sha256(&value))
        .map_err(|error| AppError::other(format!("digest Axiom query {}: {error}", query.id)))
}

fn trim_rows<T>(
    rows: &mut Vec<T>,
    requested: RequestedLimit,
    resource: &str,
) -> Result<bool, AppError> {
    if u128::try_from(rows.len()).map_err(|error| {
        AppError::other(format!("measure resource={resource} result rows: {error}"))
    })? <= u128::from(requested.0)
    {
        return Ok(false);
    }
    let requested = usize::try_from(requested.0).map_err(|error| {
        AppError::other(format!(
            "resource={resource} configured_limit={} requested={}: {error}",
            usize::MAX,
            requested.0
        ))
    })?;
    rows.truncate(requested);
    Ok(true)
}

fn scanned(receipts: &[ExecutedQuery]) -> Result<Scanned, AppError> {
    let mut rows = 0_u128;
    for receipt in receipts {
        let Some(read_rows) = receipt.read_rows else {
            return Ok(Scanned {
                rows: None,
                bytes: None,
            });
        };
        rows = rows.checked_add(read_rows).ok_or_else(|| {
            AppError::other(format!(
                "resource=scanned rows configured_limit={} requested={rows}+{read_rows}",
                u128::MAX
            ))
        })?;
    }
    Ok(Scanned {
        rows: Some(rows),
        bytes: None,
    })
}

fn decoded_response_limit(requested: RequestedLimit, resource: &str) -> Result<u64, ContractError> {
    requested.0.checked_add(1).ok_or_else(|| {
        ContractError::new(
            "representational_limit",
            "$.normalized_plan",
            format!(
                "resource={resource} decoded response probe configured_limit={} requested={}",
                u64::MAX,
                u128::from(requested.0).saturating_add(1)
            ),
        )
    })
}

#[cfg(test)]
#[path = "axiom/tests.rs"]
mod tests;
