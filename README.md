# Querybound

Querybound gives coding agents one typed OpenTelemetry HTTP-span investigation
without giving them backend schema, credentials, or tenant authority.

> **Early access:** Querybound supports one deliberately narrow comparison.
> ClickHouse execution is exact. Axiom execution requires explicit permission
> for its degraded p95. Pre-1.0 command-line interface (CLI), JSON, and Rust
> contracts may change between releases.

## Install or build

Install the pinned v0.1.0-alpha.1 CLI release:

```sh
curl -fsSL https://github.com/yazanabuashour/querybound/releases/download/v0.1.0-alpha.1/install.sh | sh
```

Checksummed binaries support glibc Linux and macOS on x86-64 and Arm64 and
install to `~/.local/bin` by default.

To build the current unreleased source with the Rust toolchain pinned in
`rust-toolchain.toml`, run these
commands from a current source checkout:

```sh
cargo build --locked --release
install -m 755 target/release/querybound ~/.local/bin/querybound
```

## Run the CLI

The installed binary embeds its default request, catalog, profile, and policy:

```sh
querybound explain
```

Release assets do not contain the frozen fixture. The fixture verifier reads a
source checkout, so use the binary built from the current checkout before
relying on its fixture, examples, or expected results:

```sh
cargo build --locked --release
target/release/querybound fixture verify
target/release/querybound explain
```

The default request compares two half-open windows by HTTP route and explains
counts, errors, p95 duration, deterministic failed-trace examples, policy
injection, backend differences, and execution eligibility.

Supply each input separately:

```sh
querybound explain \
  --request request.json \
  --catalog catalog.json \
  --profile profile.json \
  --policy policy.json
```

Execute an eligible ClickHouse plan with runtime credentials kept outside every
JSON document:

```sh
QUERYBOUND_CLICKHOUSE_PASSWORD='...' querybound execute \
  --request request.json \
  --catalog catalog.json \
  --profile clickhouse-profile.json \
  --policy policy.json \
  --clickhouse-url https://clickhouse.example.test \
  --clickhouse-user readonly
```

Axiom uses `QUERYBOUND_AXIOM_TOKEN`, `--axiom-url`, and `--axiom-org-id`. See
[backend behavior and security](docs/backends.md) before execution.

## Embed the planner

The Rust planner library is an unreleased source API. The published
v0.1.0-alpha.1 tag predates both the library and this example. The crate has
`publish = false`, and release assets contain only the `querybound` binary, so
use a current local checkout rather than crates.io or the published tag.

Run the minimal Rust consumer after fixture verification:

```sh
cargo build --locked --release
target/release/querybound fixture verify
cargo run --locked --release --example explain
```

[`examples/explain.rs`](examples/explain.rs) constructs `JsonDocument` values
for the trusted catalog, backend profile, and runtime policy, creates a
`Planner`, and passes only the agent request to `Planner::prepare`. The returned
`PreparedQuery<'_>` serializes directly as the same versioned explanation used
by the CLI.

A local consumer can depend on the checkout:

```toml
[dependencies]
querybound = { path = "../querybound" }
```

`PreparedQuery::execute` accepts only a finite `ExecutionConfig::ClickHouse` or
`ExecutionConfig::Axiom`. The prepared value retains the exact validated backend
profile; callers cannot substitute a second same-kind profile during execution.
Endpoints, organization identifiers, users, passwords, and tokens belong only
in `ExecutionConfig`, never in the agent request or planner documents.

## Understand the authority boundary

Querybound keeps four inputs separate:

1. The **agent request** describes semantic intent: scope, windows, measures,
   ordering, examples, limits, and explicit degradation permission.
2. The **semantic catalog** defines the investigation's meaning.
3. The **backend profile** owns physical mappings and capability claims.
4. The trusted **runtime policy** owns tenant scope, read-only authority, and
   compiled-query disclosure.

Validation combines them before backend access. Unknown request fields,
unsupported versions, cross-version configuration, request-owned tenant scope,
non-read-only policy, unsupported semantics, and mismatched runtime backend
configuration fail closed. Direct compilers lower eligible plans to ClickHouse
SQL or Axiom APL; there is no plugin framework, optimizer, generic query
language, or backend fallback.

Every plan is `exact`, `degraded`, or `unsupported`, and every lost property is
named. The accepted request shape is intentionally fixed:

- v0 scopes the comparison by service and deployment environment; v1 adds a
  required, nonblank `http.request.method` predicate;
- groups are ordered only by candidate error rate descending; and
- the group limit and per-group example limit must both be positive.

See the [v0 schema](schema/query-v0.schema.json) and
[example](examples/request.json), or the [v1 schema](schema/query-v1.schema.json)
and [example](examples/request-v1.json), for the complete versioned request.
The semantic contract also preserves these rules:

- windows are half-open: start is inclusive and end is exclusive;
- missing `http.route` values form a null group;
- error rate is null when request count is zero;
- p95 uses the pinned `exact_high` quantile method unless an explicit backend
  degradation is accepted; and
- failed-trace examples are ordered by duration descending, then trace ID
  ascending, so selection is deterministic.

Querybound is not a free-form telemetry language. Read the synthetic
[receipts and tripwire rationale](docs/evidence.md), [security boundary](SECURITY.md),
and [contribution rules](CONTRIBUTING.md) before expanding it.
