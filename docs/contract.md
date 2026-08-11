# Supported contract

The current contract compares OpenTelemetry HTTP server request spans across a
baseline and candidate window. It supports:

- service and deployment-environment scope;
- an optional versioned HTTP method predicate;
- grouping by `http.route`, including a null group for missing routes;
- request count, error count, error rate, and p95 span duration;
- deterministic failed-trace examples ordered by duration descending and trace
  ID ascending;
- candidate error-rate ordering; and
- explicit group and per-group example limits.

Windows are half-open. Error rate is null when its denominator is zero. The
requested quantile method is `exact_high`. A backend must preserve those rules,
name a degradation, or report the operation as unsupported.

The JSON schemas live in [`schema/`](../schema), semantic catalogs in
[`catalog/`](../catalog), synthetic examples in [`examples/`](../examples), and
backend profiles in [`profiles/`](../profiles).

This is not a free-form telemetry language. New semantic slices require a real
investigation, a matched raw-tool control, and receipts showing that the typed
boundary prevents or exposes a material correctness, policy, or comprehension
failure.

