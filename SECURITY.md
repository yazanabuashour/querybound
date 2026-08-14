# Security policy

## Supported versions

Security fixes are applied to the latest release and the default branch.

## Report a vulnerability privately

Use the repository's **Report a vulnerability** button to open a private GitHub
Security Advisory. Include the affected version or commit, reproduction steps,
impact, and the smallest newly written synthetic reproduction possible.

Do not open a public issue for an undisclosed vulnerability. Do not attach
credentials, production telemetry, query results, correlation identifiers,
private profiles or policies, or hashes and aggregates derived from private
data.

## Security boundary

Querybound keeps agent requests separate from the trusted semantic catalog,
tenant policy, backend profile, endpoints, and credentials. A prepared query
retains the exact validated profile rather than accepting a second
caller-supplied profile. Runtime endpoints and credentials enter only through
the selected backend's execution configuration.

Querybound rejects unknown request fields, non-read-only policy, unsupported or
mismatched execution, unsafe endpoint forms, redirects, partial Axiom results,
and backend responses that exceed visible time, byte, or semantic row
tripwires. Compiled mappings and queries are redacted from output when policy
forbids disclosure.

Querybound does not authenticate callers, provision backend permissions,
manage secrets, validate the truth of operator-authored mappings, or sandbox an
untrusted backend. The invoking process retains the permissions of its user.
Operators remain responsible for least-privilege backend credentials, network
trust, telemetry retention, and authorization around request and result files.

An `exact` result means the backend profile and executor preserve the declared
query semantics. It does not prove that instrumentation is complete or that the
underlying telemetry is correct.

