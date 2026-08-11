use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

use crate::error::{AppError, ContractError};
use crate::load::sha256;
use crate::model::{
    AXIOM_RESULT_VERSION, AppliedLimit, AxiomCompilation, AxiomCompiledQuery, AxiomCompletion,
    AxiomParameter, BackendProfile, ExecutedQuery, Explain, FailedTraceExamples, Plan, QueryResult,
    RequestedLimit, ResultExecution, ResultRow, Scanned, WindowResult,
};

const REDACTED: &str = "<redacted by policy>";
// Owner-private controlled-backend receipts support these public tripwires.
const AXIOM_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const AXIOM_RESPONSE_BODY_LIMIT_BYTES: u64 = 1_048_576;

pub struct AxiomConfig<'a> {
    pub endpoint: &'a str,
    pub org_id: &'a str,
    pub token: &'a str,
}

#[derive(Clone, Copy)]
enum RouteBinding<'a> {
    Operator,
    Returned(Option<&'a str>),
}

#[expect(
    clippy::too_many_lines,
    reason = "the direct compiler keeps the fixed APL query templates and bindings visible together"
)]
pub fn compile(
    plan: &Plan,
    profile: &BackendProfile,
    disclose: bool,
) -> Result<AxiomCompilation, ContractError> {
    if profile.backend.kind != "axiom" {
        return Err(ContractError::new(
            "unsupported_backend",
            "$.backend_profile.backend.kind",
            format!("implemented=\"axiom\" requested={:?}", profile.backend.kind),
        ));
    }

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
    let kind_value = predicate(plan, "span.kind")?;
    let service_value = predicate(plan, "service.name")?;
    let environment_value = predicate(plan, "deployment.environment.name")?;
    let method_value = optional_predicate(plan, "http.request.method");
    let method_mapping = method_value
        .map(|_| mapping(profile, "http.request.method"))
        .transpose()?;
    let tenant_value = predicate(plan, "tenant.id")?;
    let error_value = plan.examples.predicate.value.as_str();
    let kind_literal = apl_string(kind_value)?;
    let service_literal = apl_string(service_value)?;
    let environment_literal = apl_string(environment_value)?;
    let method_declaration = match method_value {
        Some(value) => format!("  http_method:string = {},\n", apl_string(value)?),
        None => String::new(),
    };
    let method_filter = method_mapping.map_or_else(String::new, |mapping| {
        format!("\n  and ({mapping}) == http_method")
    });
    let tenant_literal = apl_string(tenant_value)?;
    let error_literal = apl_string(error_value)?;
    let group_probe = probe_limit(plan.limit, "groups")?;
    let baseline_start_value = parse_datetime(&baseline.start)?;
    let baseline_end_value = parse_datetime(&baseline.end)?;
    let candidate_start_value = parse_datetime(&candidate.start)?;
    let candidate_end_value = parse_datetime(&candidate.end)?;
    let outer_start_value = baseline_start_value.min(candidate_start_value);
    let outer_end_value = baseline_end_value.max(candidate_end_value);
    let baseline_start = axiom_datetime(&baseline_start_value);
    let baseline_end = axiom_datetime(&baseline_end_value);
    let candidate_start = axiom_datetime(&candidate_start_value);
    let candidate_end = axiom_datetime(&candidate_end_value);
    let outer_start = axiom_datetime(&outer_start_value);
    let outer_end = axiom_datetime(&outer_end_value);

    let aggregate_apl = format!(
        r"declare query_parameters (
  span_kind:string = {kind_literal},
  service_name:string = {service_literal},
  environment_name:string = {environment_literal},
{method_declaration}  tenant_id:string = {tenant_literal},
  error_status:string = {error_literal}
);
{source}
| where ({timestamp}) >= {outer_start} and ({timestamp}) < {outer_end}
  and ({span_kind}) == span_kind
  and ({service_name}) == service_name
  and ({environment}) == environment_name{method_filter}
  and ({tenant}) == tenant_id
| summarize
    baseline_request_count=countif(({timestamp}) >= {baseline_start} and ({timestamp}) < {baseline_end}),
    baseline_error_count=countif(({timestamp}) >= {baseline_start} and ({timestamp}) < {baseline_end} and ({status}) == error_status),
    baseline_duration_p95_ns=tolong(round(percentileif(({duration}) / 1ns, 95, ({timestamp}) >= {baseline_start} and ({timestamp}) < {baseline_end}), 0)),
    candidate_request_count=countif(({timestamp}) >= {candidate_start} and ({timestamp}) < {candidate_end}),
    candidate_error_count=countif(({timestamp}) >= {candidate_start} and ({timestamp}) < {candidate_end} and ({status}) == error_status),
    candidate_duration_p95_ns=tolong(round(percentileif(({duration}) / 1ns, 95, ({timestamp}) >= {candidate_start} and ({timestamp}) < {candidate_end}), 0))
  by http_route=({route})
| extend
    baseline_error_rate=iff(baseline_request_count == 0, real(null), todouble(baseline_error_count) / todouble(baseline_request_count)),
    candidate_error_rate=iff(candidate_request_count == 0, real(null), todouble(candidate_error_count) / todouble(candidate_request_count))
| where baseline_request_count > 0 or candidate_request_count > 0
| project
    http_route,
    baseline_request_count,
    baseline_error_count,
    baseline_error_rate,
    baseline_duration_p95_ns,
    candidate_request_count,
    candidate_error_count,
    candidate_error_rate,
    candidate_duration_p95_ns
| sort by candidate_error_rate desc nulls last, http_route asc nulls first
| limit {group_probe}",
        source = profile.source,
    );

    let mut common = vec![
        string_parameter("span_kind", kind_value, "semantic_catalog"),
        string_parameter("service_name", service_value, "request"),
        string_parameter("environment_name", environment_value, "request"),
    ];
    if let Some(value) = method_value {
        common.push(string_parameter("http_method", value, "request"));
    }
    common.extend([
        string_parameter("tenant_id", tenant_value, "policy"),
        string_parameter("error_status", error_value, "semantic_catalog"),
    ]);
    let mut queries = vec![
        AxiomCompiledQuery {
            id: "aggregate",
            apl: aggregate_apl,
            start_time: outer_start_value.to_rfc3339_opts(SecondsFormat::AutoSi, true),
            end_time: outer_end_value.to_rfc3339_opts(SecondsFormat::AutoSi, true),
            parameters: common,
            run: "once; retain the requested group limit and use the extra row only to report truncation",
        },
        compile_example_query(plan, profile, "baseline", RouteBinding::Operator)?,
        compile_example_query(plan, profile, "candidate", RouteBinding::Operator)?,
    ];

    if !disclose {
        for query in &mut queries {
            REDACTED.clone_into(&mut query.apl);
            REDACTED.clone_into(&mut query.start_time);
            REDACTED.clone_into(&mut query.end_time);
            for parameter in &mut query.parameters {
                if parameter.value.is_some() {
                    parameter.value = Some(Value::String(REDACTED.to_owned()));
                }
            }
        }
    }

    Ok(AxiomCompilation {
        mode: "direct",
        queries,
        completion: AxiomCompletion {
            partial: "unknown_until_backend_response",
            sampling: "backend_not_reported",
            required_receipts: vec![
                "status.isPartial",
                "every status.messages entry",
                "status.rowsExamined and status.rowsMatched",
                "status.elapsedTime with unit unavailable",
            ],
        },
        notes: vec![
            "Axiom percentileif is estimated and rounded to the nearest integer nanosecond; duration p95 is degraded from exact_high",
            "validated RFC3339 windows are rendered as datetime literals because Axiom query variables do not preserve datetime comparison types",
            "bound string values are rendered as escaped query-parameter defaults because Axiom REST variables did not bind declared parameters in the live probe",
            "the aggregate scans the smallest enclosing interval because Axiom rejects an OR of timestamp ranges; gap rows cannot contribute to either window",
            "run a failed-trace template only when its returned group and window has a nonzero aggregate error count; bind route_value or route_missing",
            "failed-trace duration is projected as numeric nanoseconds so response normalization does not depend on formatted timespan strings",
            "retain the requested example limit and use the extra row only to report truncation",
            "do not claim completion when isPartial is true or a response message names a limiting condition",
        ],
    })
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

#[expect(
    clippy::too_many_lines,
    reason = "the direct executor keeps policy checks, fan-out, normalization, and provenance visible together"
)]
pub fn execute(
    explain: Explain,
    profile: &BackendProfile,
    config: &AxiomConfig<'_>,
) -> Result<QueryResult, AppError> {
    if explain.semantics.status == "unsupported" || !explain.execution.eligible {
        return Err(ContractError::new(
            "unsupported_execution",
            "$.semantics.status",
            format!(
                "Axiom execution requires eligible semantics with every degradation explicitly permitted; status={:?} eligible={}",
                explain.semantics.status, explain.execution.eligible
            ),
        )
        .into());
    }
    if profile.backend.kind != "axiom" {
        return Err(ContractError::new(
            "unsupported_backend",
            "$.backend_profile.backend.kind",
            format!("implemented=\"axiom\" requested={:?}", profile.backend.kind),
        )
        .into());
    }

    let compiled_plan_digest = sha256(
        &serde_json::to_vec(&explain.normalized_plan)
            .map_err(|error| AppError::other(format!("serialize normalized plan: {error}")))?,
    );
    let compilation = compile(&explain.normalized_plan, profile, true)?;
    let aggregate_query = compilation
        .queries
        .into_iter()
        .find(|query| query.id == "aggregate")
        .ok_or_else(|| {
            AppError::other("Axiom compilation did not produce the required aggregate query")
        })?;
    let client = AxiomClient::new(config)?;
    let started = Instant::now();
    let aggregate_response_rows = decoded_response_limit(explain.normalized_plan.limit, "groups")?;
    let aggregate =
        client.query::<AggregateRow>(&aggregate_query, "aggregate", aggregate_response_rows)?;
    let mut aggregate_rows = normalize_aggregate_order(aggregate.rows)?;
    let groups_truncated = trim_rows(&mut aggregate_rows, explain.normalized_plan.limit, "groups")?;
    let mut receipts = vec![aggregate.receipt];
    let mut warnings = aggregate.warnings;
    let mut examples_truncated = false;
    let mut rows = Vec::with_capacity(aggregate_rows.len());

    for (group_index, aggregate) in aggregate_rows.into_iter().enumerate() {
        let baseline = if aggregate.baseline_error_count == 0 {
            ExampleOutcome::default()
        } else {
            execute_examples(
                &client,
                &explain.normalized_plan,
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
                &client,
                &explain.normalized_plan,
                profile,
                "candidate",
                aggregate.http_route.as_deref(),
                group_index,
            )?
        };
        examples_truncated |= baseline.truncated || candidate.truncated;
        receipts.extend([baseline.receipt, candidate.receipt].into_iter().flatten());
        warnings.extend(baseline.warnings);
        warnings.extend(candidate.warnings);
        rows.push(ResultRow {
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
                baseline: baseline.trace_ids,
                candidate: candidate.trace_ids,
            },
        });
    }

    let scanned = scanned(&receipts)?;
    if !explain.policy.compiled_query_disclosure {
        for receipt in &mut receipts {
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
        rows,
        execution: ResultExecution {
            backend,
            compiled_plan_digest,
            queries: receipts,
            partial: "false",
            truncated: groups_truncated || examples_truncated,
            sampling: "backend_not_reported",
            approximation: vec![
                "duration_p95: Axiom percentileif is estimated rather than exact_high and rounded to the nearest integer nanosecond".to_owned(),
            ],
            warnings,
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

#[expect(
    clippy::too_many_lines,
    reason = "the fixed example query keeps its direct physical mappings and safe bindings visible"
)]
fn compile_example_query(
    plan: &Plan,
    profile: &BackendProfile,
    window_id: &'static str,
    route_binding: RouteBinding<'_>,
) -> Result<AxiomCompiledQuery, ContractError> {
    let window = window(plan, window_id)?;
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
    let tenant_value = predicate(plan, "tenant.id")?;
    let error_value = plan.examples.predicate.value.as_str();
    let start_time = parse_datetime(&window.start)?;
    let end_time = parse_datetime(&window.end)?;
    let route_value = match route_binding {
        RouteBinding::Operator | RouteBinding::Returned(None) => "",
        RouteBinding::Returned(Some(route)) => route,
    };
    let route_missing = matches!(route_binding, RouteBinding::Returned(None));
    let route_value_literal = apl_string(route_value)?;
    let route_missing_literal = route_missing.to_string();
    let example_probe = probe_limit(plan.examples.per_group, "examples per window and group")?;
    let method_declaration = match method_value {
        Some(value) => format!("  http_method:string = {},\n", apl_string(value)?),
        None => String::new(),
    };
    let method_filter = method_mapping.map_or_else(String::new, |mapping| {
        format!("\n  and ({mapping}) == http_method")
    });
    let apl = format!(
        r"declare query_parameters (
  span_kind:string = {kind_literal},
  service_name:string = {service_literal},
  environment_name:string = {environment_literal},
{method_declaration}  tenant_id:string = {tenant_literal},
  error_status:string = {error_literal},
  route_value:string = {route_value_literal},
  route_missing:bool = {route_missing_literal}
);
{source}
| where ({timestamp}) >= {window_start} and ({timestamp}) < {window_end}
  and ({span_kind}) == span_kind
  and ({service_name}) == service_name
  and ({environment}) == environment_name{method_filter}
  and ({tenant}) == tenant_id
  and ({status}) == error_status
| extend http_route=({route})
| where (route_missing == true and isnull(http_route))
    or (route_missing == false and http_route == route_value)
| project example_duration_ns=(({duration}) / 1ns), trace_id=({trace_id})
| sort by example_duration_ns desc, trace_id asc
| limit {example_probe}",
        kind_literal = apl_string(kind_value)?,
        service_literal = apl_string(service_value)?,
        environment_literal = apl_string(environment_value)?,
        tenant_literal = apl_string(tenant_value)?,
        error_literal = apl_string(error_value)?,
        source = profile.source,
        window_start = axiom_datetime(&start_time),
        window_end = axiom_datetime(&end_time),
    );
    let mut parameters = vec![
        string_parameter("span_kind", kind_value, "semantic_catalog"),
        string_parameter("service_name", service_value, "request"),
        string_parameter("environment_name", environment_value, "request"),
    ];
    if let Some(value) = method_value {
        parameters.push(string_parameter("http_method", value, "request"));
    }
    parameters.extend([
        string_parameter("tenant_id", tenant_value, "policy"),
        string_parameter("error_status", error_value, "semantic_catalog"),
    ]);
    parameters.extend([
        AxiomParameter {
            name: "route_value",
            parameter_type: "string",
            value: match route_binding {
                RouteBinding::Operator => None,
                RouteBinding::Returned(_) => Some(Value::String(route_value.to_owned())),
            },
            source: "operator_returned_group",
        },
        AxiomParameter {
            name: "route_missing",
            parameter_type: "bool",
            value: match route_binding {
                RouteBinding::Operator => None,
                RouteBinding::Returned(_) => Some(Value::Bool(route_missing)),
            },
            source: "operator_returned_group",
        },
    ]);
    Ok(AxiomCompiledQuery {
        id: match window_id {
            "baseline" => "baseline_failed_trace_examples",
            "candidate" => "candidate_failed_trace_examples",
            _ => {
                return Err(ContractError::new(
                    "invalid_plan",
                    "$.normalized_plan.windows",
                    format!("unsupported example window {window_id:?}"),
                ));
            }
        },
        apl,
        start_time: start_time.to_rfc3339_opts(SecondsFormat::AutoSi, true),
        end_time: end_time.to_rfc3339_opts(SecondsFormat::AutoSi, true),
        parameters,
        run: "once per returned group and window with a nonzero aggregate error count; bind the group route and discard the extra probe row",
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

fn probe_limit(requested: RequestedLimit, resource: &str) -> Result<i64, ContractError> {
    let requested = i64::try_from(requested.0).map_err(|_| {
        ContractError::new(
            "representational_limit",
            "$.normalized_plan",
            format!(
                "resource={resource} APL long configured_limit={} requested={}",
                i64::MAX,
                requested.0
            ),
        )
    })?;
    requested.checked_add(1).ok_or_else(|| {
        ContractError::new(
            "representational_limit",
            "$.normalized_plan",
            format!(
                "resource={resource} probe configured_limit={} requested={}",
                i64::MAX,
                i128::from(requested).saturating_add(1)
            ),
        )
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

fn parse_datetime(value: &str) -> Result<DateTime<Utc>, ContractError> {
    DateTime::parse_from_rfc3339(value)
        .map(|timestamp| timestamp.with_timezone(&Utc))
        .map_err(|error| {
            ContractError::new(
                "invalid_plan",
                "$.normalized_plan.windows",
                format!("RFC3339 timestamp required for Axiom compilation: {error}"),
            )
        })
}

fn axiom_datetime(value: &DateTime<Utc>) -> String {
    format!(
        "datetime({})",
        value.to_rfc3339_opts(SecondsFormat::AutoSi, true)
    )
}

fn apl_string(value: &str) -> Result<String, ContractError> {
    serde_json::to_string(value).map_err(|error| {
        ContractError::new(
            "invalid_plan",
            "$.normalized_plan.predicates",
            format!("encode APL string literal: {error}"),
        )
    })
}

fn string_parameter(name: &'static str, value: &str, source: &'static str) -> AxiomParameter {
    AxiomParameter {
        name,
        parameter_type: "string",
        value: Some(Value::String(value.to_owned())),
        source,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::{
        AXIOM_RESPONSE_BODY_LIMIT_BYTES, AggregateRow, AxiomResponse, AxiomStatus, ExampleRow,
        RouteBinding, axiom_body_read_error, compile_example_query, decode_tabular_rows,
        validate_axiom_endpoint, validate_axiom_status,
    };
    use crate::error::AppError;
    use crate::explain::build_explain;
    use crate::load::{load_catalog, load_policy, load_profile, load_request};

    #[test]
    fn endpoint_rejects_credentials_paths_queries_and_remote_plaintext() {
        assert!(validate_axiom_endpoint("https://token@example.test").is_err());
        assert!(validate_axiom_endpoint("https://example.test/path").is_err());
        assert!(validate_axiom_endpoint("https://example.test?format=tabular").is_err());
        assert!(validate_axiom_endpoint("http://example.test").is_err());
        assert!(validate_axiom_endpoint("http://127.0.0.1:8080").is_ok());
        assert!(validate_axiom_endpoint("https://api.axiom.co").is_ok());
    }

    #[test]
    fn completion_rejects_partial_and_unknown_messages() {
        let partial = status(true, Vec::new());
        assert!(validate_axiom_status(&partial, "query", "sha256:test").is_err());
        let unknown = status(false, vec![json!({"code": "new_backend_warning"})]);
        assert!(validate_axiom_status(&unknown, "query", "sha256:test").is_err());
    }

    #[test]
    fn completion_preserves_observed_range_alignment_message() -> Result<(), crate::error::AppError>
    {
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
    fn bound_route_is_escaped_without_apl_injection() -> Result<(), crate::error::AppError> {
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
    fn fractional_example_duration_is_rejected() -> Result<(), crate::error::AppError> {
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
            .map_err(|error| crate::error::AppError::other(error.to_string()))?;
        assert!(
            decode_tabular_rows::<ExampleRow>(&response.tables, "query", "sha256:test", 2).is_err()
        );
        Ok(())
    }

    #[test]
    fn fractional_aggregate_duration_is_rejected_after_compiler_normalization()
    -> Result<(), crate::error::AppError> {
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
            .map_err(|error| crate::error::AppError::other(error.to_string()))?;
        assert!(
            decode_tabular_rows::<AggregateRow>(&response.tables, "query", "sha256:test", 2)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn tabular_decoder_rejects_duplicate_fields_misaligned_columns_and_extra_rows()
    -> Result<(), crate::error::AppError> {
        let duplicate = json!([{
            "fields": [{"name": "trace_id"}, {"name": "trace_id"}],
            "columns": [["one"], ["two"]]
        }]);
        let tables: Vec<super::AxiomTable> = serde_json::from_value(duplicate)
            .map_err(|error| crate::error::AppError::other(error.to_string()))?;
        assert!(decode_tabular_rows::<ExampleRow>(&tables, "query", "sha256:test", 2).is_err());

        let misaligned = json!([{
            "fields": [{"name": "example_duration_ns"}, {"name": "trace_id"}],
            "columns": [[1, 2], ["one"]]
        }]);
        let tables: Vec<super::AxiomTable> = serde_json::from_value(misaligned)
            .map_err(|error| crate::error::AppError::other(error.to_string()))?;
        assert!(decode_tabular_rows::<ExampleRow>(&tables, "query", "sha256:test", 2).is_err());

        let extra = json!([{
            "fields": [{"name": "example_duration_ns"}, {"name": "trace_id"}],
            "columns": [[1, 2], ["one", "two"]]
        }]);
        let tables: Vec<super::AxiomTable> = serde_json::from_value(extra)
            .map_err(|error| crate::error::AppError::other(error.to_string()))?;
        let Err(error) = decode_tabular_rows::<ExampleRow>(&tables, "query", "sha256:test", 1)
        else {
            return Err(crate::error::AppError::other(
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
    fn response_limit_error_names_resource_limit_and_request() -> Result<(), crate::error::AppError>
    {
        let requested = AXIOM_RESPONSE_BODY_LIMIT_BYTES.saturating_add(1);
        let error = axiom_body_read_error(
            ureq::Error::BodyExceedsLimit(requested),
            "aggregate",
            "sha256:test",
            requested,
        );
        let AppError::Contract(error) = error else {
            return Err(crate::error::AppError::other(
                "response limit must be a contract error",
            ));
        };
        assert!(error.message.contains("resource=Axiom response body"));
        assert!(error.message.contains("configured_limit=1048576"));
        assert!(error.message.contains("requested=at_least_1048577"));
        Ok(())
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
}
