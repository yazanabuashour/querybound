use std::time::Duration;

mod client;
mod compiler;
mod execution;
mod response;
mod result;

pub use self::compiler::compile;
pub use self::execution::execute;

const REDACTED: &str = "<redacted by policy>";
// Owner-private controlled-backend receipts support these public tripwires.
const AXIOM_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const AXIOM_RESPONSE_BODY_LIMIT_BYTES: u64 = 1_048_576;

pub struct AxiomConfig<'a> {
    pub endpoint: &'a str,
    pub org_id: &'a str,
    pub token: &'a str,
}

#[cfg(test)]
use self::client::validate_axiom_endpoint;
#[cfg(test)]
use self::compiler::{RouteBinding, compile_example_query};
#[cfg(test)]
use self::response::{
    AxiomResponse, AxiomStatus, AxiomTable, axiom_body_read_error, decode_tabular_rows,
    validate_axiom_status,
};
#[cfg(test)]
use self::result::{AggregateRow, ExampleRow};

#[cfg(test)]
#[path = "axiom/tests.rs"]
mod tests;
