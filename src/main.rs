use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use querybound::{ExecutionConfig, JsonDocument, Planner, PreparedQuery};
use serde::Serialize;

use crate::fixture::verify_fixture;

mod fixture;

const DEFAULT_REQUEST: &[u8] = include_bytes!("../examples/request.json");
const DEFAULT_CATALOG: &[u8] = include_bytes!("../catalog/v0/catalog.json");
const DEFAULT_PROFILE: &[u8] = include_bytes!("../profiles/v0/clickhouse.json");
const DEFAULT_POLICY: &[u8] = include_bytes!("../policies/development-tenant-a.json");

#[derive(Debug)]
struct CliError {
    code: &'static str,
    path: Option<String>,
    message: String,
}

impl CliError {
    fn internal(message: impl Into<String>) -> Self {
        Self {
            code: "internal_error",
            path: None,
            message: message.into(),
        }
    }

    fn contract(code: &'static str, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code,
            path: Some(path.into()),
            message: message.into(),
        }
    }
}

impl From<querybound::QueryboundError> for CliError {
    fn from(error: querybound::QueryboundError) -> Self {
        Self {
            code: error.code(),
            path: error.path().map(str::to_owned),
            message: error.message().to_owned(),
        }
    }
}

#[derive(Debug, Parser)]
#[command(name = "querybound", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    Explain(DocumentArgs),
    /// Execute a supported direct backend plan; credentials come from backend-specific environment variables
    Execute(ExecuteArgs),
    Fixture {
        #[command(subcommand)]
        command: FixtureCommand,
    },
}

#[derive(Debug, Args)]
struct DocumentArgs {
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
    #[command(flatten)]
    documents: DocumentArgs,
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

struct Documents {
    request: JsonDocument,
    catalog: JsonDocument,
    profile: JsonDocument,
    policy: JsonDocument,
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
    fn run(self) -> Result<(), CliError> {
        match self.command {
            Command::Explain(args) => {
                let documents = load_documents(&args)?;
                let planner = Planner::new(documents.catalog, documents.profile, documents.policy)?;
                let prepared = planner.prepare(documents.request)?;
                write_json(io::stdout().lock(), &prepared)
            }
            Command::Execute(args) => execute(&args),
            Command::Fixture {
                command: FixtureCommand::Verify(args),
            } => {
                let receipt = verify_fixture(&args.root, &args.manifest)?;
                write_json(io::stdout().lock(), &receipt)
            }
        }
    }
}

fn execute(args: &ExecuteArgs) -> Result<(), CliError> {
    let documents = load_documents(&args.documents)?;
    let planner = Planner::new(documents.catalog, documents.profile, documents.policy)?;
    let prepared = planner.prepare(documents.request)?;
    prepared.ensure_executable()?;
    let result = match prepared.backend_kind() {
        "clickhouse" => execute_clickhouse(prepared, args)?,
        "axiom" => execute_axiom(prepared, args)?,
        backend => {
            return Err(CliError::internal(format!(
                "executable planner returned unknown backend kind: {backend:?}"
            )));
        }
    };
    write_json(io::stdout().lock(), &result)
}

fn execute_clickhouse(
    prepared: PreparedQuery<'_>,
    args: &ExecuteArgs,
) -> Result<querybound::ExecutionResult, CliError> {
    let password = optional_environment("QUERYBOUND_CLICKHOUSE_PASSWORD")?;
    Ok(prepared.execute(ExecutionConfig::ClickHouse {
        endpoint: &args.clickhouse_url,
        user: &args.clickhouse_user,
        password: &password,
    })?)
}

fn execute_axiom(
    prepared: PreparedQuery<'_>,
    args: &ExecuteArgs,
) -> Result<querybound::ExecutionResult, CliError> {
    let organization_id = args
        .axiom_org_id
        .as_deref()
        .ok_or_else(|| CliError::internal("--axiom-org-id is required for Axiom execution"))?;
    let token = required_environment("QUERYBOUND_AXIOM_TOKEN")?;
    Ok(prepared.execute(ExecutionConfig::Axiom {
        endpoint: &args.axiom_url,
        organization_id,
        token: &token,
    })?)
}

fn load_documents(args: &DocumentArgs) -> Result<Documents, CliError> {
    Ok(Documents {
        request: load_document(args.request.as_deref(), DEFAULT_REQUEST, "request")?,
        catalog: load_document(args.catalog.as_deref(), DEFAULT_CATALOG, "catalog")?,
        profile: load_document(args.profile.as_deref(), DEFAULT_PROFILE, "backend profile")?,
        policy: load_document(args.policy.as_deref(), DEFAULT_POLICY, "policy")?,
    })
}

fn load_document(
    path: Option<&Path>,
    embedded: &[u8],
    kind: &str,
) -> Result<JsonDocument, CliError> {
    path.map_or_else(
        || Ok(JsonDocument::new(embedded, "<embedded default>")),
        |path| {
            fs::read(path)
                .map(|data| JsonDocument::new(data, path.display().to_string()))
                .map_err(|error| {
                    CliError::internal(format!("read {kind} {}: {error}", path.display()))
                })
        },
    )
}

fn optional_environment(name: &str) -> Result<String, CliError> {
    match std::env::var(name) {
        Ok(value) => Ok(value),
        Err(std::env::VarError::NotPresent) => Ok(String::new()),
        Err(std::env::VarError::NotUnicode(_)) => Err(CliError::internal(format!(
            "{name} must contain valid Unicode"
        ))),
    }
}

fn required_environment(name: &str) -> Result<String, CliError> {
    let value = optional_environment(name)?;
    if value.is_empty() {
        return Err(CliError::internal(format!(
            "{name} is required for Axiom execution"
        )));
    }
    Ok(value)
}

fn write_json(mut writer: impl Write, value: &impl Serialize) -> Result<(), CliError> {
    serde_json::to_writer_pretty(&mut writer, value)
        .map_err(|error| CliError::internal(format!("write JSON: {error}")))?;
    writeln!(writer).map_err(|error| CliError::internal(format!("write JSON newline: {error}")))
}

fn write_error(error: &CliError) {
    #[derive(Serialize)]
    struct Envelope<'a> {
        error: Body<'a>,
    }

    #[derive(Serialize)]
    struct Body<'a> {
        code: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<&'a str>,
        message: &'a str,
    }

    let envelope = Envelope {
        error: Body {
            code: error.code,
            path: error.path.as_deref(),
            message: &error.message,
        },
    };
    let mut stderr = io::stderr().lock();
    if serde_json::to_writer_pretty(&mut stderr, &envelope).is_ok() {
        drop(writeln!(stderr));
    }
}
