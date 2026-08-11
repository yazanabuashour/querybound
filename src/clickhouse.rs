use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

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

pub struct ClickHouseConfig<'a> {
    pub endpoint: &'a str,
    pub user: &'a str,
    pub password: &'a str,
}

#[derive(Clone, Debug, Serialize)]
struct QueryParameter {
    name: &'static str,
    value: String,
}

#[derive(Debug, Serialize)]
struct CompiledQuery {
    id: &'static str,
    sql: String,
    parameters: Vec<QueryParameter>,
}

#[derive(Debug)]
struct CompiledClickHouse {
    aggregate: CompiledQuery,
    examples: CompiledQuery,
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

#[expect(
    clippy::too_many_lines,
    reason = "the direct executor keeps policy checks, bounded backend access, normalization, and receipts visible together"
)]
pub fn execute(
    explain: Explain,
    profile: &BackendProfile,
    config: &ClickHouseConfig<'_>,
) -> Result<QueryResult, AppError> {
    if explain.semantics.status != "exact" || !explain.execution.eligible {
        return Err(ContractError::new(
            "unsupported_execution",
            "$.semantics.status",
            format!(
                "ClickHouse execution requires exact eligible semantics; status={:?} eligible={}",
                explain.semantics.status, explain.execution.eligible
            ),
        )
        .into());
    }
    if profile.backend.kind != "clickhouse" {
        return Err(ContractError::new(
            "unsupported_backend",
            "$.backend_profile.backend.kind",
            format!(
                "implemented=\"clickhouse\" requested={:?}",
                profile.backend.kind
            ),
        )
        .into());
    }

    let compiled_plan_digest = sha256(
        &serde_json::to_vec(&explain.normalized_plan)
            .map_err(|error| AppError::other(format!("serialize normalized plan: {error}")))?,
    );
    let compiled = compile(&explain.normalized_plan, profile)?;
    let client = ClickHouseClient::new(config)?;
    let started = Instant::now();

    let aggregate_response_rows = probe_limit(explain.normalized_plan.limit, "groups")?;
    let mut aggregate =
        client.query::<AggregateRow>(&compiled.aggregate, aggregate_response_rows)?;
    let groups_truncated = trim_rows(&mut aggregate.rows, explain.normalized_plan.limit, "groups")?;
    let (example_rows, mut receipts) = if aggregate.rows.is_empty() {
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
        let example_response_rows = example_response_row_limit(
            aggregate.rows.len(),
            explain.normalized_plan.examples.per_group,
        )?;
        let examples = client.query::<ExampleRow>(&examples_query, example_response_rows)?;
        (examples.rows, vec![aggregate.receipt, examples.receipt])
    };

    let (rows, examples_truncated) = merge_rows(
        aggregate.rows,
        example_rows,
        explain.normalized_plan.examples.per_group,
    )?;
    let scanned = scanned(&receipts)?;
    let disclose = explain.policy.compiled_query_disclosure;
    if !disclose {
        for receipt in &mut receipts {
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
        rows,
        execution: ResultExecution {
            backend,
            compiled_plan_digest,
            queries: receipts,
            partial: "unknown",
            truncated: groups_truncated || examples_truncated,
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
            scanned,
        },
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "the direct compiler keeps both fixed ClickHouse query templates visible together"
)]
fn compile(plan: &Plan, profile: &BackendProfile) -> Result<CompiledClickHouse, ContractError> {
    let baseline = window(plan, "baseline")?;
    let candidate = window(plan, "candidate")?;
    let timestamp = mapping(profile, "span.timestamp")?;
    let span_kind = mapping(profile, "span.kind")?;
    let service_name = mapping(profile, "service.name")?;
    let environment = mapping(profile, "deployment.environment.name")?;
    let tenant = mapping(profile, "tenant.id")?;
    let route = mapping(profile, "http.route")?;
    let status = mapping(profile, "span.status")?;
    let duration = mapping(profile, "span.duration")?;
    let trace_id = mapping(profile, "trace.id")?;
    let kind_value = predicate(plan, "span.kind")?;
    let service_value = predicate(plan, "service.name")?;
    let environment_value = predicate(plan, "deployment.environment.name")?;
    let method_value = optional_predicate(plan, "http.request.method");
    let method_mapping = method_value
        .map(|_| mapping(profile, "http.request.method"))
        .transpose()?;
    let method_filter = method_mapping.map_or_else(String::new, |mapping| {
        format!("\n  AND ({mapping}) = {{http_method:String}}")
    });
    let tenant_value = predicate(plan, "tenant.id")?;
    let error_value = plan.examples.predicate.value.as_str();

    let mut common = vec![
        parameter("baseline_start", clickhouse_datetime(&baseline.start)?),
        parameter("baseline_end", clickhouse_datetime(&baseline.end)?),
        parameter("candidate_start", clickhouse_datetime(&candidate.start)?),
        parameter("candidate_end", clickhouse_datetime(&candidate.end)?),
        parameter("span_kind", kind_value.to_owned()),
        parameter("service_name", service_value.to_owned()),
        parameter("environment_name", environment_value.to_owned()),
    ];
    if let Some(value) = method_value {
        common.push(parameter("http_method", value.to_owned()));
    }
    common.extend([
        parameter("tenant_id", tenant_value.to_owned()),
        parameter("error_status", error_value.to_owned()),
    ]);

    let aggregate_sql = format!(
        r"WITH
  ({route}) AS route,
  ({status}) AS span_status
SELECT
  route,
  countIf(({timestamp}) >= {{baseline_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{baseline_end:DateTime64(9, 'UTC')}}) AS baseline_request_count,
  countIf(({timestamp}) >= {{baseline_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{baseline_end:DateTime64(9, 'UTC')}} AND span_status = {{error_status:String}}) AS baseline_error_count,
  if(baseline_request_count = 0, NULL, baseline_error_count / baseline_request_count) AS baseline_error_rate,
  if(baseline_request_count = 0, NULL, quantileExactHighIf(0.95)({duration}, ({timestamp}) >= {{baseline_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{baseline_end:DateTime64(9, 'UTC')}})) AS baseline_duration_p95_ns,
  countIf(({timestamp}) >= {{candidate_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{candidate_end:DateTime64(9, 'UTC')}}) AS candidate_request_count,
  countIf(({timestamp}) >= {{candidate_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{candidate_end:DateTime64(9, 'UTC')}} AND span_status = {{error_status:String}}) AS candidate_error_count,
  if(candidate_request_count = 0, NULL, candidate_error_count / candidate_request_count) AS candidate_error_rate,
  if(candidate_request_count = 0, NULL, quantileExactHighIf(0.95)({duration}, ({timestamp}) >= {{candidate_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{candidate_end:DateTime64(9, 'UTC')}})) AS candidate_duration_p95_ns
FROM {source}
WHERE (
    (({timestamp}) >= {{baseline_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{baseline_end:DateTime64(9, 'UTC')}})
    OR (({timestamp}) >= {{candidate_start:DateTime64(9, 'UTC')}} AND ({timestamp}) < {{candidate_end:DateTime64(9, 'UTC')}})
  )
  AND ({span_kind}) = {{span_kind:String}}
  AND ({service_name}) = {{service_name:String}}
  AND ({environment}) = {{environment_name:String}}{method_filter}
  AND ({tenant}) = {{tenant_id:String}}
GROUP BY route
ORDER BY candidate_error_rate DESC NULLS LAST, route ASC NULLS FIRST
LIMIT {{group_limit:UInt64}}
FORMAT JSONEachRow",
        source = profile.source,
    );

    let examples_sql = format!(
        r"SELECT
  window_id,
  route,
  TraceId
FROM (
  SELECT
    'baseline' AS window_id,
    ({route}) AS route,
    ({trace_id}) AS TraceId,
    ({duration}) AS example_duration
  FROM {source}
  WHERE ({timestamp}) >= {{baseline_start:DateTime64(9, 'UTC')}}
    AND ({timestamp}) < {{baseline_end:DateTime64(9, 'UTC')}}
    AND ({span_kind}) = {{span_kind:String}}
    AND ({status}) = {{error_status:String}}
    AND ({service_name}) = {{service_name:String}}
    AND ({environment}) = {{environment_name:String}}{method_filter}
    AND ({tenant}) = {{tenant_id:String}}

  UNION ALL

  SELECT
    'candidate' AS window_id,
    ({route}) AS route,
    ({trace_id}) AS TraceId,
    ({duration}) AS example_duration
  FROM {source}
  WHERE ({timestamp}) >= {{candidate_start:DateTime64(9, 'UTC')}}
    AND ({timestamp}) < {{candidate_end:DateTime64(9, 'UTC')}}
    AND ({span_kind}) = {{span_kind:String}}
    AND ({status}) = {{error_status:String}}
    AND ({service_name}) = {{service_name:String}}
    AND ({environment}) = {{environment_name:String}}{method_filter}
    AND ({tenant}) = {{tenant_id:String}}
)
WHERE route IN {{selected_routes:Array(String)}}
  OR ({{include_missing_route:Bool}} AND route IS NULL)
ORDER BY window_id ASC, route ASC NULLS FIRST, example_duration DESC, TraceId ASC
LIMIT {{examples_per_group:UInt64}} BY window_id, route
FORMAT JSONEachRow",
        source = profile.source,
    );

    let mut aggregate_parameters = common.clone();
    aggregate_parameters.push(parameter(
        "group_limit",
        probe_limit(plan.limit, "groups")?.to_string(),
    ));
    let mut example_parameters = common;
    example_parameters.push(parameter(
        "examples_per_group",
        probe_limit(plan.examples.per_group, "examples per window and group")?.to_string(),
    ));
    Ok(CompiledClickHouse {
        aggregate: CompiledQuery {
            id: "aggregate",
            sql: aggregate_sql,
            parameters: aggregate_parameters,
        },
        examples: CompiledQuery {
            id: "failed_trace_examples",
            sql: examples_sql,
            parameters: example_parameters,
        },
    })
}

fn window<'a>(plan: &'a Plan, id: &str) -> Result<&'a crate::model::PlanWindow, ContractError> {
    plan.windows
        .iter()
        .find(|window| window.id == id)
        .ok_or_else(|| {
            ContractError::new(
                "invalid_plan",
                "$.normalized_plan.windows",
                format!("required window {id:?} is missing"),
            )
        })
}

fn predicate<'a>(plan: &'a Plan, field: &str) -> Result<&'a str, ContractError> {
    plan.predicates
        .iter()
        .find(|predicate| predicate.field == field && predicate.operation == "eq")
        .map(|predicate| predicate.value.as_str())
        .ok_or_else(|| {
            ContractError::new(
                "invalid_plan",
                "$.normalized_plan.predicates",
                format!("required equality predicate for {field:?} is missing"),
            )
        })
}

fn optional_predicate<'a>(plan: &'a Plan, field: &str) -> Option<&'a str> {
    plan.predicates
        .iter()
        .find(|predicate| predicate.field == field && predicate.operation == "eq")
        .map(|predicate| predicate.value.as_str())
}

fn mapping<'a>(profile: &'a BackendProfile, field: &str) -> Result<&'a str, ContractError> {
    profile
        .mappings
        .iter()
        .find(|mapping| mapping.semantic_field == field)
        .map(|mapping| mapping.physical_expression.as_str())
        .ok_or_else(|| {
            ContractError::new(
                "invalid_config",
                "$.backend_profile.mappings",
                format!("required physical mapping for {field:?} is missing"),
            )
        })
}

const fn parameter(name: &'static str, value: String) -> QueryParameter {
    QueryParameter { name, value }
}

fn probe_limit(requested: RequestedLimit, resource: &str) -> Result<u64, ContractError> {
    requested.0.checked_add(1).ok_or_else(|| {
        ContractError::new(
            "representational_limit",
            "$.normalized_plan",
            format!(
                "resource={resource} probe configured_limit={} requested={}",
                u64::MAX,
                u128::from(requested.0).saturating_add(1)
            ),
        )
    })
}

fn example_response_row_limit(
    groups: usize,
    per_group: RequestedLimit,
) -> Result<u64, ContractError> {
    let groups = u64::try_from(groups).map_err(|error| {
        ContractError::new(
            "representational_limit",
            "$.normalized_plan",
            format!(
                "resource=example response groups configured_limit={} requested={groups}: {error}",
                u64::MAX
            ),
        )
    })?;
    let probe = probe_limit(per_group, "examples per window and group")?;
    groups
        .checked_mul(2)
        .and_then(|windows| windows.checked_mul(probe))
        .ok_or_else(|| {
            ContractError::new(
                "representational_limit",
                "$.normalized_plan",
                format!(
                    "resource=example response rows configured_limit={} requested={groups}*2*{probe}",
                    u64::MAX
                ),
            )
        })
}

fn clickhouse_datetime(value: &str) -> Result<String, ContractError> {
    DateTime::parse_from_rfc3339(value)
        .map(|timestamp| {
            timestamp
                .with_timezone(&Utc)
                .format("%Y-%m-%d %H:%M:%S%.f")
                .to_string()
        })
        .map_err(|error| {
            ContractError::new(
                "invalid_plan",
                "$.normalized_plan.windows",
                format!("RFC3339 timestamp required for ClickHouse compilation: {error}"),
            )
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
mod tests {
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
    fn response_body_limit_names_resource_limit_and_request() -> Result<(), crate::error::AppError>
    {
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
}
