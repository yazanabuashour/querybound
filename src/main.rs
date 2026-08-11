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
mod fixture;
mod load;
mod model;
mod validate;

#[cfg(test)]
mod tests;

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use serde::Serialize;

use crate::error::AppError;
use crate::explain::build_explain;
use crate::fixture::verify_fixture;
use crate::load::{
    load_catalog, load_catalog_bytes, load_policy, load_policy_bytes, load_profile,
    load_profile_bytes, load_request, load_request_bytes,
};

const DEFAULT_REQUEST: &[u8] = include_bytes!("../examples/request.json");
const DEFAULT_CATALOG: &[u8] = include_bytes!("../catalog/v0/catalog.json");
const DEFAULT_PROFILE: &[u8] = include_bytes!("../profiles/v0/clickhouse.json");
const DEFAULT_POLICY: &[u8] = include_bytes!("../policies/development-tenant-a.json");

#[derive(Debug, Parser)]
#[command(name = "querybound", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    Explain(ExplainArgs),
    /// Execute a supported direct backend plan; credentials come from backend-specific environment variables
    Execute(ExecuteArgs),
    Fixture {
        #[command(subcommand)]
        command: FixtureCommand,
    },
}

#[derive(Debug, Args)]
struct ExplainArgs {
    #[arg(long)]
    request: Option<PathBuf>,
    #[arg(long)]
    catalog: Option<PathBuf>,
    #[arg(long)]
    profile: Option<PathBuf>,
    #[arg(long)]
    policy: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct ExecuteArgs {
    #[arg(long)]
    request: Option<PathBuf>,
    #[arg(long)]
    catalog: Option<PathBuf>,
    #[arg(long)]
    profile: Option<PathBuf>,
    #[arg(long)]
    policy: Option<PathBuf>,
    #[arg(long, default_value = "http://127.0.0.1:8123")]
    clickhouse_url: String,
    #[arg(long, default_value = "default")]
    clickhouse_user: String,
    #[arg(long, default_value = "https://api.axiom.co")]
    axiom_url: String,
    #[arg(long)]
    axiom_org_id: Option<String>,
}

#[derive(Debug, Subcommand)]
enum FixtureCommand {
    Verify(FixtureArgs),
}

#[derive(Debug, Args)]
struct FixtureArgs {
    #[arg(long, default_value = ".")]
    root: PathBuf,
    #[arg(long, default_value = "fixtures/v0/manifest.json")]
    manifest: PathBuf,
}

fn main() -> ExitCode {
    match Cli::parse().run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            write_error(&error);
            ExitCode::FAILURE
        }
    }
}

impl Cli {
    fn run(self) -> Result<(), AppError> {
        match self.command {
            Command::Explain(args) => {
                let request = load_request_arg(args.request.as_deref())?;
                let catalog = load_catalog_arg(args.catalog.as_deref())?;
                let profile = load_profile_arg(args.profile.as_deref())?;
                let policy = load_policy_arg(args.policy.as_deref())?;
                let explain = build_explain(&request, &catalog, &profile, &policy)?;
                write_json(io::stdout().lock(), &explain)
            }
            Command::Execute(args) => {
                let request = load_request_arg(args.request.as_deref())?;
                let catalog = load_catalog_arg(args.catalog.as_deref())?;
                let profile = load_profile_arg(args.profile.as_deref())?;
                let policy = load_policy_arg(args.policy.as_deref())?;
                let explain = build_explain(&request, &catalog, &profile, &policy)?;
                if !explain.execution.eligible {
                    return Err(crate::error::ContractError::new(
                        "unsupported_execution",
                        "$.semantics.status",
                        format!(
                            "execution is not semantically eligible; status={:?} reason={:?}",
                            explain.semantics.status, explain.execution.reason
                        ),
                    )
                    .into());
                }
                let result = match profile.value.backend.kind.as_str() {
                    "clickhouse" => {
                        let password = optional_environment("QUERYBOUND_CLICKHOUSE_PASSWORD")?;
                        clickhouse::execute(
                            explain,
                            &profile.value,
                            &clickhouse::ClickHouseConfig {
                                endpoint: &args.clickhouse_url,
                                user: &args.clickhouse_user,
                                password: &password,
                            },
                        )?
                    }
                    "axiom" => {
                        let org_id = args.axiom_org_id.as_deref().ok_or_else(|| {
                            AppError::other("--axiom-org-id is required for Axiom execution")
                        })?;
                        let token = required_environment("QUERYBOUND_AXIOM_TOKEN")?;
                        axiom::execute(
                            explain,
                            &profile.value,
                            &axiom::AxiomConfig {
                                endpoint: &args.axiom_url,
                                org_id,
                                token: &token,
                            },
                        )?
                    }
                    _ => {
                        return Err(crate::error::ContractError::new(
                            "unsupported_execution",
                            "$.backend_profile.backend.kind",
                            format!(
                                "no direct executor for backend={:?}",
                                profile.value.backend.kind
                            ),
                        )
                        .into());
                    }
                };
                write_json(io::stdout().lock(), &result)
            }
            Command::Fixture {
                command: FixtureCommand::Verify(args),
            } => {
                let receipt = verify_fixture(&args.root, &args.manifest)?;
                write_json(io::stdout().lock(), &receipt)
            }
        }
    }
}

fn load_request_arg(
    path: Option<&std::path::Path>,
) -> Result<crate::model::Loaded<crate::model::Request>, AppError> {
    path.map_or_else(
        || load_request_bytes(DEFAULT_REQUEST, "<embedded default>"),
        load_request,
    )
}

fn load_catalog_arg(
    path: Option<&std::path::Path>,
) -> Result<crate::model::Loaded<crate::model::Catalog>, AppError> {
    path.map_or_else(
        || load_catalog_bytes(DEFAULT_CATALOG, "<embedded default>"),
        load_catalog,
    )
}

fn load_profile_arg(
    path: Option<&std::path::Path>,
) -> Result<crate::model::Loaded<crate::model::BackendProfile>, AppError> {
    path.map_or_else(
        || load_profile_bytes(DEFAULT_PROFILE, "<embedded default>"),
        load_profile,
    )
}

fn load_policy_arg(
    path: Option<&std::path::Path>,
) -> Result<crate::model::Loaded<crate::model::Policy>, AppError> {
    path.map_or_else(
        || load_policy_bytes(DEFAULT_POLICY, "<embedded default>"),
        load_policy,
    )
}

fn optional_environment(name: &str) -> Result<String, AppError> {
    match std::env::var(name) {
        Ok(value) => Ok(value),
        Err(std::env::VarError::NotPresent) => Ok(String::new()),
        Err(std::env::VarError::NotUnicode(_)) => Err(AppError::other(format!(
            "{name} must contain valid Unicode"
        ))),
    }
}

fn required_environment(name: &str) -> Result<String, AppError> {
    let value = optional_environment(name)?;
    if value.is_empty() {
        return Err(AppError::other(format!(
            "{name} is required for Axiom execution"
        )));
    }
    Ok(value)
}

fn write_json(mut writer: impl Write, value: &impl Serialize) -> Result<(), AppError> {
    serde_json::to_writer_pretty(&mut writer, value)
        .map_err(|error| AppError::other(format!("write JSON: {error}")))?;
    writeln!(writer).map_err(|error| AppError::other(format!("write JSON newline: {error}")))
}

fn write_error(error: &AppError) {
    #[derive(Serialize)]
    struct ErrorEnvelope<'a, T> {
        error: &'a T,
    }

    let mut stderr = io::stderr().lock();
    let result = match error {
        AppError::Contract(contract) => {
            serde_json::to_writer_pretty(&mut stderr, &ErrorEnvelope { error: contract })
        }
        AppError::Other(message) => {
            #[derive(Serialize)]
            struct InternalError<'a> {
                code: &'static str,
                message: &'a str,
            }
            serde_json::to_writer_pretty(
                &mut stderr,
                &ErrorEnvelope {
                    error: &InternalError {
                        code: "internal_error",
                        message,
                    },
                },
            )
        }
    };
    if result.is_ok() {
        let _ = writeln!(stderr);
    }
}
