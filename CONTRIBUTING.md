# Contributing to Querybound

Querybound favors small, direct changes that preserve its fail-closed semantic
and policy boundary.

## Check a change

Install the Rust toolchain pinned in `rust-toolchain.toml`, Git, Docker, `jq`,
and ShellCheck. Run:

```sh
scripts/ci.sh
scripts/clickhouse-integration.sh
```

The ClickHouse integration requires the pinned image to exist locally; the
script never pulls it. Changes to requests, schemas, catalogs, profiles,
policies, normalized plans, CLI JSON, or backend execution need successful and
invalid, unsupported, or policy-boundary regression coverage. Live-backend
fidelity claims require the corresponding live integration; mocks and frozen
text are not substitutes.

## Expand only with evidence

A new semantic slice requires a real investigation, a matched raw-tool control,
and receipts showing that the typed boundary prevents or exposes a material
correctness, policy, or comprehension failure. Keep the project narrow when a
documented raw-query skill and ordinary read-only tools preserve those
properties just as reliably.

Do not add a backend framework, generic query language, optimizer, compatibility
layer, or migration machinery without repeated concrete caller needs. Preserve
the request/catalog/profile/policy ownership boundary and name every degraded or
unsupported property.

## Protect private data

The public repository contains only code, documentation, and newly written
synthetic fixtures. Never commit:

- production telemetry, raw queries or results, trace/span IDs, route or
  service inventories, timestamps, counts, timings, response sizes, or hashes;
- private backend profiles, policies, dataset or tenant names, deployment
  revisions, credentials, tokens, environment files, or absolute home paths;
- archived prompts, agent transcripts, screenshots, or receipts from a private
  application; or
- sanitized derivatives that still fingerprint the private source.

Keep real investigations and their receipts in owner-private storage outside
the repository. Write the smallest fictional fixture from scratch when a
regression needs evidence.

## Maintain a release

Querybound is pre-1.0, so consumers should pin exact versions. The release tag
must match the Cargo package and installer versions and point to a commit on
`main`. The release workflow validates that exact revision, builds the four
supported platform binaries, smoke-tests the CLI, and assembles the binaries,
installer, license, and one `SHA256SUMS` file before publication.

## Submit a change

Explain the user-visible result, semantic and security implications, checks
run, and any CLI, JSON, or Rust compatibility impact. Do not publish releases,
create tags, or modify external systems as part of a contribution. Report
suspected vulnerabilities through [SECURITY.md](SECURITY.md), not a public
issue.
