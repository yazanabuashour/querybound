use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::DeserializeOwned;

use self::compiler::{
    CompiledClickHouse, CompiledQuery, compile, example_response_row_limit, parameter, probe_limit,
};

use crate::error::{AppError, ContractError};
use crate::load::sha256;
use crate::model::{
    AppliedLimit, BackendProfile, ExecutedQuery, Explain, FailedTraceExamples, Plan, QueryResult,
    RESULT_VERSION, RequestedLimit, ResultExecution, ResultRow, Scanned, WindowResult,
};

// Synthetic development receipt: the two-query fixture completed in 64,290,468 ns.
const CLICKHOUSE_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
// The controlled fixture response is measured by scripts/clickhouse-integration.sh.
const CLICKHOUSE_RESPONSE_BODY_LIMIT_BYTES: u64 = 1_048_576;

mod compiler;

pub struct ClickHouseConfig<'a> {
    pub endpoint: &'a str,
    pub user: &'a str,
    pub password: &'a str,
}

#[derive(Debug)]
struct QueryOutcome<T> {
    rows: Vec<T>,
    receipt: ExecutedQuery,
}

#[derive(Debug, Deserialize)]
struct AggregateRow {
    route: Option<String>,
    baseline_request_count: u64,
    baseline_error_count: u64,
    baseline_error_rate: Option<serde_json::Number>,
    baseline_duration_p95_ns: Option<u64>,
    candidate_request_count: u64,
    candidate_error_count: u64,
    candidate_error_rate: Option<serde_json::Number>,
    candidate_duration_p95_ns: Option<u64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "lowercase")]
enum ExampleWindow {
    Baseline,
    Candidate,
}

#[derive(Debug, Deserialize)]
struct ExampleRow {
    window_id: ExampleWindow,
    route: Option<String>,
    #[serde(rename = "TraceId")]
    trace_id: String,
}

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
) -> Result<QueryResult, AppError> {
    validate_execution(&explain, profile)?;
    let compiled_plan_digest = sha256(
        &serde_json::to_vec(&explain.normalized_plan)
            .map_err(|error| AppError::other(format!("serialize normalized plan: {error}")))?,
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
) -> Result<BackendOutput, AppError> {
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

fn clickhouse_string_array(values: &[&str]) -> String {
    let encoded = values
        .iter()
        .map(|value| format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'")))
        .collect::<Vec<_>>()
        .join(",");
    format!("[{encoded}]")
}

struct ClickHouseClient<'a> {
    agent: ureq::Agent,
    config: &'a ClickHouseConfig<'a>,
}

impl<'a> ClickHouseClient<'a> {
    fn new(config: &'a ClickHouseConfig<'a>) -> Result<Self, ContractError> {
        Self::new_with_timeout(config, CLICKHOUSE_REQUEST_TIMEOUT)
    }

    fn new_with_timeout(
        config: &'a ClickHouseConfig<'a>,
        timeout: Duration,
    ) -> Result<Self, ContractError> {
        validate_endpoint(config.endpoint)?;
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .max_redirects(0)
            .proxy(None)
            .build()
            .into();
        Ok(Self { agent, config })
    }

    fn query<T: DeserializeOwned>(
        &self,
        query: &CompiledQuery,
        response_row_limit: u64,
    ) -> Result<QueryOutcome<T>, AppError> {
        let digest = query_digest(query)?;
        let started = Instant::now();
        let mut request = self
            .agent
            .post(self.config.endpoint)
            .header("Content-Type", "text/plain; charset=utf-8")
            .header("X-ClickHouse-User", self.config.user)
            .header("X-ClickHouse-Key", self.config.password)
            .query("readonly", "2")
            .query("output_format_json_quote_64bit_integers", "0");
        for parameter in &query.parameters {
            request = request.query(format!("param_{}", parameter.name), &parameter.value);
        }
        let mut response = request
            .send(&query.sql)
            .map_err(|error| clickhouse_transport_error(&error, query.id, &digest))?;
        let status = response.status();
        let backend_query_id = response_header(&response, "x-clickhouse-query-id");
        let exception_code = response_header(&response, "x-clickhouse-exception-code");
        if !status.is_success() {
            return Err(ContractError::new(
                "backend_error",
                "$.backend",
                format!(
                    "query_id={} digest={digest} http_status={} backend_query_id={backend_query_id:?} exception_code={exception_code:?}",
                    query.id,
                    status.as_u16()
                ),
            )
            .into());
        }
        let (read_rows, read_bytes) = parse_summary(
            response_header(&response, "x-clickhouse-summary").as_deref(),
            query.id,
        )?;
        let reader_limit = CLICKHOUSE_RESPONSE_BODY_LIMIT_BYTES.saturating_add(1);
        let bytes = response
            .body_mut()
            .with_config()
            .limit(reader_limit)
            .read_to_vec()
            .map_err(|error| clickhouse_body_read_error(&error, query.id, &digest, reader_limit))?;
        let response_bytes = u64::try_from(bytes.len()).map_err(|error| {
            AppError::other(format!(
                "measure ClickHouse response for query_id={} digest={digest}: {error}",
                query.id
            ))
        })?;
        if response_bytes > CLICKHOUSE_RESPONSE_BODY_LIMIT_BYTES {
            return Err(clickhouse_response_limit_error(
                query.id,
                &digest,
                response_bytes,
            ));
        }
        let rows = decode_json_each_row(&bytes, query.id, &digest, response_row_limit)?;
        Ok(QueryOutcome {
            rows,
            receipt: ExecutedQuery {
                id: query.id.to_owned(),
                digest,
                query: query.sql.clone(),
                backend_query_id,
                elapsed_ns: started.elapsed().as_nanos(),
                read_rows,
                read_bytes,
                matched_rows: None,
                backend_elapsed: None,
                backend_elapsed_unit: None,
            },
        })
    }
}

fn clickhouse_transport_error(error: &ureq::Error, query_id: &str, digest: &str) -> AppError {
    if matches!(error, ureq::Error::Timeout(_)) {
        return ContractError::new(
            "backend_timeout",
            "$.backend",
            format!(
                "resource=ClickHouse request configured_limit_seconds={} requested=at_least_{} query_id={query_id} digest={digest}",
                CLICKHOUSE_REQUEST_TIMEOUT.as_secs(),
                CLICKHOUSE_REQUEST_TIMEOUT.as_secs()
            ),
        )
        .into();
    }
    AppError::other(format!(
        "ClickHouse transport failed for query_id={query_id} digest={digest}: {error}"
    ))
}

fn clickhouse_body_read_error(
    error: &ureq::Error,
    query_id: &str,
    digest: &str,
    requested_at_least: u64,
) -> AppError {
    match error {
        ureq::Error::BodyExceedsLimit(_) => {
            clickhouse_response_limit_error(query_id, digest, requested_at_least)
        }
        ureq::Error::Timeout(_) => clickhouse_transport_error(error, query_id, digest),
        _ => AppError::other(format!(
            "read ClickHouse response for query_id={query_id} digest={digest}: {error}"
        )),
    }
}

fn clickhouse_response_limit_error(query_id: &str, digest: &str, requested: u64) -> AppError {
    ContractError::new(
        "backend_response_limit",
        "$.backend.response",
        format!(
            "resource=ClickHouse response body configured_limit={CLICKHOUSE_RESPONSE_BODY_LIMIT_BYTES} requested=at_least_{requested} query_id={query_id} digest={digest}"
        ),
    )
    .into()
}

fn decode_json_each_row<T: DeserializeOwned>(
    bytes: &[u8],
    query_id: &str,
    digest: &str,
    response_row_limit: u64,
) -> Result<Vec<T>, AppError> {
    let mut rows = Vec::new();
    for (line_index, line) in bytes.split(|byte| *byte == b'\n').enumerate() {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let requested = u64::try_from(rows.len())
            .map_err(|error| {
                AppError::other(format!(
                    "measure ClickHouse response rows for query_id={query_id} digest={digest}: {error}"
                ))
            })?
            .saturating_add(1);
        if requested > response_row_limit {
            return Err(ContractError::new(
                "backend_response_limit",
                "$.backend.response",
                format!(
                    "resource=ClickHouse decoded response rows configured_limit={response_row_limit} requested=at_least_{requested} query_id={query_id} digest={digest}"
                ),
            )
            .into());
        }
        rows.push(serde_json::from_slice(line).map_err(|error| {
            AppError::other(format!(
                "decode ClickHouse JSONEachRow for query_id={query_id} digest={digest} line={}: {error}",
                line_index.saturating_add(1)
            ))
        })?);
    }
    Ok(rows)
}

fn validate_endpoint(endpoint: &str) -> Result<(), ContractError> {
    let uri = endpoint.parse::<ureq::http::Uri>().map_err(|error| {
        ContractError::new(
            "invalid_backend_config",
            "$.backend.clickhouse_url",
            format!("absolute HTTP(S) URL required: {error}"),
        )
    })?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) || uri.authority().is_none() {
        return Err(ContractError::new(
            "invalid_backend_config",
            "$.backend.clickhouse_url",
            "absolute HTTP(S) URL required",
        ));
    }
    if uri
        .authority()
        .is_some_and(|authority| authority.as_str().contains('@'))
    {
        return Err(ContractError::new(
            "unsafe_backend_config",
            "$.backend.clickhouse_url",
            "URL user information is forbidden; supply credentials through trusted runtime configuration",
        ));
    }
    if uri
        .path_and_query()
        .and_then(|value| value.query())
        .is_some()
    {
        return Err(ContractError::new(
            "invalid_backend_config",
            "$.backend.clickhouse_url",
            "URL query parameters are forbidden",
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
                "$.backend.clickhouse_url",
                "unencrypted HTTP is allowed only for a literal loopback address; use HTTPS for remote backends",
            ));
        }
    }
    Ok(())
}

fn response_header<T>(response: &ureq::http::Response<T>, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned)
}

fn parse_summary(
    summary: Option<&str>,
    query_id: &str,
) -> Result<(Option<u128>, Option<u128>), AppError> {
    let Some(summary) = summary else {
        return Ok((None, None));
    };
    let value: serde_json::Value = serde_json::from_str(summary).map_err(|error| {
        AppError::other(format!(
            "decode X-ClickHouse-Summary for query_id={query_id}: {error}"
        ))
    })?;
    Ok((
        summary_number(&value, "read_rows", query_id)?,
        summary_number(&value, "read_bytes", query_id)?,
    ))
}

fn summary_number(
    summary: &serde_json::Value,
    field: &str,
    query_id: &str,
) -> Result<Option<u128>, AppError> {
    let Some(value) = summary.get(field) else {
        return Ok(None);
    };
    let parsed = match value {
        serde_json::Value::String(value) => value.parse::<u128>(),
        serde_json::Value::Number(value) => value.to_string().parse::<u128>(),
        _ => {
            return Err(AppError::other(format!(
                "decode X-ClickHouse-Summary field={field:?} for query_id={query_id}: integer required"
            )));
        }
    };
    parsed.map(Some).map_err(|error| {
        AppError::other(format!(
            "decode X-ClickHouse-Summary field={field:?} for query_id={query_id}: {error}"
        ))
    })
}

fn query_digest(query: &CompiledQuery) -> Result<String, AppError> {
    serde_json::to_vec(query)
        .map(|value| sha256(&value))
        .map_err(|error| AppError::other(format!("digest ClickHouse query {}: {error}", query.id)))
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

fn merge_rows(
    aggregates: Vec<AggregateRow>,
    examples: Vec<ExampleRow>,
    requested: RequestedLimit,
) -> Result<(Vec<ResultRow>, bool), AppError> {
    let mut grouped = HashMap::<(ExampleWindow, Option<String>), Vec<String>>::new();
    let mut truncated = false;
    for example in examples {
        let group = grouped
            .entry((example.window_id, example.route))
            .or_default();
        if u128::try_from(group.len()).map_err(|error| {
            AppError::other(format!("measure resource=failed trace examples: {error}"))
        })? < u128::from(requested.0)
        {
            group.push(example.trace_id);
        } else {
            truncated = true;
        }
    }
    let rows = aggregates
        .into_iter()
        .map(|aggregate| {
            let baseline = grouped
                .remove(&(ExampleWindow::Baseline, aggregate.route.clone()))
                .unwrap_or_default();
            let candidate = grouped
                .remove(&(ExampleWindow::Candidate, aggregate.route.clone()))
                .unwrap_or_default();
            ResultRow {
                route: aggregate.route,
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
                    baseline,
                    candidate,
                },
            }
        })
        .collect();
    Ok((rows, truncated))
}

fn scanned(receipts: &[ExecutedQuery]) -> Result<Scanned, AppError> {
    Ok(Scanned {
        rows: sum_measurement("scanned rows", receipts, |receipt| receipt.read_rows)?,
        bytes: sum_measurement("scanned bytes", receipts, |receipt| receipt.read_bytes)?,
    })
}

fn sum_measurement(
    resource: &str,
    receipts: &[ExecutedQuery],
    value: impl Fn(&ExecutedQuery) -> Option<u128>,
) -> Result<Option<u128>, AppError> {
    let mut total = 0_u128;
    for receipt in receipts {
        let Some(value) = value(receipt) else {
            return Ok(None);
        };
        total = total.checked_add(value).ok_or_else(|| {
            AppError::other(format!(
                "resource={resource} configured_limit={} requested={total}+{value}",
                u128::MAX
            ))
        })?;
    }
    Ok(Some(total))
}

#[cfg(test)]
#[path = "clickhouse/tests.rs"]
mod tests;
