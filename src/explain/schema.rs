use crate::model::{ExpectedResultSchema, ResultField};

pub(super) fn expected_result_schema() -> ExpectedResultSchema {
    let mut fields = vec![ResultField {
        name: "http.route".to_owned(),
        field_type: "string",
        nullable: true,
        unit: None,
    }];
    for window in ["baseline", "candidate"] {
        fields.extend([
            result_field(format!("{window}.request_count"), "count", false, None),
            result_field(format!("{window}.error_count"), "count", false, None),
            result_field(format!("{window}.error_rate"), "ratio", true, None),
            result_field(
                format!("{window}.duration_p95_ns"),
                "duration",
                true,
                Some("ns"),
            ),
        ]);
    }
    fields.extend([
        result_field(
            "failed_trace_examples.baseline".to_owned(),
            "list<trace_reference>",
            false,
            None,
        ),
        result_field(
            "failed_trace_examples.candidate".to_owned(),
            "list<trace_reference>",
            false,
            None,
        ),
    ]);
    ExpectedResultSchema {
        fields,
        notes: vec![
            "windows are half-open: start is inclusive and end is exclusive",
            "the request.count value for the null http.route group is the missing-route count",
            "error rate is null when request count is zero",
        ],
    }
}

const fn result_field(
    name: String,
    field_type: &'static str,
    nullable: bool,
    unit: Option<&'static str>,
) -> ResultField {
    ResultField {
        name,
        field_type,
        nullable,
        unit,
    }
}
