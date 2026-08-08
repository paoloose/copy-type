//! Deterministic conversion from clipboard text to platform-neutral logical actions.

mod canonicalize;
mod compile;
mod override_rules;

pub use canonicalize::canonicalize_line_endings;
pub use compile::{CompiledPlan, PlanError, WarningAnalysis, analyze_warnings, compile};
pub use override_rules::{DEFAULT_NEWLINE_RULE_ID, DEFAULT_TAB_RULE_ID, OverrideRule};
