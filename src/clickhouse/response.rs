use serde::de::DeserializeOwned;

use crate::error::{ContractError, QueryboundError};

pub(super) fn decode_json_each_row<T: DeserializeOwned>(
    bytes: &[u8],
    query_id: &str,
    digest: &str,
    response_row_limit: u64,
) -> Result<Vec<T>, QueryboundError> {
    let mut rows = Vec::new();
    for (line_index, line) in bytes.split(|byte| *byte == b'\n').enumerate() {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let requested = u64::try_from(rows.len())
            .map_err(|error| {
                QueryboundError::other(format!(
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
            QueryboundError::other(format!(
                "decode ClickHouse JSONEachRow for query_id={query_id} digest={digest} line={}: {error}",
                line_index.saturating_add(1)
            ))
        })?);
    }
    Ok(rows)
}

pub(super) fn response_header<T>(response: &ureq::http::Response<T>, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned)
}

pub(super) fn parse_summary(
    summary: Option<&str>,
    query_id: &str,
) -> Result<(Option<u128>, Option<u128>), QueryboundError> {
    let Some(summary) = summary else {
        return Ok((None, None));
    };
    let value: serde_json::Value = serde_json::from_str(summary).map_err(|error| {
        QueryboundError::other(format!(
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
) -> Result<Option<u128>, QueryboundError> {
    let Some(value) = summary.get(field) else {
        return Ok(None);
    };
    let parsed = if let serde_json::Value::String(value) = value {
        value.parse::<u128>()
    } else if let serde_json::Value::Number(value) = value {
        value.to_string().parse::<u128>()
    } else {
        return Err(QueryboundError::other(format!(
            "decode X-ClickHouse-Summary field={field:?} for query_id={query_id}: integer required"
        )));
    };
    parsed.map(Some).map_err(|error| {
        QueryboundError::other(format!(
            "decode X-ClickHouse-Summary field={field:?} for query_id={query_id}: {error}"
        ))
    })
}
