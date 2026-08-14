mod config;
mod plan;
mod request;
mod result;

pub use self::config::*;
pub use self::plan::*;
pub use self::request::*;
pub use self::result::*;

pub const QUERY_VERSION: &str = "querybound-query/v0";
pub const QUERY_V1_VERSION: &str = "querybound-query/v1";
pub const PLAN_VERSION: &str = "querybound-plan/v0";
pub const PLAN_V1_VERSION: &str = "querybound-plan/v1";
pub const EXPLAIN_VERSION: &str = "querybound-explain/v0";
pub const AXIOM_EXPLAIN_VERSION: &str = "querybound-explain/v2";
pub const RESULT_VERSION: &str = "querybound-result/v0";
pub const AXIOM_RESULT_VERSION: &str = "querybound-result/v1";
pub const CATALOG_VERSION: &str = "querybound-catalog/v0";
pub const CATALOG_V1_VERSION: &str = "querybound-catalog/v1";
pub const PROFILE_VERSION: &str = "querybound-backend-profile/v0";
pub const POLICY_VERSION: &str = "querybound-policy/v0";
