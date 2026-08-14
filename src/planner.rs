use serde::{Serialize, Serializer};

use crate::axiom;
use crate::clickhouse;
use crate::error::{ContractError, QueryboundError};
use crate::explain::build_explain;
use crate::load::{load_catalog_bytes, load_policy_bytes, load_profile_bytes, load_request_bytes};
use crate::model::{BackendProfile, Catalog, Explain, Loaded, Policy, QueryResult};
use crate::validate::validate_planner_config;

/// JSON bytes paired with a source label used in diagnostics.
pub struct JsonDocument {
    bytes: Vec<u8>,
    source: String,
}

impl JsonDocument {
    /// Creates a document without assigning authority based on its source label.
    pub fn new(bytes: impl AsRef<[u8]>, source: impl Into<String>) -> Self {
        Self {
            bytes: bytes.as_ref().to_vec(),
            source: source.into(),
        }
    }

    fn into_parts(self) -> (Vec<u8>, String) {
        (self.bytes, self.source)
    }
}

/// Validated semantic catalog, backend profile, and runtime policy configuration.
pub struct Planner {
    catalog: Loaded<Catalog>,
    profile: Loaded<BackendProfile>,
    policy: Loaded<Policy>,
}

impl Planner {
    /// Validates separate semantic catalog, backend profile, and runtime policy documents.
    ///
    /// # Errors
    ///
    /// Returns a structured error when a document is invalid, incompatible, unsupported, or
    /// grants write access.
    pub fn new(
        catalog: JsonDocument,
        profile: JsonDocument,
        policy: JsonDocument,
    ) -> Result<Self, QueryboundError> {
        let (catalog_bytes, catalog_source) = catalog.into_parts();
        let (profile_bytes, profile_source) = profile.into_parts();
        let (policy_bytes, policy_source) = policy.into_parts();
        let catalog = load_catalog_bytes(&catalog_bytes, &catalog_source)?;
        let profile = load_profile_bytes(&profile_bytes, &profile_source)?;
        let policy = load_policy_bytes(&policy_bytes, &policy_source)?;
        validate_planner_config(&catalog.value, &profile.value, &policy.value)?;
        Ok(Self {
            catalog,
            profile,
            policy,
        })
    }

    /// Validates an agent request against this planner's trusted documents.
    ///
    /// # Errors
    ///
    /// Returns a structured error when the request is invalid, incompatible, or unsupported.
    pub fn prepare(&self, request: JsonDocument) -> Result<PreparedQuery<'_>, QueryboundError> {
        let (request_bytes, request_source) = request.into_parts();
        let request = load_request_bytes(&request_bytes, &request_source)?;
        let explain = build_explain(&request, &self.catalog, &self.profile, &self.policy)?;
        Ok(PreparedQuery {
            profile: &self.profile.value,
            explain,
        })
    }
}

/// A validated plan bound to the exact backend profile used to prepare it.
pub struct PreparedQuery<'profile> {
    profile: &'profile BackendProfile,
    explain: Explain,
}

impl PreparedQuery<'_> {
    /// Returns the backend kind selected by the validated profile.
    #[must_use]
    pub fn backend_kind(&self) -> &str {
        &self.profile.backend.kind
    }

    /// Checks semantic execution eligibility before a caller loads runtime credentials.
    ///
    /// # Errors
    ///
    /// Returns a structured error when the prepared semantics are not execution eligible.
    pub fn ensure_executable(&self) -> Result<(), QueryboundError> {
        if !self.explain.execution.eligible {
            return Err(ContractError::new(
                "unsupported_execution",
                "$.semantics.status",
                format!(
                    "execution is not semantically eligible; status={:?} reason={:?}",
                    self.explain.semantics.status, self.explain.execution.reason
                ),
            )
            .into());
        }
        if !self.explain.execution.implemented {
            return Err(ContractError::new(
                "unsupported_execution",
                "$.backend_profile.backend.kind",
                format!("no direct executor for backend={:?}", self.backend_kind()),
            )
            .into());
        }
        Ok(())
    }

    /// Executes with runtime configuration for the prepared backend.
    ///
    /// # Errors
    ///
    /// Returns a structured error before backend access when semantics are ineligible or the
    /// runtime backend does not match. Backend validation and transport failures are also returned.
    pub fn execute(self, config: ExecutionConfig<'_>) -> Result<ExecutionResult, QueryboundError> {
        self.ensure_executable()?;
        if self.backend_kind() != config.kind() {
            return Err(backend_mismatch(self.backend_kind(), config.kind()));
        }

        let Self { profile, explain } = self;
        match config {
            ExecutionConfig::ClickHouse {
                endpoint,
                user,
                password,
            } => clickhouse::execute(
                explain,
                profile,
                &clickhouse::ClickHouseConfig {
                    endpoint,
                    user,
                    password,
                },
            )
            .map(ExecutionResult),
            ExecutionConfig::Axiom {
                endpoint,
                organization_id,
                token,
            } => axiom::execute(
                explain,
                profile,
                &axiom::AxiomConfig {
                    endpoint,
                    org_id: organization_id,
                    token,
                },
            )
            .map(ExecutionResult),
        }
    }
}

impl Serialize for PreparedQuery<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.explain.serialize(serializer)
    }
}

/// Runtime endpoint and credentials for one supported direct backend.
#[derive(Clone, Copy)]
pub enum ExecutionConfig<'a> {
    /// `ClickHouse` Hypertext Transfer Protocol connection configuration.
    ClickHouse {
        endpoint: &'a str,
        user: &'a str,
        password: &'a str,
    },
    /// Axiom Application Programming Interface connection configuration.
    Axiom {
        endpoint: &'a str,
        organization_id: &'a str,
        token: &'a str,
    },
}

impl ExecutionConfig<'_> {
    const fn kind(&self) -> &'static str {
        match self {
            Self::ClickHouse { .. } => "clickhouse",
            Self::Axiom { .. } => "axiom",
        }
    }
}

/// A versioned backend result that serializes directly to the CLI result shape.
pub struct ExecutionResult(QueryResult);

impl Serialize for ExecutionResult {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.0.serialize(serializer)
    }
}

fn backend_mismatch(prepared: &str, configured: &str) -> QueryboundError {
    ContractError::new(
        "unsupported_backend",
        "$.backend_profile.backend.kind",
        format!("implemented={configured:?} requested={prepared:?}"),
    )
    .into()
}
