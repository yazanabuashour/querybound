use std::collections::BTreeSet;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{AXIOM_REQUEST_TIMEOUT, AXIOM_RESPONSE_BODY_LIMIT_BYTES};
use crate::error::{ContractError, QueryboundError};

#[derive(Debug, Deserialize)]
pub(super) struct AxiomResponse {
    pub format: String,
    pub status: AxiomStatus,
    pub tables: Vec<AxiomTable>,
}

#[derive(Debug, Deserialize)]
pub(super) struct AxiomTable {
    pub fields: Vec<AxiomField>,
    pub columns: Vec<Vec<Value>>,
}

#[derive(Debug, Deserialize)]
pub(super) struct AxiomField {
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AxiomStatus {
    pub elapsed_time: u128,
    pub rows_examined: u128,
    pub rows_matched: u128,
    pub is_partial: bool,
    #[serde(default)]
    pub messages: Vec<Value>,
}

pub(super) fn decode_tabular_rows<T: DeserializeOwned>(
    tables: &[AxiomTable],
    query_id: &str,
    digest: &str,
    response_row_limit: u64,
) -> Result<Vec<T>, QueryboundError> {
    let [table] = tables else {
        return Err(QueryboundError::other(format!(
            "decode Axiom tabular response for query_id={query_id} digest={digest}: exactly one table required, received={}",
            tables.len()
        )));
    };
    if table.fields.len() != table.columns.len() {
        return Err(QueryboundError::other(format!(
            "decode Axiom tabular response for query_id={query_id} digest={digest}: fields={} columns={}",
            table.fields.len(),
            table.columns.len()
        )));
    }
    let mut field_names = BTreeSet::new();
    for field in &table.fields {
        if !field_names.insert(field.name.as_str()) {
            return Err(QueryboundError::other(format!(
                "decode Axiom tabular response for query_id={query_id} digest={digest}: duplicate field name {:?}",
                field.name
            )));
        }
    }
    let row_count = table.columns.first().map_or(0, Vec::len);
    if table.columns.iter().any(|column| column.len() != row_count) {
        return Err(QueryboundError::other(format!(
            "decode Axiom tabular response for query_id={query_id} digest={digest}: columns have different row counts"
        )));
    }
    let requested = u64::try_from(row_count).map_err(|error| {
        QueryboundError::other(format!(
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
                    QueryboundError::other(format!(
                        "decode Axiom tabular response for query_id={query_id} digest={digest}: field={:?} row={} missing",
                        field.name, row_index
                    ))
                })?;
                row.insert(field.name.clone(), value.clone());
            }
            serde_json::from_value(Value::Object(row)).map_err(|error| {
                QueryboundError::other(format!(
                    "decode Axiom tabular row for query_id={query_id} digest={digest} row={row_index}: {error}"
                ))
            })
        })
        .collect()
}

pub(super) fn axiom_body_read_error(
    error: &ureq::Error,
    query_id: &str,
    digest: &str,
    requested_at_least: u64,
) -> QueryboundError {
    if matches!(error, ureq::Error::BodyExceedsLimit(_)) {
        return axiom_response_limit_error(query_id, digest, requested_at_least);
    }
    if matches!(error, ureq::Error::Timeout(_)) {
        return ContractError::new(
            "backend_timeout",
            "$.backend",
            format!(
                "resource=Axiom response configured_limit_seconds={} requested=at_least_{} query_id={query_id} digest={digest}",
                AXIOM_REQUEST_TIMEOUT.as_secs(),
                AXIOM_REQUEST_TIMEOUT.as_secs()
            ),
        )
        .into();
    }
    QueryboundError::other(format!(
        "read Axiom response for query_id={query_id} digest={digest}: {error}"
    ))
}

pub(super) fn axiom_response_limit_error(
    query_id: &str,
    digest: &str,
    requested: u64,
) -> QueryboundError {
    ContractError::new(
        "backend_response_limit",
        "$.backend.response",
        format!(
            "resource=Axiom response body configured_limit={AXIOM_RESPONSE_BODY_LIMIT_BYTES} requested=at_least_{requested} query_id={query_id} digest={digest}"
        ),
    )
    .into()
}

pub(super) fn validate_axiom_status(
    status: &AxiomStatus,
    query_id: &str,
    digest: &str,
) -> Result<Vec<String>, QueryboundError> {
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
                    QueryboundError::other(format!(
                        "encode Axiom message for query_id={query_id} digest={digest}: {error}"
                    ))
                })
        })
        .collect()
}
