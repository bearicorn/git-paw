//! Spec scanning configuration.

/// Spec scanning configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpecsConfig {
    /// Directory containing spec files (relative to repo root).
    pub dir: Option<String>,
    /// Spec format type: `"openspec"` or `"markdown"`.
    pub spec_type: Option<String>,
}
