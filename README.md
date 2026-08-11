# Querybound

**Give coding agents one typed HTTP-span investigation without giving them
backend schema, credentials, or tenant authority.**

> **Early access:** Querybound supports one deliberately narrow comparison of
> OpenTelemetry HTTP server spans. ClickHouse execution is exact. Axiom
> execution is supported with an explicitly degraded p95. Pre-1.0 contracts may
> change between releases.

- **Portable intent:** the request names semantic fields, windows, measures,
  ordering, and examples—not tables or backend query text.
- **Trusted policy:** tenant scope, physical mappings, credentials, and query
  disclosure remain operator-owned inputs.
- **Visible differences:** every plan is `exact`, `degraded`, or `unsupported`,
  and execution returns query, completeness, truncation, and work receipts.

## Install

```sh
curl -fsSL https://github.com/yazanabuashour/querybound/releases/download/v0.1.0-alpha.1/install.sh | sh
```

Checksummed binaries support glibc Linux and macOS on x86-64 and Arm64. See
[Installation](docs/install.md) for pinned releases and source builds.

## Try it

```sh
querybound explain
```

The embedded synthetic example compares two half-open windows by HTTP route and
returns counts, errors, p95 duration, and deterministic failed-trace examples.
Use your own request, catalog, profile, and policy with file flags:

```sh
querybound explain \
  --request request.json \
  --catalog catalog.json \
  --profile profile.json \
  --policy policy.json
```

Execute an exact ClickHouse plan with credentials kept in trusted runtime
configuration:

```sh
QUERYBOUND_CLICKHOUSE_PASSWORD='...' querybound execute \
  --request request.json \
  --catalog catalog.json \
  --profile clickhouse-profile.json \
  --policy policy.json \
  --clickhouse-url https://clickhouse.example.test \
  --clickhouse-user readonly
```

The Axiom compiler and executor use the same request and result meaning, while
naming its estimated p95 and backend completeness behavior. See
[Backends](docs/backends.md).

## How it works

```text
agent request + trusted catalog/profile/policy
                    |
              normalized plan
                 /      \
        ClickHouse SQL   Axiom APL
                 \      /
          normalized result + receipts
```

Querybound is not a general observability query language. Expansion remains
evidence-driven; if a good skill plus raw tools preserves policy and semantics
just as reliably, the project stays narrow.

## Learn more

- [Architecture](docs/architecture.md)
- [Contract](docs/contract.md)
- [Evidence and limits](docs/evidence.md)
- [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [MIT License](LICENSE)
