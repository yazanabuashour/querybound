use chrono::DateTime;

use super::contract;
use crate::error::ContractError;

pub(super) fn validate_window(
    id: &str,
    window: &crate::model::TimeWindow,
) -> Result<(), ContractError> {
    let start = DateTime::parse_from_rfc3339(&window.start).map_err(|error| {
        contract(
            "invalid_time_window",
            format!("$.compare.{id}.start"),
            format!("RFC3339 timestamp required: {error}"),
        )
    })?;
    let end = DateTime::parse_from_rfc3339(&window.end).map_err(|error| {
        contract(
            "invalid_time_window",
            format!("$.compare.{id}.end"),
            format!("RFC3339 timestamp required: {error}"),
        )
    })?;
    if start >= end {
        return Err(contract(
            "invalid_time_window",
            format!("$.compare.{id}"),
            format!(
                "half-open window requires start < end; start={:?} end={:?}",
                window.start, window.end
            ),
        ));
    }
    Ok(())
}
