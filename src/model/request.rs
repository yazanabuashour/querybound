use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub schema_version: String,
    pub from: Source,
    pub scope: Scope,
    #[serde(default)]
    pub r#where: Option<RequestPredicate>,
    pub compare: Comparison,
    pub group_by: Vec<String>,
    pub measures: Vec<Measure>,
    pub examples: Examples,
    pub order_by: Vec<Order>,
    pub limit: RequestedLimit,
    pub allow_degraded: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestPredicate {
    #[serde(rename = "http.request.method")]
    pub http_request_method: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub signal: String,
    pub semantic_type: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    #[serde(rename = "service.name")]
    pub service_name: String,
    #[serde(rename = "deployment.environment.name")]
    pub environment: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    pub baseline: TimeWindow,
    pub candidate: TimeWindow,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeWindow {
    pub start: String,
    pub end: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct RequestedLimit(pub u64);

impl<'de> Deserialize<'de> for RequestedLimit {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let number = serde_json::Number::deserialize(deserializer)?;
        let requested = number.to_string();
        requested.parse::<u64>().map(Self).map_err(|error| {
            serde::de::Error::custom(format_args!(
                "resource=requested result count configured_limit={} requested={requested}: positive base-10 integer required: {error}",
                u64::MAX
            ))
        })
    }
}

#[derive(Debug)]
pub enum Measure {
    Id(String),
    Quantile(QuantileMeasure),
}

impl<'de> Deserialize<'de> for Measure {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        if let serde_json::Value::String(id) = value {
            Ok(Self::Id(id))
        } else {
            serde_json::from_value(value)
                .map(Self::Quantile)
                .map_err(serde::de::Error::custom)
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuantileMeasure {
    pub operation: String,
    pub field: String,
    pub quantile: f64,
    #[serde(rename = "as")]
    pub alias: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Examples {
    pub relation: String,
    pub r#where: ExamplePredicate,
    pub selection: Vec<ExampleSelection>,
    pub per_group: RequestedLimit,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExamplePredicate {
    #[serde(rename = "request.outcome")]
    pub outcome: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExampleSelection {
    pub field: String,
    pub direction: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    pub field: String,
    pub direction: String,
}

impl fmt::Display for RequestedLimit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}
