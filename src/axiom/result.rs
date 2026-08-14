use std::cmp::Ordering;

use serde::Deserialize;
use serde_json::Number;

use crate::error::{ContractError, QueryboundError};
use crate::model::{
    ExecutedQuery, FailedTraceExamples, RequestedLimit, ResultRow, Scanned, WindowResult,
};

#[derive(Debug, Deserialize)]
pub(super) struct AggregateRow {
    pub http_route: Option<String>,
    pub baseline_request_count: u64,
    pub baseline_error_count: u64,
    pub baseline_error_rate: Option<Number>,
    pub baseline_duration_p95_ns: Option<u64>,
    pub candidate_request_count: u64,
    pub candidate_error_count: u64,
    pub candidate_error_rate: Option<Number>,
    pub candidate_duration_p95_ns: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ExampleRow {
    pub example_duration_ns: u64,
    pub trace_id: String,
}

pub(super) fn result_row(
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

pub(super) fn normalize_aggregate_order(
    rows: Vec<AggregateRow>,
) -> Result<Vec<AggregateRow>, QueryboundError> {
    let mut rows = rows
        .into_iter()
        .map(|row| {
            normalized_rate(row.baseline_error_rate.as_ref(), "baseline_error_rate")?;
            let candidate =
                normalized_rate(row.candidate_error_rate.as_ref(), "candidate_error_rate")?;
            Ok((candidate, row))
        })
        .collect::<Result<Vec<_>, QueryboundError>>()?;
    rows.sort_by(|left, right| {
        compare_optional_rate(left.0, right.0)
            .then_with(|| left.1.http_route.cmp(&right.1.http_route))
    });
    Ok(rows.into_iter().map(|(_, row)| row).collect())
}

fn normalized_rate(rate: Option<&Number>, field: &str) -> Result<Option<f64>, QueryboundError> {
    let Some(rate) = rate else {
        return Ok(None);
    };
    let rate = rate.as_f64().ok_or_else(|| {
        QueryboundError::other(format!(
            "decode Axiom aggregate field={field}: finite ratio required"
        ))
    })?;
    if !(0.0..=1.0).contains(&rate) {
        return Err(QueryboundError::other(format!(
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

pub(super) fn trim_rows<T>(
    rows: &mut Vec<T>,
    requested: RequestedLimit,
    resource: &str,
) -> Result<bool, QueryboundError> {
    if u128::try_from(rows.len()).map_err(|error| {
        QueryboundError::other(format!("measure resource={resource} result rows: {error}"))
    })? <= u128::from(requested.0)
    {
        return Ok(false);
    }
    let requested = usize::try_from(requested.0).map_err(|error| {
        QueryboundError::other(format!(
            "resource={resource} configured_limit={} requested={}: {error}",
            usize::MAX,
            requested.0
        ))
    })?;
    rows.truncate(requested);
    Ok(true)
}

pub(super) fn scanned(receipts: &[ExecutedQuery]) -> Result<Scanned, QueryboundError> {
    let mut rows = 0_u128;
    for receipt in receipts {
        let Some(read_rows) = receipt.read_rows else {
            return Ok(Scanned {
                rows: None,
                bytes: None,
            });
        };
        rows = rows.checked_add(read_rows).ok_or_else(|| {
            QueryboundError::other(format!(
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

pub(super) fn decoded_response_limit(
    requested: RequestedLimit,
    resource: &str,
) -> Result<u64, ContractError> {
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
