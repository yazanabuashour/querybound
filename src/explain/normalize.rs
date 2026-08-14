use chrono::{DateTime, SecondsFormat, Utc};

use crate::model::{
    Catalog, Grouping, PLAN_V1_VERSION, PLAN_VERSION, Plan, PlanExamples, PlanMeasure, PlanWindow,
    Policy, Predicate, QUERY_V1_VERSION, Request,
};
use crate::validate::REQUIRED_CAPABILITIES;

pub(super) fn normalize(request: &Request, catalog: &Catalog, policy: &Policy) -> Plan {
    Plan {
        plan_version: if request.schema_version == QUERY_V1_VERSION {
            PLAN_V1_VERSION
        } else {
            PLAN_VERSION
        },
        source_type: catalog.source_type.id.clone(),
        windows: vec![
            PlanWindow {
                id: "baseline",
                start: normalize_time(&request.compare.baseline.start),
                end: normalize_time(&request.compare.baseline.end),
            },
            PlanWindow {
                id: "candidate",
                start: normalize_time(&request.compare.candidate.start),
                end: normalize_time(&request.compare.candidate.end),
            },
        ],
        predicates: normalize_predicates(request, catalog, policy),
        grouping: vec![Grouping {
            field: "http.route",
            missing: "null",
        }],
        measures: normalize_measures(catalog),
        examples: PlanExamples {
            relation: "trace",
            predicate: Predicate {
                field: "span.status".to_owned(),
                operation: "eq".to_owned(),
                value: "error".to_owned(),
                origin: String::new(),
            },
            selection: request.examples.selection.clone(),
            per_group: request.examples.per_group,
        },
        order_by: request.order_by.clone(),
        limit: request.limit,
        required_capabilities: REQUIRED_CAPABILITIES.to_vec(),
    }
}

fn normalize_predicates(request: &Request, catalog: &Catalog, policy: &Policy) -> Vec<Predicate> {
    let mut predicates = vec![
        Predicate {
            field: catalog.source_type.classification.field.clone(),
            operation: catalog.source_type.classification.operation.clone(),
            value: catalog.source_type.classification.value.clone(),
            origin: "semantic_catalog".to_owned(),
        },
        Predicate {
            field: "service.name".to_owned(),
            operation: "eq".to_owned(),
            value: request.scope.service_name.clone(),
            origin: "request".to_owned(),
        },
        Predicate {
            field: "deployment.environment.name".to_owned(),
            operation: "eq".to_owned(),
            value: request.scope.environment.clone(),
            origin: "request".to_owned(),
        },
    ];
    if let Some(predicate) = &request.r#where {
        predicates.push(Predicate {
            field: "http.request.method".to_owned(),
            operation: "eq".to_owned(),
            value: predicate.http_request_method.clone(),
            origin: "request".to_owned(),
        });
    }
    predicates.push(Predicate {
        field: policy.tenant_scope.field.clone(),
        operation: policy.tenant_scope.operation.clone(),
        value: policy.tenant_scope.value.clone(),
        origin: "policy".to_owned(),
    });
    predicates
}

fn normalize_measures(catalog: &Catalog) -> Vec<PlanMeasure> {
    vec![
        PlanMeasure {
            id: "request_count",
            operation: "count",
            field: None,
            quantile: None,
            quantile_method: None,
            predicate: None,
            numerator: None,
            denominator: None,
            zero_denominator: None,
            result_type: "count",
            unit: None,
        },
        PlanMeasure {
            id: "error_count",
            operation: "count_where",
            field: None,
            quantile: None,
            quantile_method: None,
            predicate: Some(Predicate {
                field: "span.status".to_owned(),
                operation: "eq".to_owned(),
                value: "error".to_owned(),
                origin: String::new(),
            }),
            numerator: None,
            denominator: None,
            zero_denominator: None,
            result_type: "count",
            unit: None,
        },
        PlanMeasure {
            id: "error_rate",
            operation: "divide",
            field: None,
            quantile: None,
            quantile_method: None,
            predicate: None,
            numerator: Some("error_count"),
            denominator: Some("request_count"),
            zero_denominator: Some("null"),
            result_type: "ratio",
            unit: None,
        },
        PlanMeasure {
            id: "duration_p95",
            operation: "quantile",
            field: Some("span.duration"),
            quantile: Some(0.95),
            quantile_method: catalog
                .quantile_methods
                .first()
                .map(|method| method.id.clone()),
            predicate: None,
            numerator: None,
            denominator: None,
            zero_denominator: None,
            result_type: "duration",
            unit: Some("ns"),
        },
    ]
}

fn normalize_time(value: &str) -> String {
    DateTime::parse_from_rfc3339(value).map_or_else(
        |_| value.to_owned(),
        |timestamp| {
            timestamp
                .with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::AutoSi, true)
        },
    )
}
