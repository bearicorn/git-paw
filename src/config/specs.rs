//! Spec scanning configuration.

use serde::{Deserialize, Serialize};

/// Spec scanning configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpecsConfig {
    /// Directory containing spec files (relative to repo root).
    pub dir: Option<String>,
    /// Spec format type: `"openspec"` or `"markdown"`.
    pub spec_type: Option<String>,
    /// How many Spec Kit features an all-specs launch takes at once
    /// (`[specs] wave`); unset means [`WaveMode::Feature`].
    pub wave: Option<WaveMode>,
}

impl SpecsConfig {
    /// The configured wave mode, or the default when unset.
    #[must_use]
    pub fn wave_mode(&self) -> WaveMode {
        self.wave.unwrap_or_default()
    }
}

/// How many Spec Kit features one all-specs launch takes:
/// `[specs] wave = "feature" | "all-features"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum WaveMode {
    /// Only the first feature, in directory order, with an open task.
    #[default]
    Feature,
    /// The current phase of every feature with an open task.
    AllFeatures,
}

impl<'de> Deserialize<'de> for WaveMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        match raw.as_str() {
            "feature" => Ok(Self::Feature),
            "all-features" => Ok(Self::AllFeatures),
            other => Err(serde::de::Error::custom(format!(
                "[specs] wave must be \"feature\" or \"all-features\", got {other:?}"
            ))),
        }
    }
}
