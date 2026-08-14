use std::collections::HashMap;

use serde::Deserialize;

use crate::error::QueryboundError;
use crate::model::{
    ExecutedQuery, FailedTraceExamples, RequestedLimit, ResultRow, Scanned, WindowResult,
};

#[derive(Debug, Deserialize)]
pub(super) struct AggregateRow {
    pub route: Option<String>,
    pub baseline_request_count: u64,
    pub baseline_error_count: u64,
    pub baseline_error_rate: Option<serde_json::Number>,
    pub baseline_duration_p95_ns: Option<u64>,
    pub candidate_request_count: u64,
    pub candidate_error_count: u64,
    pub candidate_error_rate: Option<serde_json::Number>,
    pub candidate_duration_p95_ns: Option<u64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(super) enum ExampleWindow {
    Baseline,
    Candidate,
}

#[derive(Debug, Deserialize)]
pub(super) struct ExampleRow {
    pub window_id: ExampleWindow,
    pub route: Option<String>,
    #[serde(rename = "TraceId")]
    pub trace_id: String,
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

pub(super) fn merge_rows(
    aggregates: Vec<AggregateRow>,
    examples: Vec<ExampleRow>,
    requested: RequestedLimit,
) -> Result<(Vec<ResultRow>, bool), QueryboundError> {
    let mut grouped = HashMap::<(ExampleWindow, Option<String>), Vec<String>>::new();
    let mut truncated = false;
    for example in examples {
        let group = grouped
            .entry((example.window_id, example.route))
            .or_default();
        if u128::try_from(group.len()).map_err(|error| {
            QueryboundError::other(format!("measure resource=failed trace examples: {error}"))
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

pub(super) fn scanned(receipts: &[ExecutedQuery]) -> Result<Scanned, QueryboundError> {
    Ok(Scanned {
        rows: sum_measurement("scanned rows", receipts, |receipt| receipt.read_rows)?,
        bytes: sum_measurement("scanned bytes", receipts, |receipt| receipt.read_bytes)?,
    })
}

fn sum_measurement(
    resource: &str,
    receipts: &[ExecutedQuery],
    value: impl Fn(&ExecutedQuery) -> Option<u128>,
) -> Result<Option<u128>, QueryboundError> {
    let mut total = 0_u128;
    for receipt in receipts {
        let Some(value) = value(receipt) else {
            return Ok(None);
        };
        total = total.checked_add(value).ok_or_else(|| {
            QueryboundError::other(format!(
                "resource={resource} configured_limit={} requested={total}+{value}",
                u128::MAX
            ))
        })?;
    }
    Ok(Some(total))
}
