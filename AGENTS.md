<!-- querybound-policy: 1 -->
# Querybound Project Rules

## Project And Code Map

Querybound is a Rust command-line tool and library for one typed OpenTelemetry
HTTP-span window comparison. It keeps agent intent separate from trusted
catalog, backend profile, and tenant policy, then explains or directly executes
a fail-closed ClickHouse or Axiom plan.

- `src/main.rs` owns the CLI, embedded defaults, document loading, and runtime
  credential handoff. `src/planner.rs` exposes the library boundary.
- `src/load.rs`, `src/model/`, `src/validate/`, and `src/explain/` parse and
  digest versioned documents, validate authority and semantics, normalize the
  plan, and produce the explanation contract.
- `src/clickhouse/` and `src/axiom/` contain direct compilers, guarded HTTP
  clients, response decoders, result assembly, and backend tests.
- `catalog/`, `profiles/`, `policies/`, `schema/`, and `examples/` hold the
  versioned contract documents and embedded defaults.
- `fixtures/v0/` is the frozen synthetic experiment. `src/fixture.rs` verifies
  its identity; `scripts/ci.sh` and `scripts/clickhouse-integration.sh` run the
  local contract and live synthetic-backend gates.
- `README.md` is the primary user and architecture guide. `docs/backends.md`
  defines backend execution and security behavior.

## Fixture Identity And Privacy

- Treat `fixtures/v0/manifest.json` and `fixtures/v0/manifest.sha256` as the
  synthetic fixture identity. Run `querybound fixture verify` before
  relying on a fixture, profile, catalog, policy, example, or raw-query
  baseline.
- Do not silently edit a frozen file. Any intentional correction must
  update its manifest entry and manifest digest, explain why the experiment
  identity changed, and preserve dependent evidence when appropriate.
- Do not invent live-backend timings, scanned bytes, repair turns, completeness,
  or equivalence receipts. Record unavailable measurements as unavailable.
- Never add production telemetry, identifiers, routes, services, timestamps,
  counts, timings, hashes, backend mappings, deployment revisions, credentials,
  personal paths, or private application receipts. Use newly written synthetic
  fixtures; keep real evidence owner-private outside the repository.

## Configuration And Contracts

- Keep backend compilers direct. Do not add a plugin framework, optimizer,
  compatibility layer, generic query language, or migration system without a
  concrete repeated use case.
- CLI JSON is a versioned transport contract, not serialized internal state.
  Reject unknown request fields and unsupported versions. Keep the request free
  of tables, indexes, backend query text, physical fallback fields, tenant
  authority, and credentials.
- The semantic catalog owns meaning. Backend profiles own physical mappings and
  capability claims. Effective policy is trusted runtime configuration, never
  agent request data.
- Every compilation result is `exact`, `degraded`, or `unsupported`. Name every
  lost or unavailable property. Never silently fall back to a different
  quantile, population, missing-value rule, ordering, scope, or correlation.
- Preserve half-open windows, null missing routes, null zero-denominator rates,
  the pinned `exact_high` quantile method, and deterministic example ordering
  unless a new versioned contract explicitly replaces them.
- Every reachable limit failure must identify the resource, configured limit,
  and requested amount. Do not add operational tripwires without a measured
  receipt beyond healthy behavior.
- Read-only and tenant policy must be enforced before backend access. Physical
  mappings and compiled queries follow disclosure policy.

## Verification

- Run `scripts/ci.sh` for the complete local Rust and contract sequence used at
  checkpoints.
- Request/schema, catalog, profile, policy, normalized-plan, explain-output, or
  CLI changes need happy-path and invalid, unsupported, or policy-boundary
  regression coverage.
- Frozen-fixture changes need manifest verification plus focused validation of
  the affected expected population, aggregates, ordering, or exclusions.
- Live ClickHouse or Axiom fidelity claims require the corresponding live
  integration. Frozen text baselines and mocks are not substitutes.
- During a checkpoint review, request `api-compat` for CLI, JSON, config,
  schema, or generated-output contracts and `security` for policy, tenant,
  disclosure, filesystem, or backend-query boundaries. Otherwise request no
  focused extras. If checkpoint tooling is unavailable, report the entire
  checkpoint review as blocked, including any required focused review.
