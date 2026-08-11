# Architecture

Querybound has four inputs with deliberately different authority:

1. The agent request describes semantic intent.
2. The catalog defines the meaning of the supported investigation.
3. The backend profile maps semantic fields to a physical telemetry layout and
   declares capability differences.
4. The policy supplies tenant scope, read-only authority, and query-disclosure
   rules.

Validation combines those inputs into a normalized plan before backend access.
Two direct compilers lower that plan to ClickHouse SQL or Axiom APL. There is no
plugin framework, optimizer, generic filter language, or backend fallback.

The request cannot carry credentials, tenant identity, source names, physical
fields, or backend query text. Unsupported semantics fail before execution.
Degraded execution requires explicit request permission. Results preserve the
normalized semantics, policy and profile digests, backend work receipts,
completeness, approximation, sampling, and truncation state.

