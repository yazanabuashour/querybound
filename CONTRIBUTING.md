# Contributing to Querybound

Querybound favors small, direct changes that preserve its fail-closed semantic
and policy boundary.

## Set up

Install Rust 1.91.1, Git, Docker, and `jq`. Then run:

```sh
scripts/ci.sh
scripts/clickhouse-integration.sh
```

Changes to requests, schemas, catalogs, profiles, policies, normalized plans,
CLI JSON, or backend execution need successful and invalid, unsupported, or
policy-boundary regression coverage. Live-backend fidelity claims require the
corresponding live integration; mocks and frozen text are not substitutes.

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

## Pull requests

Explain the user-visible result, semantic and security implications, tests run,
and any CLI or JSON compatibility impact. Do not publish releases, create tags,
or modify external systems as part of a contribution. Report suspected
vulnerabilities through [SECURITY.md](SECURITY.md), not a public issue.

