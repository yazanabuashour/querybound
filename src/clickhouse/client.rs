use std::net::IpAddr;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;

use super::compiler::CompiledQuery;
use super::response::{decode_json_each_row, parse_summary, response_header};
use super::{CLICKHOUSE_REQUEST_TIMEOUT, CLICKHOUSE_RESPONSE_BODY_LIMIT_BYTES, ClickHouseConfig};
use crate::error::{ContractError, QueryboundError};
use crate::load::sha256;
use crate::model::ExecutedQuery;

#[derive(Debug)]
pub(super) struct QueryOutcome<T> {
    pub rows: Vec<T>,
    pub receipt: ExecutedQuery,
}

pub(super) struct ClickHouseClient<'a> {
    agent: ureq::Agent,
    config: &'a ClickHouseConfig<'a>,
}

impl<'a> ClickHouseClient<'a> {
    pub(super) fn new(config: &'a ClickHouseConfig<'a>) -> Result<Self, ContractError> {
        Self::new_with_timeout(config, CLICKHOUSE_REQUEST_TIMEOUT)
    }

    pub(super) fn new_with_timeout(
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

    pub(super) fn query<T: DeserializeOwned>(
        &self,
        query: &CompiledQuery,
        response_row_limit: u64,
    ) -> Result<QueryOutcome<T>, QueryboundError> {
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
            QueryboundError::other(format!(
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

pub(super) fn clickhouse_transport_error(
    error: &ureq::Error,
    query_id: &str,
    digest: &str,
) -> QueryboundError {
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
    QueryboundError::other(format!(
        "ClickHouse transport failed for query_id={query_id} digest={digest}: {error}"
    ))
}

pub(super) fn clickhouse_body_read_error(
    error: &ureq::Error,
    query_id: &str,
    digest: &str,
    requested_at_least: u64,
) -> QueryboundError {
    if matches!(error, ureq::Error::BodyExceedsLimit(_)) {
        return clickhouse_response_limit_error(query_id, digest, requested_at_least);
    }
    if matches!(error, ureq::Error::Timeout(_)) {
        return clickhouse_transport_error(error, query_id, digest);
    }
    QueryboundError::other(format!(
        "read ClickHouse response for query_id={query_id} digest={digest}: {error}"
    ))
}

fn clickhouse_response_limit_error(
    query_id: &str,
    digest: &str,
    requested: u64,
) -> QueryboundError {
    ContractError::new(
        "backend_response_limit",
        "$.backend.response",
        format!(
            "resource=ClickHouse response body configured_limit={CLICKHOUSE_RESPONSE_BODY_LIMIT_BYTES} requested=at_least_{requested} query_id={query_id} digest={digest}"
        ),
    )
    .into()
}

pub(super) fn validate_endpoint(endpoint: &str) -> Result<(), ContractError> {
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

fn query_digest(query: &CompiledQuery) -> Result<String, QueryboundError> {
    serde_json::to_vec(query)
        .map(|value| sha256(&value))
        .map_err(|error| {
            QueryboundError::other(format!("digest ClickHouse query {}: {error}", query.id))
        })
}
