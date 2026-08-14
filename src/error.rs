use std::fmt;

use thiserror::Error as ThisError;

/// A validation, compatibility, policy, or backend failure.
#[derive(Debug)]
pub struct QueryboundError {
    code: &'static str,
    path: Option<String>,
    message: String,
}

impl QueryboundError {
    /// Returns the stable machine-readable error code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        self.code
    }

    /// Returns the JSON path associated with the failure, when one exists.
    #[must_use]
    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// Returns the human-readable failure detail.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    pub(crate) fn other(message: impl Into<String>) -> Self {
        Self {
            code: "internal_error",
            path: None,
            message: message.into(),
        }
    }
}

impl fmt::Display for QueryboundError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(path) = &self.path {
            write!(formatter, "{} at {path}: {}", self.code, self.message)
        } else {
            self.message.fmt(formatter)
        }
    }
}

impl std::error::Error for QueryboundError {}

#[derive(Debug, ThisError)]
#[error("{code} at {path}: {message}")]
pub struct ContractError {
    pub code: &'static str,
    pub path: String,
    pub message: String,
}

impl ContractError {
    pub fn new(code: &'static str, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code,
            path: path.into(),
            message: message.into(),
        }
    }
}

impl From<ContractError> for QueryboundError {
    fn from(error: ContractError) -> Self {
        Self {
            code: error.code,
            path: Some(error.path),
            message: error.message,
        }
    }
}
