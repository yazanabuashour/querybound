use std::net::IpAddr;
use std::time::Instant;

use serde::Serialize;
use serde::de::DeserializeOwned;

use super::response::{
    AxiomResponse, axiom_response_limit_error, decode_tabular_rows, validate_axiom_status,
};
use super::{
    AXIOM_REQUEST_TIMEOUT, AXIOM_RESPONSE_BODY_LIMIT_BYTES, AxiomConfig,
    response::axiom_body_read_error,
};
use crate::error::{ContractError, QueryboundError};
use crate::load::sha256;
use crate::model::{AxiomCompiledQuery, ExecutedQuery};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AxiomRequest<'a> {
    apl: &'a str,
    start_time: &'a str,
    end_time: &'a str,
}

pub(super) struct AxiomOutcome<T> {
    pub rows: Vec<T>,
    pub receipt: ExecutedQuery,
    pub warnings: Vec<String>,
}

pub(super) struct AxiomClient<'a> {
    agent: ureq::Agent,
    endpoint: String,
    config: &'a AxiomConfig<'a>,
}

impl<'a> AxiomClient<'a> {
    pub(super) fn new(config: &'a AxiomConfig<'a>) -> Result<Self, ContractError> {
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

    pub(super) fn query<T: DeserializeOwned>(
        &self,
        query: &AxiomCompiledQuery,
        receipt_id: &str,
        response_row_limit: u64,
    ) -> Result<AxiomOutcome<T>, QueryboundError> {
        let digest = axiom_query_digest(query)?;
        let body = serde_json::to_vec(&AxiomRequest {
            apl: &query.apl,
            start_time: &query.start_time,
            end_time: &query.end_time,
        })
        .map_err(|error| {
            QueryboundError::other(format!(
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
                QueryboundError::other(format!(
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
            .map_err(|error| axiom_body_read_error(&error, receipt_id, &digest, reader_limit))?;
        let response_bytes = u64::try_from(bytes.len()).map_err(|error| {
            QueryboundError::other(format!(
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
            QueryboundError::other(format!(
                "decode Axiom tabular response for query_id={receipt_id} digest={digest}: {error}"
            ))
        })?;
        if response.format != "tabular" {
            return Err(QueryboundError::other(format!(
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

pub(super) fn validate_axiom_endpoint(endpoint: &str) -> Result<(), ContractError> {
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

fn axiom_query_digest(query: &AxiomCompiledQuery) -> Result<String, QueryboundError> {
    serde_json::to_vec(query)
        .map(|value| sha256(&value))
        .map_err(|error| {
            QueryboundError::other(format!("digest Axiom query {}: {error}", query.id))
        })
}
