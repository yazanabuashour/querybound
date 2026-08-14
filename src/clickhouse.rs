use std::time::Duration;

mod client;
mod compiler;
mod execution;
mod response;
mod result;

pub use self::execution::execute;

// Synthetic development receipt: the two-query fixture completed in 64,290,468 ns.
const CLICKHOUSE_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
// The controlled fixture response is measured by scripts/clickhouse-integration.sh.
const CLICKHOUSE_RESPONSE_BODY_LIMIT_BYTES: u64 = 1_048_576;

pub struct ClickHouseConfig<'a> {
    pub endpoint: &'a str,
    pub user: &'a str,
    pub password: &'a str,
}

#[cfg(test)]
use self::client::{
    ClickHouseClient, clickhouse_body_read_error, clickhouse_transport_error, validate_endpoint,
};
#[cfg(test)]
use self::compiler::{CompiledQuery, compile};
#[cfg(test)]
use self::execution::clickhouse_string_array;
#[cfg(test)]
use self::response::decode_json_each_row;

#[cfg(test)]
#[path = "clickhouse/tests.rs"]
mod tests;
