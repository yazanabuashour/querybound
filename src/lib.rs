#![cfg_attr(
    test,
    expect(
        clippy::indexing_slicing,
        clippy::panic_in_result_fn,
        reason = "unit tests return Result for setup while assertions and fixture indexing report failures"
    )
)]

mod axiom;
mod clickhouse;
mod error;
mod explain;
mod load;
mod model;
mod planner;
mod validate;

#[cfg(test)]
mod tests;

pub use error::QueryboundError;
pub use planner::{ExecutionConfig, ExecutionResult, JsonDocument, Planner, PreparedQuery};
