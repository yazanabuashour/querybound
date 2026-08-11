# Evidence and limits

The public repository contains only synthetic fixtures. Real production query
results, correlation identifiers, topology, counts, timestamps, hashes, and
deployment receipts remain owner-private outside the repository.

The ClickHouse development fixture covers population exclusion, null routes,
counts, zero denominators, `exact_high` p95, deterministic examples, ordering,
truncation, overlapping windows, method scope, no-data behavior, read-only
identity, and compiled-query redaction. `scripts/clickhouse-integration.sh`
loads the fixture into the pinned ClickHouse image and compares the normalized
result exactly with the frozen expectation.

Operational tripwires are deliberately far beyond the controlled fixture:

| Resource | Tripwire | Receipt |
| --- | ---: | --- |
| ClickHouse request | 60 seconds | Two-query synthetic execution completed in at most 64,290,468 ns across the recorded hardening runs. |
| ClickHouse response body | 1,048,576 bytes | The two raw synthetic query responses totaled 1,318 bytes. |
| Axiom request and response | 60 seconds and 1,048,576 bytes | Sized from an owner-private controlled-backend receipt that is intentionally not published. |
| Decoded ClickHouse rows | Derived per query | The compiler uses the requested group/example limits plus one truncation probe row; no unrelated fixed row cap exists. |

Every reachable failure names the resource, configured limit, and requested or
at-least-observed amount. If healthy use reaches a tripwire, remeasure and update
both the limit and its receipt.

The project has one standing stop-loss: if a documented raw-query skill and
ordinary read-only tooling preserve policy, semantics, completeness, and
operator comprehension just as reliably, do not broaden Querybound.

