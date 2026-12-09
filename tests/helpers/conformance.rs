//! Per-CLI conformance fixtures (`cli-support-matrix`): the manifest format,
//! its loader, and the offline replay through git-paw's own decisions.
//!
//! A fixture set lives at `<root>/<binary>/<version>/`: a `manifest.toml`
//! and the `.txt` case files it names. Replay needs no CLI binary, no
//! terminal multiplexer and no network: a `screen` case is read with
//! [`read_surface`] under the CLI's no-config profile, a `text` case by its
//! step's decision, and a `process` case by the liveness rule.
//!
//! Included with `#[path = "helpers/conformance.rs"] mod conformance;`.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use git_paw::agent_cli::{CliFamily, LifecycleStep, parse_cli_version, usage};
use git_paw::config::{CompiledPromptProfile, SESSION_ID_PLACEHOLDER};
use git_paw::surface_reading::{READING_KEYS, SurfaceReading, read_surface};
use git_paw::tmux::is_live_agent_process;

/// The only manifest format this loader reads.
pub const FORMAT: u32 = 1;
/// What `{{WORKTREE_ROOT}}` becomes on replay.
pub const REPLAY_WORKTREE: &str = "/tmp/paw-fixture/worktree";
/// What `{{HOME}}` becomes on replay.
pub const REPLAY_HOME: &str = "/tmp/paw-fixture/home";

/// The committed fixture root, `tests/fixtures/clis`.
#[must_use]
pub fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/clis")
}

/// One `manifest.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Always [`FORMAT`].
    pub format: u32,
    /// The CLI binary, equal to the grandparent directory's name.
    pub cli: String,
    /// The CLI version, equal to the directory's name.
    pub version: String,
    /// The date the cases were captured.
    pub captured_on: String,
    /// The foreground process name of the running CLI, replayed through the
    /// liveness rule: it must read as alive.
    pub process_name: Option<String>,
    /// The cases.
    #[serde(default, rename = "case")]
    pub cases: Vec<Case>,
    /// The attestations.
    #[serde(default, rename = "attestation")]
    pub attestations: Vec<Attestation>,
}

/// How a case file is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaseKind {
    /// A rendered screen, read with `read_surface`.
    Screen,
    /// CLI text output (a banner, help text, a usage artifact), read by the
    /// step's decision.
    Text,
    /// A foreground process name, read with the liveness rule.
    Process,
}

/// One `[[case]]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    /// Kebab-case name, unique in the manifest.
    pub name: String,
    /// The lifecycle step id the case is evidence for.
    pub step: String,
    /// How the file is read.
    pub kind: CaseKind,
    /// The case file, a plain name in the manifest's directory.
    pub file: String,
    /// Whether a maintainer confirmed `expect` is correct and the capture
    /// holds no secret.
    pub reviewed: bool,
    /// The readings asserted; absent keys are not asserted.
    #[serde(default)]
    pub expect: toml::Table,
    /// A note naming the gap when the case records correct behaviour that
    /// git-paw does not yet show: the case must fail.
    pub known_gap: Option<String>,
}

/// One `[[attestation]]`: a dated record of what only a live run shows.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attestation {
    /// The lifecycle step id.
    pub step: String,
    /// What happened.
    pub outcome: String,
    /// How it was checked.
    pub note: String,
    /// The date (`YYYY-MM-DD`).
    pub attested_on: String,
}

/// A loaded fixture directory.
#[derive(Debug, Clone)]
pub struct FixtureSet {
    /// The directory.
    pub dir: PathBuf,
    /// Its manifest.
    pub manifest: Manifest,
    /// Case file name → content.
    pub files: BTreeMap<String, String>,
}

impl FixtureSet {
    /// `<cli>/<version>`, for messages.
    #[must_use]
    pub fn label(&self) -> String {
        format!("{}/{}", self.manifest.cli, self.manifest.version)
    }

    /// The content of `case`'s file with placeholders substituted.
    #[must_use]
    pub fn case_text(&self, case: &Case) -> String {
        self.files
            .get(&case.file)
            .map(|t| substitute_placeholders(t))
            .unwrap_or_default()
    }
}

/// Replaces the capture placeholders with their replay paths.
#[must_use]
pub fn substitute_placeholders(text: &str) -> String {
    text.replace("{{WORKTREE_ROOT}}", REPLAY_WORKTREE)
        .replace("{{HOME}}", REPLAY_HOME)
}

fn is_kebab(name: &str) -> bool {
    !name.is_empty()
        && name.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

/// Loads and validates one fixture directory.
///
/// # Errors
///
/// A message naming the manifest and what is wrong: unparsable or unknown
/// keys, a wrong `format`, a `cli` or `version` that does not match the
/// directory, an unknown step id, a bad or duplicate case name, a missing
/// case file, or a case file no entry names.
pub fn load_fixture_set(dir: &Path) -> Result<FixtureSet, String> {
    let manifest_path = dir.join("manifest.toml");
    let where_ = manifest_path.display().to_string();
    let text = fs::read_to_string(&manifest_path).map_err(|e| format!("{where_}: {e}"))?;
    let manifest: Manifest = toml::from_str(&text).map_err(|e| format!("{where_}: {e}"))?;
    if manifest.format != FORMAT {
        return Err(format!(
            "{where_}: format {} is not supported (expected {FORMAT})",
            manifest.format
        ));
    }
    let dir_version = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let dir_cli = dir
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if manifest.cli != dir_cli {
        return Err(format!(
            "{where_}: cli '{}' does not match its directory '{dir_cli}'",
            manifest.cli
        ));
    }
    if manifest.version != dir_version {
        return Err(format!(
            "{where_}: version '{}' does not match its directory '{dir_version}'",
            manifest.version
        ));
    }
    let mut names = BTreeSet::new();
    let mut files = BTreeMap::new();
    for case in &manifest.cases {
        if LifecycleStep::from_id(&case.step).is_none() {
            return Err(format!(
                "{where_}: case '{}' has unknown step id '{}'",
                case.name, case.step
            ));
        }
        if !is_kebab(&case.name) || !names.insert(case.name.clone()) {
            return Err(format!(
                "{where_}: case name '{}' is not kebab-case or is repeated",
                case.name
            ));
        }
        if case.file.contains('/') || case.file.contains('\\') || case.file.starts_with('.') {
            return Err(format!(
                "{where_}: case '{}' names file '{}' outside its directory",
                case.name, case.file
            ));
        }
        let content = fs::read_to_string(dir.join(&case.file)).map_err(|e| {
            format!(
                "{where_}: case '{}' names missing file '{}': {e}",
                case.name, case.file
            )
        })?;
        files.insert(case.file.clone(), content);
    }
    for att in &manifest.attestations {
        if LifecycleStep::from_id(&att.step).is_none() {
            return Err(format!(
                "{where_}: attestation has unknown step id '{}'",
                att.step
            ));
        }
    }
    let entries = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name != "manifest.toml" && !files.contains_key(&name) {
            return Err(format!(
                "{}: orphan file '{name}' is named by no manifest entry",
                dir.display()
            ));
        }
    }
    Ok(FixtureSet {
        dir: dir.to_path_buf(),
        manifest,
        files,
    })
}

/// Every `<root>/<binary>/<version>/` directory, sorted.
#[must_use]
pub fn fixture_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let Ok(clis) = fs::read_dir(root) else {
        return dirs;
    };
    for cli in clis.flatten().filter(|e| e.path().is_dir()) {
        if let Ok(versions) = fs::read_dir(cli.path()) {
            dirs.extend(versions.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
        }
    }
    dirs.sort();
    dirs
}

/// Loads every fixture set under `root`.
///
/// # Errors
///
/// Every load failure, one message each.
pub fn load_all(root: &Path) -> Result<Vec<FixtureSet>, Vec<String>> {
    let mut sets = Vec::new();
    let mut errors = Vec::new();
    for dir in fixture_dirs(root) {
        match load_fixture_set(&dir) {
            Ok(set) => sets.push(set),
            Err(e) => errors.push(e),
        }
    }
    if errors.is_empty() {
        Ok(sets)
    } else {
        Err(errors)
    }
}

/// The family `cli` resolves with no user configuration.
#[must_use]
pub fn family_of(cli: &str) -> CliFamily {
    CliFamily::of_known(cli).unwrap_or(CliFamily::Generic)
}

/// The compiled prompt-shape profile `cli` resolves with no configuration.
#[must_use]
pub fn profile_of(cli: &str) -> CompiledPromptProfile {
    CompiledPromptProfile::compile(family_of(cli).provider().prompt_profile().clone())
        .expect("a provider's built-in profile compiles")
}

/// Reads a `screen` capture as the CLI's no-config record would.
#[must_use]
pub fn read_screen(cli: &str, tail: &str) -> SurfaceReading {
    read_surface(tail, &profile_of(cli), family_of(cli))
}

/// The flag tokens a provider renders for `step`, each of which must appear
/// in the CLI's help text at the recorded version: every `-` token and each
/// source's leading word (a subcommand such as `exec`). Values and
/// placeholders are dropped.
#[must_use]
pub fn rendered_tokens(family: CliFamily, step: LifecycleStep) -> Vec<String> {
    use git_paw::config::ApprovalLevel;
    let p = family.provider();
    let mut sources: Vec<&str> = Vec::new();
    match step {
        LifecycleStep::Launch => {
            for level in [
                ApprovalLevel::Manual,
                ApprovalLevel::AcceptEdits,
                ApprovalLevel::Auto,
                ApprovalLevel::FullAuto,
            ] {
                sources.push(p.approval_flags(level));
            }
            sources.push(p.operator_isolation().args());
        }
        LifecycleStep::NativeModes => sources.extend(p.native_sandbox_args()),
        LifecycleStep::Resume => {
            sources.extend(p.session_id_args());
            sources.extend(p.resume_args());
        }
        LifecycleStep::Headless => sources.extend(p.headless_args()),
        _ => {}
    }
    // The flags themselves, and a leading subcommand (`exec`), must appear
    // in the help text; a flag's value (`auto`, `project,local`) need not.
    let mut tokens: Vec<String> = sources
        .iter()
        .flat_map(|s| {
            s.split_whitespace()
                .enumerate()
                .filter(|(i, t)| *i == 0 || t.starts_with('-'))
                .map(|(_, t)| t)
        })
        .filter(|t| *t != SESSION_ID_PLACEHOLDER)
        .map(str::to_string)
        .collect();
    tokens.sort();
    tokens.dedup();
    tokens
}

/// The usage parser of `family` over a recorded artifact, or `None` when the
/// family declares no usage source.
fn parse_usage(family: CliFamily, artifact: &str) -> Option<usage::UsageReport> {
    match family {
        CliFamily::Claude => Some(usage::parse_claude_transcripts(&[artifact])),
        _ => None,
    }
}

/// git-paw's readings of one case, keyed like `expect`.
///
/// # Errors
///
/// When the case's step has no text decision.
pub fn readings(set: &FixtureSet, case: &Case) -> Result<BTreeMap<String, String>, String> {
    let cli = &set.manifest.cli;
    let text = set.case_text(case);
    let step = LifecycleStep::from_id(&case.step).expect("validated at load");
    let mut out = BTreeMap::new();
    match case.kind {
        CaseKind::Screen => {
            let reading = read_screen(cli, &text);
            for key in READING_KEYS {
                out.insert((*key).to_string(), reading.value(key).expect("known key"));
            }
        }
        CaseKind::Process => {
            out.insert(
                "alive".to_string(),
                is_live_agent_process(text.trim()).to_string(),
            );
        }
        CaseKind::Text => match step {
            LifecycleStep::Detection => {
                out.insert(
                    "version".to_string(),
                    parse_cli_version(&text).unwrap_or_else(|| "none".to_string()),
                );
            }
            LifecycleStep::Launch
            | LifecycleStep::NativeModes
            | LifecycleStep::Resume
            | LifecycleStep::Headless => {
                let missing: Vec<String> = rendered_tokens(family_of(cli), step)
                    .into_iter()
                    .filter(|t| !text.contains(t.as_str()))
                    .collect();
                out.insert(
                    "flags".to_string(),
                    if missing.is_empty() {
                        "present".to_string()
                    } else {
                        format!("missing: {}", missing.join(", "))
                    },
                );
            }
            LifecycleStep::Usage => {
                let value = match parse_usage(family_of(cli), &text) {
                    Some(usage::UsageReport::Known(t)) => t.tokens().to_string(),
                    Some(usage::UsageReport::Unknown(_)) => "unknown".to_string(),
                    None => "no-source".to_string(),
                };
                out.insert("usage_tokens".to_string(), value);
            }
            other => {
                return Err(format!(
                    "{}: case '{}' is a text case for step '{other}', which has no text decision",
                    set.label(),
                    case.name
                ));
            }
        },
    }
    Ok(out)
}

/// A TOML `expect` value as the string a reading is compared with.
fn expect_string(value: &toml::Value) -> String {
    match value {
        toml::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Every `expect` key whose value differs from git-paw's reading, as
/// messages naming the fixture, the key, the expected and actual values.
///
/// # Errors
///
/// When the case cannot be read at all.
pub fn mismatches(set: &FixtureSet, case: &Case) -> Result<Vec<String>, String> {
    let got = readings(set, case)?;
    let mut out = Vec::new();
    for (key, want) in &case.expect {
        let want = expect_string(want);
        match got.get(key) {
            Some(actual) if *actual == want => {}
            Some(actual) => out.push(format!(
                "{}: case '{}' key '{key}': expected '{want}', got '{actual}'",
                set.label(),
                case.name
            )),
            None => out.push(format!(
                "{}: case '{}' asserts unknown key '{key}'",
                set.label(),
                case.name
            )),
        }
    }
    Ok(out)
}

/// Judges one fixture set: every failure the conformance suite reports.
///
/// - an unreviewed case fails;
/// - a reviewed case fails on any mismatch;
/// - a `known_gap` case fails when it matches (the gap must be cleared);
/// - a `process_name` that does not read as alive fails.
#[must_use]
pub fn judge(set: &FixtureSet) -> Vec<String> {
    let mut failures = Vec::new();
    if let Some(name) = &set.manifest.process_name
        && !is_live_agent_process(name)
    {
        failures.push(format!(
            "{}: process_name '{name}' reads as not alive",
            set.label()
        ));
    }
    for case in &set.manifest.cases {
        if !case.reviewed {
            failures.push(format!(
                "{}: case '{}' is unreviewed (reviewed = false)",
                set.label(),
                case.name
            ));
            continue;
        }
        let found = match mismatches(set, case) {
            Ok(found) => found,
            Err(e) => {
                failures.push(e);
                continue;
            }
        };
        match (&case.known_gap, found.is_empty()) {
            (Some(gap), true) => failures.push(format!(
                "{}: known-gap case '{}' now passes ({gap}); clear its known_gap",
                set.label(),
                case.name
            )),
            (Some(_), false) | (None, true) => {}
            (None, false) => failures.extend(found),
        }
    }
    failures
}

/// Formats failures for an assertion message.
#[must_use]
pub fn report(failures: &[String]) -> String {
    let mut out = String::new();
    for f in failures {
        let _ = writeln!(out, "  - {f}");
    }
    out
}

// ---------------------------------------------------------------------------
// Evidence and floor checks over the support matrix (design D4, D11)
// ---------------------------------------------------------------------------

use git_paw::agent_cli::{
    DEFAULT_DIALOG_MARKERS, OperatorIsolation, StepStatus, SupportRow, derive_tier,
    required_evidence,
};
use git_paw::cli_setup::facts::{CliSetupFacts, SetupItem};

/// One support-matrix row as the checks read it.
#[derive(Debug, Clone, Copy)]
pub struct MatrixRow<'a> {
    /// The binary name.
    pub name: &'a str,
    /// The family it resolves.
    pub family: CliFamily,
    /// Its row.
    pub row: SupportRow,
}

/// The compiled roster's rows.
#[must_use]
pub fn roster_rows() -> Vec<MatrixRow<'static>> {
    git_paw::agent_cli::ROSTER
        .iter()
        .map(|e| MatrixRow {
            name: e.name,
            family: e.family,
            row: e.support,
        })
        .collect()
}

/// The fixture set of `cli` at `version`, if loaded.
fn set_of<'s>(sets: &'s [FixtureSet], cli: &str, version: &str) -> Option<&'s FixtureSet> {
    sets.iter()
        .find(|s| s.manifest.cli == cli && s.manifest.version == version)
}

/// The step, evidence and version rules: every row states every step; a gap
/// has a note; a verified step has its fixture and attestation at the row's
/// version and no known gap; a recorded version has a fixture set.
#[must_use]
pub fn row_failures(rows: &[MatrixRow<'_>], sets: &[FixtureSet]) -> Vec<String> {
    let mut out = Vec::new();
    for r in rows {
        if r.row.steps.len() != LifecycleStep::ALL.len() {
            out.push(format!("{}: the row does not state every step", r.name));
        }
        let set = r.row.verified_version.and_then(|v| set_of(sets, r.name, v));
        if let Some(v) = r.row.verified_version
            && set.is_none()
        {
            out.push(format!(
                "{}: recorded version {v} has no fixture directory tests/fixtures/clis/{}/{v}/",
                r.name, r.name
            ));
        }
        for step in LifecycleStep::ALL {
            match r.row.status(step) {
                StepStatus::Gap(note) if note.trim().is_empty() => {
                    out.push(format!("{}: step '{step}' is a gap without a note", r.name));
                }
                StepStatus::Verified => {
                    let need = required_evidence(step);
                    let cases: Vec<&Case> = set
                        .map(|s| {
                            s.manifest
                                .cases
                                .iter()
                                .filter(|c| c.step == step.id())
                                .collect()
                        })
                        .unwrap_or_default();
                    if need.fixture && !cases.iter().any(|c| c.reviewed && c.known_gap.is_none()) {
                        out.push(format!(
                            "{}: step '{step}' is verified without a reviewed fixture case",
                            r.name
                        ));
                    }
                    let attested = set.is_some_and(|s| {
                        s.manifest.attestations.iter().any(|a| a.step == step.id())
                    });
                    if need.attestation && !attested {
                        out.push(format!(
                            "{}: step '{step}' is verified without an attestation",
                            r.name
                        ));
                    }
                    if cases.iter().any(|c| c.known_gap.is_some()) {
                        out.push(format!(
                            "{}: step '{step}' is verified but has a known-gap case",
                            r.name
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// The floor: every row derives at least launch-only.
#[must_use]
pub fn floor_failures(rows: &[MatrixRow<'_>]) -> Vec<String> {
    rows.iter()
        .filter(|r| derive_tier(&r.row).is_none())
        .map(|r| {
            format!(
                "{}: below the floor (detection and launch must be verified), so it must leave \
                 the roster",
                r.name
            )
        })
        .collect()
}

/// Every built-in datum `family` carries, with the step it serves (D11).
/// Restrict-only deny lists are exempt.
#[must_use]
pub fn builtin_data(cli: &str, family: CliFamily) -> Vec<(&'static str, LifecycleStep)> {
    use git_paw::config::{ApprovalLevel, claude_prompt_profile};
    let p = family.provider();
    let own = family == CliFamily::Claude;
    let mut data = Vec::new();
    if [
        ApprovalLevel::Manual,
        ApprovalLevel::AcceptEdits,
        ApprovalLevel::Auto,
        ApprovalLevel::FullAuto,
    ]
    .iter()
    .any(|l| !p.approval_flags(*l).is_empty())
    {
        data.push(("approval flags", LifecycleStep::Launch));
    }
    if p.operator_isolation() != OperatorIsolation::NONE {
        data.push(("operator isolation", LifecycleStep::Launch));
    }
    if p.session_id_args().is_some() || p.resume_args().is_some() {
        data.push(("session-id and resume args", LifecycleStep::Resume));
    }
    let tmp = std::env::temp_dir();
    let query = usage::UsageQuery {
        cli_id: cli,
        session_id: "00000000-0000-0000-0000-000000000000",
        worktree_path: &tmp,
        config_dir: Some(&tmp),
        cache: None,
    };
    if p.conversation_exists(&query).is_some() {
        data.push(("conversation lookup", LifecycleStep::Resume));
    }
    if p.headless_args().is_some() {
        data.push(("headless args", LifecycleStep::Headless));
    }
    if own || p.prompt_profile() != claude_prompt_profile() {
        data.push(("prompt profile", LifecycleStep::PromptShapes));
    }
    if own
        || p.dialog_markers() != DEFAULT_DIALOG_MARKERS
        || !p.notice_markers().is_empty()
        || !p.blocking_markers().is_empty()
    {
        data.push(("start-up dialogs", LifecycleStep::Readiness));
    }
    if p.native_sandbox_args().is_some() {
        data.push(("native sandbox", LifecycleStep::NativeModes));
    }
    if p.mode_markers().is_some() {
        data.push(("mode markers", LifecycleStep::NativeModes));
    }
    if p.usage(&query) != usage::UsageReport::Unknown(usage::no_source_reason(cli)) {
        data.push(("usage", LifecycleStep::Usage));
    }
    data
}

/// No built-in datum for a step the row records as unverified.
#[must_use]
pub fn datum_failures(rows: &[MatrixRow<'_>]) -> Vec<String> {
    let mut out = Vec::new();
    for r in rows {
        for (datum, step) in builtin_data(r.name, r.family) {
            if r.row.status(step) == StepStatus::Unverified {
                out.push(format!(
                    "{}: built-in {datum} ships but step '{step}' is unverified",
                    r.name
                ));
            }
        }
    }
    out
}

/// The step a setup-cli item serves.
#[must_use]
pub fn setup_item_step(item: SetupItem) -> LifecycleStep {
    match item {
        SetupItem::Allowlist | SetupItem::Hooks => LifecycleStep::NativeModes,
        SetupItem::Trust => LifecycleStep::Readiness,
    }
}

/// A setup-cli row marked verified needs every declared item's step verified.
#[must_use]
pub fn setup_failures(rows: &[MatrixRow<'_>], setup: &[CliSetupFacts]) -> Vec<String> {
    let mut out = Vec::new();
    for facts in setup.iter().filter(|f| f.verified) {
        let row = rows.iter().find(|r| r.name == facts.identity);
        for item in facts.items {
            let step = setup_item_step(*item);
            if row.is_none_or(|r| r.row.status(step) != StepStatus::Verified) {
                out.push(format!(
                    "{}: setup-cli row is verified but its {} item's step '{step}' is not",
                    facts.identity,
                    item.as_str()
                ));
            }
        }
    }
    out
}

/// Every marker literal in `family`'s own profile, dialogs and mode
/// markers, with the field it comes from. A family borrowing the embedded
/// default contributes none; Claude's family owns that default.
#[must_use]
pub fn own_literals(family: CliFamily) -> Vec<(&'static str, String)> {
    use git_paw::config::claude_prompt_profile;
    let p = family.provider();
    let own = family == CliFamily::Claude;
    let mut out = Vec::new();
    let profile = p.prompt_profile();
    if own || profile != claude_prompt_profile() {
        for (field, list) in [
            ("readiness_markers", &profile.readiness_markers),
            ("approval_markers", &profile.approval_markers),
            ("live_prompt_markers", &profile.live_prompt_markers),
            ("mid_response_markers", &profile.mid_response_markers),
            ("cli_unavailable_markers", &profile.cli_unavailable_markers),
            ("input_sigils", &profile.input_sigils),
        ] {
            out.extend(list.iter().map(|m| (field, m.clone())));
        }
    }
    if own || p.dialog_markers() != DEFAULT_DIALOG_MARKERS {
        out.extend(
            p.dialog_markers()
                .iter()
                .map(|d| ("dialogs", d.heading.to_string())),
        );
    }
    out.extend(
        p.notice_markers()
            .iter()
            .map(|n| ("notices", n.heading.to_string())),
    );
    out.extend(
        p.blocking_markers()
            .iter()
            .map(|b| ("blocking dialogs", b.heading.to_string())),
    );
    if let Some(modes) = p.mode_markers() {
        out.push(("mode markers", modes.auto.to_string()));
        out.extend(
            modes
                .others
                .iter()
                .map(|m| ("mode markers", m.phrase.to_string())),
        );
    }
    out
}

/// Every own literal appears in a reviewed `screen` case at the row's
/// version (case-insensitively, as markers are matched).
#[must_use]
pub fn literal_failures(rows: &[MatrixRow<'_>], sets: &[FixtureSet]) -> Vec<String> {
    let mut out = Vec::new();
    for r in rows {
        let screens: Vec<String> = r
            .row
            .verified_version
            .and_then(|v| set_of(sets, r.name, v))
            .map(|s| {
                s.manifest
                    .cases
                    .iter()
                    .filter(|c| c.reviewed && c.kind == CaseKind::Screen)
                    .map(|c| s.case_text(c).to_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        for (field, literal) in own_literals(r.family) {
            let needle = literal.to_lowercase();
            if !screens.iter().any(|s| s.contains(&needle)) {
                out.push(format!(
                    "{}: {field} literal '{literal}' appears in no reviewed capture",
                    r.name
                ));
            }
        }
    }
    out
}
