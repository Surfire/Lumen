//! Inline calculator and unit-conversion evaluator.

/// Evaluated calculation or unit conversion result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalcResult {
    pub display: String,
    pub copy_value: String,
    pub detail: Option<String>,
}

/// Evaluates an arithmetic expression or unit conversion query when applicable.
pub fn evaluate(query: &str) -> Option<CalcResult> {
    let _ = query;
    None
}
