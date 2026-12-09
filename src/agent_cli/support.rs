//! The support matrix (`cli-support-matrix`): which worker-lifecycle steps
//! each roster CLI is verified for, at which version, and the tier that
//! follows.
//!
//! A row's tier is never written down: [`derive_tier`] computes it from the
//! step statuses, so the docs page and `git paw doctor` cannot drift from the
//! evidence.

use std::fmt;
use std::sync::LazyLock;

use regex::Regex;

use crate::static_regex::static_regex;

/// One of the twelve worker-lifecycle steps every CLI is assessed against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LifecycleStep {
    /// The binary is found on PATH and reports its version.
    Detection,
    /// The CLI launches with the flags git-paw renders for it.
    Launch,
    /// The launch gate reads the CLI as ready and handles its start-up dialogs.
    Readiness,
    /// The boot block arrives and the agent registers with the broker.
    BootBlock,
    /// Every permission-prompt form and its escalation target is recognised.
    PromptShapes,
    /// `sweep.sh approve` answers a prompt once and never grants durably.
    Approval,
    /// Typed input is seen as buffered and submits.
    SendSubmit,
    /// Each approval level launches as documented.
    NativeModes,
    /// A resumed worker keeps its conversation.
    Resume,
    /// A one-shot run reads stdin and exits.
    Headless,
    /// Exit and crash read as not alive.
    Exit,
    /// The session's token usage is read.
    Usage,
}

impl LifecycleStep {
    /// Every step, in matrix order. A [`SupportRow`]'s `steps` are indexed by
    /// this order.
    pub const ALL: [Self; 12] = [
        Self::Detection,
        Self::Launch,
        Self::Readiness,
        Self::BootBlock,
        Self::PromptShapes,
        Self::Approval,
        Self::SendSubmit,
        Self::NativeModes,
        Self::Resume,
        Self::Headless,
        Self::Exit,
        Self::Usage,
    ];

    /// The step's stable kebab-case id, as fixtures, docs and doctor name it.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Detection => "detection",
            Self::Launch => "launch",
            Self::Readiness => "readiness",
            Self::BootBlock => "boot-block",
            Self::PromptShapes => "prompt-shapes",
            Self::Approval => "approval",
            Self::SendSubmit => "send-submit",
            Self::NativeModes => "native-modes",
            Self::Resume => "resume",
            Self::Headless => "headless",
            Self::Exit => "exit",
            Self::Usage => "usage",
        }
    }

    /// The step with this id, or `None`.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|step| step.id() == id)
    }

    /// The step's position in [`LifecycleStep::ALL`].
    #[must_use]
    pub fn index(self) -> usize {
        self as usize
    }
}

impl fmt::Display for LifecycleStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

/// What a row records for one step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    /// Evidence at the row's version shows the step works.
    Verified,
    /// The step is known not to work as git-paw needs; the note says how.
    Gap(&'static str),
    /// Nobody has checked.
    Unverified,
}

impl StepStatus {
    /// The status word, as docs and doctor print it.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Gap(_) => "gap",
            Self::Unverified => "unverified",
        }
    }
}

/// How well git-paw supports a CLI, derived from its step statuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// Detection and launch verified, at least one other step unverified.
    LaunchOnly,
    /// Detection and launch verified, every other step verified or a gap.
    Supported,
    /// Every step verified.
    FirstClass,
}

impl Tier {
    /// The tier's word, as docs and doctor print it.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::FirstClass => "first-class",
            Self::Supported => "supported",
            Self::LaunchOnly => "launch-only",
        }
    }
}

impl fmt::Display for Tier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.word())
    }
}

/// One CLI's row in the support matrix, compiled into the binary on its
/// roster entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupportRow {
    /// The exact CLI version the statuses were verified against, or `None`
    /// before the CLI was audited.
    pub verified_version: Option<&'static str>,
    /// The date (`YYYY-MM-DD`) the statuses were verified on, or `None`.
    pub verified_on: Option<&'static str>,
    /// The arguments that make the CLI print its version.
    pub version_args: &'static [&'static str],
    /// One status per step, indexed by [`LifecycleStep::index`]. The array
    /// length makes the compiler reject a row that omits a step.
    pub steps: [StepStatus; 12],
}

impl SupportRow {
    /// A row nobody has audited: no version, every step unverified.
    pub const UNAUDITED: Self = Self {
        verified_version: None,
        verified_on: None,
        version_args: &["--version"],
        steps: [StepStatus::Unverified; 12],
    };

    /// The status this row records for `step`.
    #[must_use]
    pub fn status(&self, step: LifecycleStep) -> StepStatus {
        self.steps[step.index()]
    }
}

/// Derives a row's tier from its step statuses, or `None` when `detection`
/// or `launch` is not verified.
#[must_use]
pub fn derive_tier(row: &SupportRow) -> Option<Tier> {
    let floor = [LifecycleStep::Detection, LifecycleStep::Launch];
    if floor
        .iter()
        .any(|step| row.status(*step) != StepStatus::Verified)
    {
        return None;
    }
    if row.steps.iter().all(|s| *s == StepStatus::Verified) {
        Some(Tier::FirstClass)
    } else if row.steps.contains(&StepStatus::Unverified) {
        Some(Tier::LaunchOnly)
    } else {
        Some(Tier::Supported)
    }
}

/// What a step needs before it may be recorded `verified` (design D4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequiredEvidence {
    /// A reviewed fixture case that replays green, for what git-paw decides
    /// from recorded CLI output.
    pub fixture: bool,
    /// A dated attestation, for what only a live run shows.
    pub attestation: bool,
}

/// The evidence `step` needs. The one place the step → evidence map lives.
#[must_use]
pub fn required_evidence(step: LifecycleStep) -> RequiredEvidence {
    use LifecycleStep as S;
    let (fixture, attestation) = match step {
        S::Detection | S::Launch | S::PromptShapes | S::Approval | S::SendSubmit | S::Usage => {
            (true, false)
        }
        S::BootBlock => (false, true),
        S::Readiness | S::NativeModes | S::Resume | S::Headless | S::Exit => (true, true),
    };
    RequiredEvidence {
        fixture,
        attestation,
    }
}

static VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| static_regex(r"\d+\.\d+(\.\d+)?([-+.][0-9A-Za-z.-]+)?"));

/// The version a CLI's version banner names: the first match of
/// `MAJOR.MINOR[.PATCH][suffix]` on the banner's first non-empty line, or
/// `None` when that line names no version.
#[must_use]
pub fn parse_cli_version(banner: &str) -> Option<String> {
    let line = banner.lines().find(|line| !line.trim().is_empty())?;
    VERSION_RE.find(line).map(|m| m.as_str().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_with(overrides: &[(LifecycleStep, StepStatus)]) -> SupportRow {
        let mut row = SupportRow {
            steps: [StepStatus::Verified; 12],
            ..SupportRow::UNAUDITED
        };
        for (step, status) in overrides {
            row.steps[step.index()] = *status;
        }
        row
    }

    #[test]
    fn tiers_follow_the_step_statuses() {
        use LifecycleStep as S;
        let cases = [
            (row_with(&[]), Some(Tier::FirstClass)),
            (
                row_with(&[(S::Usage, StepStatus::Gap("no usage source"))]),
                Some(Tier::Supported),
            ),
            (
                row_with(&[(S::Resume, StepStatus::Unverified)]),
                Some(Tier::LaunchOnly),
            ),
            (
                row_with(&[(S::Launch, StepStatus::Gap("flags drift"))]),
                None,
            ),
            (row_with(&[(S::Detection, StepStatus::Unverified)]), None),
        ];
        for (row, expected) in cases {
            assert_eq!(derive_tier(&row), expected, "row {row:?}");
        }
    }

    #[test]
    fn an_unaudited_row_derives_no_tier() {
        assert_eq!(derive_tier(&SupportRow::UNAUDITED), None);
    }

    #[test]
    fn step_ids_round_trip_in_matrix_order() {
        for (i, step) in LifecycleStep::ALL.into_iter().enumerate() {
            assert_eq!(step.index(), i);
            assert_eq!(LifecycleStep::from_id(step.id()), Some(step));
        }
        assert_eq!(LifecycleStep::from_id("launching"), None);
    }

    #[test]
    fn boot_block_needs_only_an_attestation() {
        let e = required_evidence(LifecycleStep::BootBlock);
        assert!(!e.fixture && e.attestation);
        let e = required_evidence(LifecycleStep::PromptShapes);
        assert!(e.fixture && !e.attestation);
    }

    #[test]
    fn parse_cli_version_reads_the_first_banner_line() {
        let cases: &[(&str, Option<&str>)] = &[
            ("2.1.322", Some("2.1.322")),
            ("2.1.322 (Claude Code)", Some("2.1.322")),
            ("codex-cli 0.46.0\n", Some("0.46.0")),
            ("v1.4.0", Some("1.4.0")),
            ("opencode 2.1.2-beta.3", Some("2.1.2-beta.3")),
            ("1.4", Some("1.4")),
            ("\n\naider 0.86.1\nmodel: none\n9.9.9", Some("0.86.1")),
            ("usage: foo [options]\n1.2.3", None),
            ("", None),
        ];
        for (banner, expected) in cases {
            assert_eq!(
                parse_cli_version(banner).as_deref(),
                *expected,
                "banner {banner:?}"
            );
        }
    }
}
