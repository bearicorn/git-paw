//! `git paw finish` configuration (`[finish]`).

use serde::{Deserialize, Serialize};

/// How `git paw finish` integrates a branch that the target cannot
/// fast-forward to.
///
/// The serde wire values are `"ff-only"` and `"merge-commit"`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum FinishStrategy {
    /// Fast-forward only; a diverged branch is refused. The default.
    #[default]
    FfOnly,
    /// Fast-forward when possible, otherwise create a merge commit.
    MergeCommit,
}

impl FinishStrategy {
    /// The wire spelling (`"ff-only"` / `"merge-commit"`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FfOnly => "ff-only",
            Self::MergeCommit => "merge-commit",
        }
    }
}

/// `[finish]` table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FinishConfig {
    /// The merge policy; `None` (absent) resolves to [`FinishStrategy::FfOnly`].
    pub strategy: Option<FinishStrategy>,
}
