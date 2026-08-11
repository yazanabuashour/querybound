# Backends

## ClickHouse

The direct ClickHouse compiler uses typed query parameters, pushes tenant and
read-only policy before backend access, preserves null routes and `exact_high`
p95, and returns deterministic examples. The included ClickStack-style profile
and development fixture are synthetic.

Execution uses `QUERYBOUND_CLICKHOUSE_PASSWORD` plus `--clickhouse-url` and
`--clickhouse-user`. Plain HTTP is accepted only for a literal loopback address.
Redirects and environment proxies are disabled so credentials cannot follow a
different destination.

## Axiom

The direct Axiom compiler emits APL for the same normalized plan. Exact counts,
null routes, ordering, examples, half-open windows, and policy pushdown are
supported. Axiom's percentile is estimated, so p95 is `degraded` from
`exact_high` and rounded to the nearest integer nanosecond. Execution requires
`allow_degraded: true`.

Execution uses `QUERYBOUND_AXIOM_TOKEN` plus `--axiom-org-id`; neither value
belongs in the agent request. The executor uses Axiom's current tabular query
response, reconstructs typed rows only after validating its shape, and rejects a
successful response when it is partial or reports an unknown limiting message.
Axiom does not report sampling, so the result says so instead of claiming
completeness it cannot prove.

The included Axiom profiles use fictional dataset, tenant, and service values.
Operators should copy one and replace only the trusted physical mappings and
source for their deployment.
