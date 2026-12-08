//! Spec Kit format backend.
//!
//! Spec Kit projects place each feature in its own directory under
//! `specs/` (legacy: `.specify/specs/`), containing `spec.md`, `plan.md`, `tasks.md`, and an
//! optional `checklists/` subdirectory. Unlike the `OpenSpec` and `Markdown`
//! backends (one input unit → one [`SpecEntry`]), Spec Kit decomposes a
//! feature's current phase into one entry per `[P]`-marked task plus one
//! consolidated entry for the non-`[P]` remainder.
//!
//! See `openspec/changes/spec-kit-format/` for the full specification.
//!
//! [`SpecBackend`]: crate::specs::SpecBackend
//! [`SpecEntry`]: crate::specs::SpecEntry

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::config::WaveMode;
use crate::error::PawError;
use crate::specs::branch_segment_slug;
use crate::specs::resolve::feature_id_of;
use crate::specs::{
    HeldFeature, SpecArtifact, SpecBackend, SpecBackendKind, SpecEntry, SpecLocation, SpecTask,
    WaitingFeature, WavePlan, read_named_artifact,
};
use crate::static_regex::static_regex;
use crate::task_prompts::TaskPromptTemplates;

/// Phase number assigned to tasks that appear before any `## Phase N` heading.
pub(crate) const IMPLICIT_PHASE_NUMBER: u32 = 0;

/// A single task line parsed from `tasks.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// Identifier such as `T009`.
    pub id: String,
    /// `true` if the task line carried the `[P]` parallel marker.
    pub p_marker: bool,
    /// `true` if the task line carried the `[HUMAN]` marker: the task is for
    /// a person and is never given to a worker.
    pub human: bool,
    /// `true` if the task is checked (`- [x]` / `- [X]`).
    pub complete: bool,
    /// Description text following the marker.
    pub description: String,
    /// Phase number this task belongs to.
    pub phase: u32,
}

/// A phase within a feature's `tasks.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phase {
    /// Phase number (1-based; `0` for the implicit phase used when the file
    /// contains no `## Phase N` headings, or for tasks that appear before any
    /// heading).
    pub number: u32,
    /// Phase name extracted from the heading (empty string for the implicit
    /// phase).
    pub name: String,
    /// Tasks attached to this phase, in source order.
    pub tasks: Vec<Task>,
}

/// A Spec Kit feature directory and its parsed contents.
#[derive(Debug, Clone)]
pub struct Feature {
    /// Path to the feature directory.
    pub dir: PathBuf,
    /// Phases parsed from `tasks.md`.
    pub phases: Vec<Phase>,
    /// Contents of `spec.md`, if present.
    pub spec_md: Option<String>,
    /// Contents of `plan.md`, if present.
    pub plan_md: Option<String>,
    /// Checklist files as `(filename, content)` pairs, sorted by filename.
    pub checklists: Vec<(String, String)>,
}

const PATH_DOCTRINE: &str = include_str!("../../assets/spec-path-doctrine/speckit.md");
const TASK_PROMPT: &str = include_str!("../../assets/boot-task-prompts/speckit.md");

/// The three named Spec Kit artifacts, in the order they are served.
const NAMED_ARTIFACTS: [&str; 3] = ["spec.md", "plan.md", "tasks.md"];

/// Backend for the Spec Kit (`.specify/`) artefact format.
#[derive(Debug)]
pub struct SpecKitBackend;

impl SpecBackend for SpecKitBackend {
    fn kind(&self) -> SpecBackendKind {
        SpecBackendKind::SpecKit
    }

    fn default_dir(&self) -> &'static str {
        "specs"
    }

    fn path_doctrine(&self) -> &'static str {
        PATH_DOCTRINE
    }

    fn task_prompt_templates(&self) -> TaskPromptTemplates {
        TaskPromptTemplates {
            prose: TASK_PROMPT,
            entry_point: None,
            ..Default::default()
        }
    }

    /// Strip only the whole trailing suffix, so features whose names prefix
    /// each other stay apart.
    fn spec_location(&self, specs_dir: &Path, entry: &SpecEntry) -> Option<SpecLocation> {
        let feature = specs_dir.join(feature_id_of(&entry.id));
        feature
            .is_dir()
            .then(|| SpecLocation::directory(feature, "tasks.md", "spec.md"))
    }

    /// The spec, plan and tasks, then every other `*.md` (the checklists)
    /// sorted by filename.
    fn artifacts(&self, spec_dir: &Path, _entry: &SpecEntry) -> Vec<SpecArtifact> {
        let mut artifacts: Vec<SpecArtifact> = NAMED_ARTIFACTS
            .into_iter()
            .filter_map(|f| read_named_artifact(spec_dir, f))
            .collect();
        if let Ok(rd) = fs::read_dir(spec_dir) {
            let mut extra: Vec<_> = rd
                .flatten()
                .filter_map(|e| {
                    let p = e.path();
                    let is_md = p.extension().is_some_and(|x| x.eq_ignore_ascii_case("md"));
                    let name = p.file_name()?.to_str()?.to_string();
                    let lower = name.to_ascii_lowercase();
                    if is_md && !NAMED_ARTIFACTS.contains(&lower.as_str()) {
                        Some((name, fs::read_to_string(&p).ok()?))
                    } else {
                        None
                    }
                })
                .collect();
            extra.sort_by(|a, b| a.0.cmp(&b.0));
            artifacts.extend(
                extra
                    .into_iter()
                    .map(|(name, content)| SpecArtifact { name, content }),
            );
        }
        artifacts
    }

    fn parse_tasks(&self, content: &str) -> Vec<SpecTask> {
        parse_tasks_md(content)
            .into_iter()
            .flat_map(|phase| phase.tasks)
            .map(|t| SpecTask {
                id: t.id,
                phase: t.phase,
                parallel: t.p_marker,
                description: t.description,
                complete: t.complete,
            })
            .collect()
    }

    fn uses_opsx_workflow(&self) -> bool {
        false
    }

    fn constitution(&self, specs_dir: &Path) -> Option<PathBuf> {
        detect_constitution(specs_dir)
    }

    fn supports_spec_authoring(&self) -> bool {
        false
    }

    fn scan(&self, dir: &Path) -> Result<Vec<SpecEntry>, PawError> {
        let features = read_features(dir)?;
        refuse_capped_collisions(&features)?;
        Ok(features.iter().flat_map(decompose_feature).collect())
    }

    fn plan_all(&self, dir: &Path, mode: WaveMode) -> Result<WavePlan, PawError> {
        let features = read_features(dir)?;
        // Held features too: they launch in a later wave, beside this one.
        refuse_capped_collisions(&features)?;
        Ok(plan_wave(&features, mode))
    }
}

/// Reads a Spec Kit feature directory into a [`Feature`].
///
/// Returns `Ok(None)` (with a stderr warning) if the directory has no
/// `tasks.md`. Errors only on filesystem failures.
pub(crate) fn read_feature(dir: &Path) -> Result<Option<Feature>, PawError> {
    let tasks_path = dir.join("tasks.md");
    if !tasks_path.exists() {
        eprintln!(
            "warning: skipping feature {}: no tasks.md found",
            dir.display()
        );
        return Ok(None);
    }

    let tasks_content = fs::read_to_string(&tasks_path)
        .map_err(|e| PawError::SpecError(format!("cannot read {}: {e}", tasks_path.display())))?;
    let phases = parse_tasks_md(&tasks_content);

    let spec_md = read_optional(&dir.join("spec.md"))?;
    let plan_md = read_optional(&dir.join("plan.md"))?;
    let checklists = read_checklists(&dir.join("checklists"))?;

    Ok(Some(Feature {
        dir: dir.to_path_buf(),
        phases,
        spec_md,
        plan_md,
        checklists,
    }))
}

/// Reads a file into a `String`, returning `Ok(None)` when it does not exist.
fn read_optional(path: &Path) -> Result<Option<String>, PawError> {
    if !path.exists() {
        return Ok(None);
    }
    fs::read_to_string(path)
        .map(Some)
        .map_err(|e| PawError::SpecError(format!("cannot read {}: {e}", path.display())))
}

/// Reads every regular file in `dir` as a `(filename, content)` pair, sorted
/// by filename. Returns an empty vector if `dir` is missing or not a directory.
fn read_checklists(dir: &Path) -> Result<Vec<(String, String)>, PawError> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }

    let read = fs::read_dir(dir)
        .map_err(|e| PawError::SpecError(format!("read dir {}: {e}", dir.display())))?;

    let mut items: Vec<(String, String)> = Vec::new();
    for raw in read {
        let raw = raw.map_err(|e| PawError::SpecError(format!("read entry: {e}")))?;
        let path = raw.path();
        if !path.is_file() {
            continue;
        }
        let name = raw.file_name().to_string_lossy().to_string();
        let content = fs::read_to_string(&path)
            .map_err(|e| PawError::SpecError(format!("cannot read {}: {e}", path.display())))?;
        items.push((name, content));
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(items)
}

// --- tasks.md parser ---

fn phase_heading_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // `## Phase <N> <separator> <Name>` where separator is `:`, `—`, or `-`.
    RE.get_or_init(|| static_regex(r"^##\s+Phase\s+(\d+)\s*[:\-\u{2014}]\s*(.+?)\s*$"))
}

// The marker group takes `[P]` and a case-insensitive `[HUMAN]`, in either
// order.
fn incomplete_task_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        static_regex(r"^-\s+\[\s\]\s+(T\d+)((?:\s+(?:\[P\]|(?i:\[HUMAN\])))*)\s+(.+?)\s*$")
    })
}

fn complete_task_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        static_regex(r"^-\s+\[[xX]\]\s+(T\d+)((?:\s+(?:\[P\]|(?i:\[HUMAN\])))*)\s+(.+?)\s*$")
    })
}

fn task_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| static_regex(r"\bT\d+\b"))
}

/// Builds a [`Task`] from a task-line match.
fn task_from(caps: &regex::Captures<'_>, complete: bool, phase: u32) -> Task {
    let markers = caps.get(2).map_or("", |m| m.as_str());
    Task {
        id: caps[1].to_string(),
        p_marker: markers.contains("[P]"),
        human: markers.to_ascii_uppercase().contains("[HUMAN]"),
        complete,
        description: caps[3].to_string(),
        phase,
    }
}

/// Parses Spec Kit `tasks.md` content into a list of [`Phase`] values.
///
/// Tasks attach to the most recently seen `## Phase N` heading. Tasks that
/// appear before any heading (or in a file with no headings at all) live in
/// the implicit phase numbered [`IMPLICIT_PHASE_NUMBER`].
pub(crate) fn parse_tasks_md(content: &str) -> Vec<Phase> {
    let mut phases: Vec<Phase> = Vec::new();
    let mut current_phase_idx: Option<usize> = None;

    let push_phase = |phases: &mut Vec<Phase>, number: u32, name: String| -> usize {
        phases.push(Phase {
            number,
            name,
            tasks: Vec::new(),
        });
        phases.len() - 1
    };

    // Returns the current phase index, creating the implicit phase first when
    // no `## Phase N` heading has been seen yet. Returning the index keeps the
    // "a phase is always current here" invariant unrepresentable as `None`.
    let ensure_implicit_phase = |phases: &mut Vec<Phase>,
                                 current_idx: &mut Option<usize>|
     -> usize {
        match *current_idx {
            Some(idx) => idx,
            None => *current_idx.insert(push_phase(phases, IMPLICIT_PHASE_NUMBER, String::new())),
        }
    };

    for line in content.lines() {
        if let Some(caps) = phase_heading_re().captures(line) {
            let number: u32 = caps
                .get(1)
                .and_then(|m| m.as_str().parse().ok())
                .unwrap_or(0);
            let name = caps
                .get(2)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default();
            let idx = push_phase(&mut phases, number, name);
            current_phase_idx = Some(idx);
            continue;
        }

        let (caps, complete) = match incomplete_task_re().captures(line) {
            Some(caps) => (caps, false),
            None => match complete_task_re().captures(line) {
                Some(caps) => (caps, true),
                // Unrecognised lines are ignored — preserves intra-phase commentary.
                None => continue,
            },
        };
        let idx = ensure_implicit_phase(&mut phases, &mut current_phase_idx);
        let task = task_from(&caps, complete, phases[idx].number);
        phases[idx].tasks.push(task);
    }

    phases
}

/// Returns the lowest-numbered phase with at least one incomplete task, or
/// `None` if every task is complete (or no tasks exist).
pub(crate) fn current_phase(phases: &[Phase]) -> Option<&Phase> {
    phases
        .iter()
        .filter(|p| p.tasks.iter().any(|t| !t.complete))
        .min_by_key(|p| p.number)
}

/// Kind of `SpecEntry` produced by Spec Kit decomposition.
pub(crate) enum EntryKind<'a> {
    /// A single parallel-ready `[P]` task — its own worktree — and the other
    /// `[P]` entries of its phase, which run beside it.
    ///
    /// `phase_entry` is the phase's consolidated entry, which also runs beside
    /// it, when the phase has one.
    Single {
        task: &'a Task,
        siblings: &'a [Sibling],
        phase_entry: Option<&'a PhaseEntry<'a>>,
    },
    /// Every other open, non-human task of the current phase, in `tasks.md`
    /// order — one worktree — and the phase's `[P]` entries running beside it.
    Consolidated {
        tasks: Vec<&'a Task>,
        phase_number: u32,
        phase_name: &'a str,
        parallel: &'a [Sibling],
    },
}

/// A phase's consolidated entry, as named in a `[P]` entry's prompt.
pub(crate) struct PhaseEntry<'a> {
    /// The consolidated entry's `phase/` branch.
    pub branch: String,
    /// Its tasks, in `tasks.md` order.
    pub tasks: Vec<&'a Task>,
}

/// A `[P]` entry running beside another, as named in that one's prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sibling {
    /// Task id, such as `T010`.
    pub id: String,
    /// The task's description.
    pub description: String,
    /// The sibling's branch.
    pub branch: String,
}

/// The longest segment a Spec Kit branch carries after `task/` or `phase/`.
pub(crate) const BRANCH_SEGMENT_CAP: usize = 48;

/// Caps a branch segment at `max` characters: cut at the last `-` within
/// the first `max` characters (or at `max` when there is none), then trim
/// trailing `-` and `_`. A segment already within `max` is returned as is.
///
/// `slug` is the ASCII output of [`branch_segment_slug`].
pub(crate) fn cap_segment(slug: &str, max: usize) -> String {
    if slug.len() <= max {
        return slug.to_string();
    }
    let head = &slug[..max];
    let cut = match head.rfind('-') {
        Some(at) if at > 0 => &head[..at],
        _ => head,
    };
    cut.trim_end_matches(['-', '_']).to_string()
}

/// The `task/` or `phase/` branch for `input`, slugged and capped.
fn capped_branch(prefix: &str, input: &str) -> String {
    format!(
        "{prefix}/{}",
        cap_segment(&branch_segment_slug(input), BRANCH_SEGMENT_CAP)
    )
}

/// The branch input of a `[P]` task's entry.
fn task_branch_input(task: &Task) -> String {
    format!("{}-{}", task.id, task.description)
}

/// The branch input of a phase's consolidated entry.
fn phase_branch_input(feature_dir: &str, phase: &Phase) -> String {
    format!("{feature_dir}-{}", phase.name)
}

/// How the open tasks of a phase split up.
struct PhaseSplit<'a> {
    /// Parallel-ready `[P]` tasks, each its own entry.
    singles: Vec<&'a Task>,
    /// The rest of the worker tasks, in `tasks.md` order.
    consolidated: Vec<&'a Task>,
    /// Open human-only tasks, given to no worker.
    human: Vec<&'a Task>,
}

/// Splits `phase`'s open tasks. A `[P]` task is parallel-ready when no open,
/// non-human, non-`[P]` task comes before it and its description names no
/// other open task of the phase; any other worker task joins the
/// consolidated list at its position.
fn split_phase(phase: &Phase) -> PhaseSplit<'_> {
    let open: Vec<&Task> = phase.tasks.iter().filter(|t| !t.complete).collect();
    let names_open_task = |task: &Task| {
        task_id_re()
            .find_iter(&task.description)
            .any(|m| m.as_str() != task.id && open.iter().any(|o| o.id == m.as_str()))
    };
    let mut split = PhaseSplit {
        singles: Vec::new(),
        consolidated: Vec::new(),
        human: Vec::new(),
    };
    let mut sequential_before = false;
    for &task in &open {
        if task.human {
            split.human.push(task);
        } else if task.p_marker && !sequential_before && !names_open_task(task) {
            split.singles.push(task);
        } else {
            sequential_before |= !task.p_marker;
            split.consolidated.push(task);
        }
    }
    split
}

/// A feature's directory name.
fn feature_name(feature: &Feature) -> String {
    feature
        .dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// The human-only tasks a feature waits on: the open tasks of its current
/// phase when every one of them is human-only, else `None`.
fn waiting_on_human(feature: &Feature) -> Option<Vec<String>> {
    let split = split_phase(current_phase(&feature.phases)?);
    (split.singles.is_empty() && split.consolidated.is_empty() && !split.human.is_empty())
        .then(|| split.human.iter().map(|t| t.id.clone()).collect())
}

/// Decomposes a feature's current phase into the canonical worktree layout
/// (one entry per parallel-ready `[P]` task plus one consolidated entry for
/// the other worker tasks). Human-only tasks produce and join no entry.
///
/// Returns an empty vector when the feature has no incomplete tasks, or only
/// human-only ones. Emits a stderr warning for fully completed features and
/// parse-empty `tasks.md` files.
pub(crate) fn decompose_feature(feature: &Feature) -> Vec<SpecEntry> {
    let feature_dir = feature_name(feature);

    let total_tasks: usize = feature.phases.iter().map(|p| p.tasks.len()).sum();
    let Some(phase) = current_phase(&feature.phases) else {
        if total_tasks > 0 {
            eprintln!(
                "warning: feature {} has no incomplete tasks — skipping",
                feature.dir.display()
            );
        }
        // Empty / parse-empty: skip silently per spec.
        return Vec::new();
    };
    let split = split_phase(phase);

    let siblings: Vec<Sibling> = split
        .singles
        .iter()
        .map(|task| Sibling {
            id: task.id.clone(),
            description: task.description.clone(),
            branch: capped_branch("task", &task_branch_input(task)),
        })
        .collect();

    let phase_entry = (!split.consolidated.is_empty()).then(|| PhaseEntry {
        branch: capped_branch("phase", &phase_branch_input(&feature_dir, phase)),
        tasks: split.consolidated.clone(),
    });

    let mut entries: Vec<SpecEntry> = Vec::new();
    for (i, task) in split.singles.iter().enumerate() {
        let others: Vec<Sibling> = siblings
            .iter()
            .enumerate()
            .filter(|&(j, _)| j != i)
            .map(|(_, s)| s.clone())
            .collect();
        let prompt = build_prompt(
            feature,
            &EntryKind::Single {
                task,
                siblings: &others,
                phase_entry: phase_entry.as_ref(),
            },
        );
        entries.push(SpecEntry {
            id: format!("{feature_dir}-{}", task.id),
            backend: SpecBackendKind::SpecKit,
            branch: siblings[i].branch.clone(),
            cli: None,
            profile: None,
            prompt,
            owned_files: None,
        });
    }

    if let Some(entry) = phase_entry {
        let kind = EntryKind::Consolidated {
            tasks: entry.tasks,
            phase_number: phase.number,
            phase_name: &phase.name,
            parallel: &siblings,
        };
        entries.push(SpecEntry {
            id: format!("{feature_dir}-phase-{}", phase.number),
            backend: SpecBackendKind::SpecKit,
            branch: entry.branch,
            cli: None,
            profile: None,
            prompt: build_prompt(feature, &kind),
            owned_files: None,
        });
    }

    entries
}

/// Refuses a scan of `features` when the length cap gives two entries the
/// same branch, naming both ids. Entries whose full names already match are
/// left to the launch's agent-id check, as before the cap.
///
/// # Errors
///
/// [`PawError::SpecError`] naming the first colliding pair.
pub(crate) fn refuse_capped_collisions<'a>(
    features: impl IntoIterator<Item = &'a Feature>,
) -> Result<(), PawError> {
    // (entry id, full branch, capped branch) for every entry of the scan.
    let mut named: Vec<(String, String, String)> = Vec::new();
    for feature in features {
        let Some(phase) = current_phase(&feature.phases) else {
            continue;
        };
        let feature_dir = feature_name(feature);
        let split = split_phase(phase);
        for task in &split.singles {
            let input = task_branch_input(task);
            named.push((
                format!("{feature_dir}-{}", task.id),
                format!("task/{}", branch_segment_slug(&input)),
                capped_branch("task", &input),
            ));
        }
        if !split.consolidated.is_empty() {
            let input = phase_branch_input(&feature_dir, phase);
            named.push((
                format!("{feature_dir}-phase-{}", phase.number),
                format!("phase/{}", branch_segment_slug(&input)),
                capped_branch("phase", &input),
            ));
        }
    }
    for (i, (a_id, a_full, a_capped)) in named.iter().enumerate() {
        let clash = named[i + 1..]
            .iter()
            .find(|(_, full, capped)| capped == a_capped && full != a_full);
        if let Some((b_id, _, _)) = clash {
            return Err(PawError::SpecError(format!(
                "{a_id} and {b_id} would share branch {a_capped} (branch names are cut to \
                 {BRANCH_SEGMENT_CAP} characters after the prefix); reword one task so they \
                 differ earlier"
            )));
        }
    }
    Ok(())
}

/// Plans an all-specs wave over `features` (in directory order).
///
/// In [`WaveMode::Feature`], `launch` holds the entries of the first feature
/// with an open task, and every later open feature is held with its current
/// phase. That first feature may launch nothing when it waits on a human:
/// the stated gate wins over skipping ahead. [`WaveMode::AllFeatures`]
/// launches every feature's current phase. Every feature whose current phase
/// has only human-only open tasks is listed in `waiting`.
pub(crate) fn plan_wave(features: &[Feature], mode: WaveMode) -> WavePlan {
    let mut plan = WavePlan::default();
    let mut wave_taken = false;
    for feature in features {
        let Some(phase) = current_phase(&feature.phases) else {
            continue;
        };
        if let Some(tasks) = waiting_on_human(feature) {
            plan.waiting.push(WaitingFeature {
                feature: feature_name(feature),
                tasks,
            });
        }
        if wave_taken && mode == WaveMode::Feature {
            plan.held.push(HeldFeature {
                feature: feature_name(feature),
                phase_number: phase.number,
                phase_name: phase.name.clone(),
            });
            plan.held_entries.extend(decompose_feature(feature));
            continue;
        }
        wave_taken = true;
        plan.launch.extend(decompose_feature(feature));
    }
    plan
}

/// Reads every feature directory under `dir`, in directory-name order.
fn read_features(dir: &Path) -> Result<Vec<Feature>, PawError> {
    let read = fs::read_dir(dir).map_err(|e| {
        PawError::SpecError(format!("cannot read directory {}: {e}", dir.display()))
    })?;

    let mut features: Vec<Feature> = Vec::new();
    for raw in read {
        let raw =
            raw.map_err(|e| PawError::SpecError(format!("error reading directory entry: {e}")))?;
        let path = raw.path();
        if !path.is_dir() {
            continue;
        }
        if let Some(feature) = read_feature(&path)? {
            features.push(feature);
        }
    }

    // Stable ordering: by feature directory name.
    features.sort_by(|a, b| a.dir.file_name().cmp(&b.dir.file_name()));
    Ok(features)
}

/// Boot-prompt delimiter between sections.
const SECTION_DELIM: &str = "\n\n---\n\n";

/// Bundled static prose for [`build_prompt`] and [`your_task_section`] — the
/// section headings and advisory/writeback sentences. Assembly (conditional
/// inclusion, the checklist loop, the task list, and the phase/id
/// substitution) stays compiled.
const FEATURE_CONTEXT_HEADING: &str =
    include_str!("../../assets/task-prompts/speckit/feature-context-heading.md");
const IMPLEMENTATION_PLAN_HEADING: &str =
    include_str!("../../assets/task-prompts/speckit/implementation-plan-heading.md");
const VALIDATION_CRITERIA: &str =
    include_str!("../../assets/task-prompts/speckit/validation-criteria.md");
const YOUR_TASK_HEADING: &str =
    include_str!("../../assets/task-prompts/speckit/your-task-heading.md");
const CONSOLIDATED_INTRO: &str =
    include_str!("../../assets/task-prompts/speckit/consolidated-intro.md");
const CONSOLIDATED_FOOTER: &str =
    include_str!("../../assets/task-prompts/speckit/consolidated-footer.md");
const PARALLEL_SIBLINGS: &str =
    include_str!("../../assets/task-prompts/speckit/parallel-siblings.md");
const PHASE_PARALLEL_ENTRIES: &str =
    include_str!("../../assets/task-prompts/speckit/phase-parallel-entries.md");
const PHASE_ENTRY: &str = include_str!("../../assets/task-prompts/speckit/phase-entry.md");

/// Builds the boot-prompt content for a Spec Kit `SpecEntry`.
///
/// Sections in order, separated by `\n\n---\n\n`:
///
/// 1. `## Feature Context` — full `spec.md` content (omitted if missing).
/// 2. `## Implementation Plan` — full `plan.md` content (omitted if missing).
/// 3. `## Validation Criteria (advisory)` — checklists content (omitted if
///    none present).
/// 4. `## Your Task` — single-task description, or ordered list + sequential
///    instructions for consolidated entries.
pub(crate) fn build_prompt(feature: &Feature, kind: &EntryKind<'_>) -> String {
    let mut sections: Vec<String> = Vec::new();

    if let Some(spec) = feature.spec_md.as_deref() {
        let trimmed = spec.trim();
        if !trimmed.is_empty() {
            sections.push(format!("{FEATURE_CONTEXT_HEADING}\n\n{trimmed}"));
        }
    }

    if let Some(plan) = feature.plan_md.as_deref() {
        let trimmed = plan.trim();
        if !trimmed.is_empty() {
            sections.push(format!("{IMPLEMENTATION_PLAN_HEADING}\n\n{trimmed}"));
        }
    }

    if !feature.checklists.is_empty() {
        let mut section = VALIDATION_CRITERIA.to_string();
        for (name, content) in &feature.checklists {
            let _ = write!(section, "\n\n### {name}\n\n{}", content.trim());
        }
        sections.push(section);
    }

    sections.push(your_task_section(kind));

    sections.join(SECTION_DELIM)
}

fn your_task_section(kind: &EntryKind<'_>) -> String {
    let mut out = format!("{YOUR_TASK_HEADING}\n\n");
    match kind {
        EntryKind::Single {
            task,
            siblings,
            phase_entry,
        } => {
            let id = &task.id;
            let desc = &task.description;
            let _ = write!(out, "{id} — {desc}");
            if !siblings.is_empty() {
                let _ = write!(out, "\n\n{PARALLEL_SIBLINGS}\n");
                write_siblings(&mut out, siblings);
            }
            if let Some(entry) = phase_entry {
                let intro = PHASE_ENTRY.replace("{{BRANCH}}", &entry.branch);
                let _ = write!(out, "\n\n{intro}\n");
                for task in &entry.tasks {
                    let _ = write!(out, "\n- {} — {}", task.id, task.description);
                }
            }
        }
        EntryKind::Consolidated {
            tasks,
            phase_number,
            phase_name,
            parallel,
        } => {
            let intro = CONSOLIDATED_INTRO
                .replace("{{PHASE_NUMBER}}", &phase_number.to_string())
                .replace("{{PHASE_NAME}}", phase_name);
            let _ = writeln!(out, "{intro}");
            for task in tasks {
                let id = &task.id;
                let desc = &task.description;
                let _ = write!(out, "\n- {id} — {desc}");
            }
            out.push_str("\n\n");
            out.push_str(CONSOLIDATED_FOOTER);
            if !parallel.is_empty() {
                let _ = write!(out, "\n\n{PHASE_PARALLEL_ENTRIES}\n");
                write_siblings(&mut out, parallel);
            }
        }
    }
    out
}

/// Appends one `- id — description (branch `…`)` line per entry.
fn write_siblings(out: &mut String, siblings: &[Sibling]) {
    for s in siblings {
        let _ = write!(
            out,
            "\n- {} — {} (branch `{}`)",
            s.id, s.description, s.branch
        );
    }
}

/// Returns the path to a Spec Kit project's `constitution.md` if one exists.
///
/// The probe examines `<specs_dir>/../memory/constitution.md` — the location
/// relative to a legacy `.specify/specs/` configuration — then
/// `<specs_dir>/../.specify/memory/constitution.md`, where Spec Kit keeps it
/// next to a root-level `specs/`. Returns `None` when neither file exists or
/// `specs_dir` has no parent.
pub fn detect_constitution(specs_dir: &Path) -> Option<PathBuf> {
    let parent = specs_dir.parent()?;
    [
        parent.join("memory").join("constitution.md"),
        parent
            .join(".specify")
            .join("memory")
            .join("constitution.md"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// `core-project-conventions`' "Every static pattern compiles under test":
    /// forces every static regex in this module to compile.
    #[test]
    fn static_regexes_compile() {
        assert!(phase_heading_re().is_match("## Phase 1: Setup"));
        assert!(incomplete_task_re().is_match("- [ ] T001 [P] do the thing"));
        assert!(complete_task_re().is_match("- [x] T002 do the other thing"));
    }

    // --- backend / scan ---

    #[test]
    fn backend_constructs() {
        let backend = SpecKitBackend;
        let dbg = format!("{backend:?}");
        assert!(dbg.contains("SpecKitBackend"));
    }

    #[test]
    fn scan_empty_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = SpecKitBackend;
        let result = backend.scan(tmp.path()).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn scan_skips_non_directory_children() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("loose-file.md"), "hello").unwrap();
        let backend = SpecKitBackend;
        let result = backend.scan(tmp.path()).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn scan_skips_feature_without_tasks_md() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("001-no-tasks")).unwrap();
        let backend = SpecKitBackend;
        let result = backend.scan(tmp.path()).unwrap();
        assert!(result.is_empty());
    }

    // --- read_feature ---

    #[test]
    fn read_feature_loads_optional_files() {
        let tmp = tempfile::tempdir().unwrap();
        let feat = tmp.path().join("002-onboarding");
        fs::create_dir(&feat).unwrap();
        fs::write(
            feat.join("tasks.md"),
            "## Phase 1: Setup\n- [ ] T001 do thing\n",
        )
        .unwrap();
        fs::write(feat.join("spec.md"), "the spec").unwrap();
        fs::write(feat.join("plan.md"), "the plan").unwrap();
        fs::create_dir(feat.join("checklists")).unwrap();
        fs::write(feat.join("checklists/security.md"), "sec criteria").unwrap();
        fs::write(feat.join("checklists/perf.md"), "perf criteria").unwrap();

        let feature = read_feature(&feat).unwrap().expect("feature should load");
        assert_eq!(feature.dir, feat);
        assert_eq!(feature.spec_md.as_deref(), Some("the spec"));
        assert_eq!(feature.plan_md.as_deref(), Some("the plan"));
        assert_eq!(feature.checklists.len(), 2);
        assert_eq!(feature.checklists[0].0, "perf.md");
        assert_eq!(feature.checklists[1].0, "security.md");
        assert_eq!(feature.phases.len(), 1);
        assert_eq!(feature.phases[0].number, 1);
        assert_eq!(feature.phases[0].name, "Setup");
        assert_eq!(feature.phases[0].tasks.len(), 1);
    }

    #[test]
    fn read_feature_optional_files_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let feat = tmp.path().join("004-bare");
        fs::create_dir(&feat).unwrap();
        fs::write(feat.join("tasks.md"), "## Phase 1: Setup\n").unwrap();

        let feature = read_feature(&feat).unwrap().expect("feature should load");
        assert!(feature.spec_md.is_none());
        assert!(feature.plan_md.is_none());
        assert!(feature.checklists.is_empty());
    }

    #[test]
    fn read_feature_returns_none_when_tasks_md_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let feat = tmp.path().join("005-empty");
        fs::create_dir(&feat).unwrap();

        let result = read_feature(&feat).unwrap();
        assert!(result.is_none());
    }

    // --- parse_tasks_md ---

    #[test]
    fn parses_standard_task_line() {
        let phases = parse_tasks_md("## Phase 1: Setup\n- [ ] T001 Create project structure\n");
        assert_eq!(phases.len(), 1);
        let t = &phases[0].tasks[0];
        assert_eq!(t.id, "T001");
        assert!(!t.p_marker);
        assert!(!t.complete);
        assert_eq!(t.description, "Create project structure");
    }

    #[test]
    fn parses_p_marker() {
        let phases = parse_tasks_md(
            "## Phase 2: Build\n- [ ] T009 [P] Contract test POST /api/v1/auth/otp/request\n",
        );
        let t = &phases[0].tasks[0];
        assert_eq!(t.id, "T009");
        assert!(t.p_marker);
        assert_eq!(t.description, "Contract test POST /api/v1/auth/otp/request");
    }

    #[test]
    fn parses_complete_task_lowercase_and_uppercase_x() {
        let phases = parse_tasks_md("## Phase 1: Setup\n- [x] T001 lower\n- [X] T002 upper\n");
        assert_eq!(phases[0].tasks.len(), 2);
        assert!(phases[0].tasks[0].complete);
        assert!(phases[0].tasks[1].complete);
    }

    #[test]
    fn parses_phase_heading_separator_variants() {
        let phases = parse_tasks_md(
            "## Phase 1: Setup\n\
             - [ ] T001 a\n\
             ## Phase 2 — Foundational\n\
             - [ ] T002 b\n\
             ## Phase 3 - User Story 1\n\
             - [ ] T003 c\n",
        );
        assert_eq!(phases.len(), 3);
        assert_eq!(phases[0].number, 1);
        assert_eq!(phases[0].name, "Setup");
        assert_eq!(phases[1].number, 2);
        assert_eq!(phases[1].name, "Foundational");
        assert_eq!(phases[2].number, 3);
        assert_eq!(phases[2].name, "User Story 1");
    }

    #[test]
    fn tasks_attach_to_preceding_phase() {
        let phases = parse_tasks_md(
            "## Phase 1: Setup\n\
             - [ ] T001 a\n\
             - [ ] T002 b\n\
             ## Phase 2: Foundational\n\
             - [ ] T003 c\n\
             - [ ] T004 d\n\
             - [ ] T005 e\n",
        );
        assert_eq!(phases.len(), 2);
        assert_eq!(phases[0].tasks.len(), 2);
        assert_eq!(phases[1].tasks.len(), 3);
    }

    #[test]
    fn unrecognised_lines_are_ignored() {
        let phases = parse_tasks_md(
            "## Phase 1: Setup\n\
             Some prose paragraph.\n\
             - [ ] T001 real task\n\
             Another commentary line.\n\
             > a quote\n",
        );
        assert_eq!(phases.len(), 1);
        assert_eq!(phases[0].tasks.len(), 1);
    }

    #[test]
    fn phase_less_file_uses_implicit_phase() {
        let phases = parse_tasks_md("- [ ] T001 first\n- [ ] T002 [P] second\n");
        assert_eq!(phases.len(), 1);
        assert_eq!(phases[0].number, IMPLICIT_PHASE_NUMBER);
        assert!(phases[0].name.is_empty());
        assert_eq!(phases[0].tasks.len(), 2);
    }

    #[test]
    fn duplicate_task_ids_are_kept_as_separate_records() {
        // The parser does not deduplicate — that is a Spec-Kit-author concern.
        let phases = parse_tasks_md("## Phase 1: Setup\n- [ ] T001 first\n- [ ] T001 dup\n");
        assert_eq!(phases[0].tasks.len(), 2);
    }

    // --- current_phase ---

    #[test]
    fn current_phase_skips_fully_complete_phases() {
        let phases = parse_tasks_md(
            "## Phase 1: Setup\n\
             - [x] T001 done\n\
             ## Phase 2: Build\n\
             - [x] T002 done\n\
             - [ ] T003 todo\n\
             ## Phase 3: Polish\n\
             - [ ] T004 future\n",
        );
        let cp = current_phase(&phases).unwrap();
        assert_eq!(cp.number, 2);
    }

    #[test]
    fn current_phase_returns_none_when_all_complete() {
        let phases = parse_tasks_md(
            "## Phase 1: Setup\n- [x] T001 done\n## Phase 2: Build\n- [x] T002 done\n",
        );
        assert!(current_phase(&phases).is_none());
    }

    #[test]
    fn current_phase_handles_implicit_phase() {
        let phases = parse_tasks_md("- [ ] T001 only\n");
        let cp = current_phase(&phases).unwrap();
        assert_eq!(cp.number, IMPLICIT_PHASE_NUMBER);
    }

    // --- decompose_feature ---

    fn feature_fixture(dir_name: &str, tasks_md: &str) -> Feature {
        Feature {
            dir: PathBuf::from(dir_name),
            phases: parse_tasks_md(tasks_md),
            spec_md: Some("SPEC".to_string()),
            plan_md: Some("PLAN".to_string()),
            checklists: vec![],
        }
    }

    #[test]
    fn decompose_mixed_phase_produces_n_plus_one() {
        let feat = feature_fixture(
            "003-user-list",
            "## Phase 2: Build\n\
             - [ ] T009 [P] do A\n\
             - [ ] T010 [P] do B\n\
             - [ ] T011 do C\n\
             - [ ] T012 do D\n\
             - [ ] T013 do E\n",
        );
        let entries = decompose_feature(&feat);
        assert_eq!(entries.len(), 3);
        assert!(entries.iter().any(|e| e.id == "003-user-list-T009"));
        assert!(entries.iter().any(|e| e.id == "003-user-list-T010"));
        assert!(entries.iter().any(|e| e.id == "003-user-list-phase-2"));
    }

    #[test]
    fn decompose_only_p_tasks_no_consolidated() {
        let feat = feature_fixture(
            "002-foo",
            "## Phase 1: Setup\n\
             - [ ] T001 [P] one\n\
             - [ ] T002 [P] two\n\
             - [ ] T003 [P] three\n\
             - [ ] T004 [P] four\n",
        );
        let entries = decompose_feature(&feat);
        assert_eq!(entries.len(), 4);
        assert!(entries.iter().all(|e| e.branch.starts_with("task/")));
    }

    #[test]
    fn decompose_only_non_p_one_consolidated_entry() {
        let feat = feature_fixture(
            "002-foo",
            "## Phase 1: Setup\n\
             - [ ] T001 one\n\
             - [ ] T002 two\n\
             - [ ] T003 three\n",
        );
        let entries = decompose_feature(&feat);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].branch.starts_with("phase/"));
        assert!(entries[0].prompt.contains("T001"));
        assert!(entries[0].prompt.contains("T002"));
        assert!(entries[0].prompt.contains("T003"));
    }

    #[test]
    fn decompose_single_non_p_still_uses_phase_branch() {
        let feat = feature_fixture("002-foo", "## Phase 1: Setup\n- [ ] T001 only\n");
        let entries = decompose_feature(&feat);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].branch.starts_with("phase/"));
    }

    #[test]
    fn decompose_fully_complete_yields_nothing() {
        let feat = feature_fixture(
            "001-foo",
            "## Phase 1: Setup\n- [x] T001 done\n- [x] T002 done\n",
        );
        let entries = decompose_feature(&feat);
        assert!(entries.is_empty());
    }

    #[test]
    fn decompose_empty_tasks_md_yields_nothing() {
        let feat = feature_fixture("001-foo", "");
        let entries = decompose_feature(&feat);
        assert!(entries.is_empty());
    }

    #[test]
    fn decompose_owned_files_is_none() {
        let feat = feature_fixture(
            "001-foo",
            "## Phase 1: Setup\n- [ ] T001 [P] do thing\n- [ ] T002 do other\n",
        );
        for entry in decompose_feature(&feat) {
            assert!(entry.owned_files.is_none(), "id={}", entry.id);
            assert!(entry.cli.is_none(), "id={}", entry.id);
        }
    }

    #[test]
    fn decompose_branch_shapes() {
        let feat = feature_fixture(
            "003-user-list",
            "## Phase 2: Foundational\n\
             - [ ] T009 [P] Add login form component\n\
             - [ ] T010 Setup database schema\n",
        );
        let entries = decompose_feature(&feat);
        let task_entry = entries
            .iter()
            .find(|e| e.id == "003-user-list-T009")
            .unwrap();
        assert_eq!(task_entry.branch, "task/t009-add-login-form-component");

        let phase_entry = entries
            .iter()
            .find(|e| e.id == "003-user-list-phase-2")
            .unwrap();
        assert_eq!(phase_entry.branch, "phase/003-user-list-foundational");
    }

    /// A task naming an underscored file keeps the `_` in its branch, while
    /// the broker id derived from that branch maps it to `-`, so the id the
    /// agent publishes under is one `/publish` accepts (PP-26).
    #[test]
    fn decompose_task_naming_underscored_file_keeps_underscore_in_branch() {
        let feat = feature_fixture(
            "004-rooms",
            "## Phase 1: Setup\n- [ ] T001 [P] Create ROOM_SETUP.md\n",
        );
        let entries = decompose_feature(&feat);
        let task_entry = entries.iter().find(|e| e.id == "004-rooms-T001").unwrap();
        assert_eq!(task_entry.branch, "task/t001-create-room_setup-md");

        let agent_id = crate::domain::BranchName::new(&task_entry.branch)
            .agent_id()
            .into_string();
        assert_eq!(agent_id, "task-t001-create-room-setup-md");
        assert!(crate::broker::server::is_valid_agent_id(&agent_id));
    }

    #[test]
    fn decompose_branches_use_safe_char_set() {
        let feat = feature_fixture(
            "003-user-list",
            "## Phase 2: User Story #1!\n\
             - [ ] T001 [P] Punctuation & symbols (yes, with commas)\n\
             - [ ] T002 plain task\n",
        );
        let entries = decompose_feature(&feat);
        for entry in &entries {
            let stripped = entry
                .branch
                .strip_prefix("task/")
                .or_else(|| entry.branch.strip_prefix("phase/"))
                .unwrap();
            for c in stripped.chars() {
                assert!(
                    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_',
                    "unsafe char {c:?} in branch {}",
                    entry.branch
                );
            }
        }
    }

    // Byte-identical safety net (D1 / task 1.3): the task-prompt section
    // scaffolding (headings, advisory sentence, writeback footer), relocated
    // from compiled string literals into bundled assets, must render exactly
    // as before; `parse_tasks_md`, phase grouping and `[P]` detection stay
    // compiled and are exercised unchanged by this fixture.
    #[test]
    fn build_prompt_is_byte_identical_to_ground_truth() {
        let feat = feature_fixture("003-user-list", "## Phase 2: Build\n- [ ] T001 one\n");
        let phase = current_phase(&feat.phases).unwrap();

        let single_prompt = build_prompt(
            &feat,
            &EntryKind::Single {
                task: &phase.tasks[0],
                siblings: &[],
                phase_entry: None,
            },
        );
        assert_eq!(
            single_prompt,
            "## Feature Context\n\nSPEC\n\n---\n\n## Implementation Plan\n\nPLAN\n\n---\n\n## Your Task\n\nT001 — one"
        );

        let consolidated_prompt = build_prompt(
            &feat,
            &EntryKind::Consolidated {
                tasks: phase.tasks.iter().collect(),
                phase_number: phase.number,
                phase_name: &phase.name,
                parallel: &[],
            },
        );
        assert_eq!(
            consolidated_prompt,
            "## Feature Context\n\nSPEC\n\n---\n\n## Implementation Plan\n\nPLAN\n\n---\n\n## Your Task\n\n\
             Phase 2 (Build). Complete the following tasks in order:\n\n- T001 — one\n\n\
             Work through these tasks sequentially in the order listed. After completing each task, \
             flip its `- [ ]` checkbox to `- [x]` in this worktree's `tasks.md`. You may commit the \
             writeback alongside the task's code change or as a separate commit. When every task \
             above shows `- [x]` in `tasks.md`, commit your work. The post-commit hook will \
             auto-publish your completion."
        );
    }

    // --- build_prompt ---

    #[test]
    fn prompt_includes_spec_and_plan() {
        let feat = feature_fixture("003-user-list", "## Phase 1: Setup\n- [ ] T001 one\n");
        let phase = current_phase(&feat.phases).unwrap();
        let task = &phase.tasks[0];
        let prompt = build_prompt(
            &feat,
            &EntryKind::Single {
                task,
                siblings: &[],
                phase_entry: None,
            },
        );
        assert!(prompt.contains("## Feature Context"));
        assert!(prompt.contains("SPEC"));
        assert!(prompt.contains("## Implementation Plan"));
        assert!(prompt.contains("PLAN"));
        assert!(prompt.contains("T001"));
    }

    #[test]
    fn prompt_omits_plan_when_missing() {
        let mut feat = feature_fixture("003-user-list", "## Phase 1: Setup\n- [ ] T001 one\n");
        feat.plan_md = None;
        let phase = current_phase(&feat.phases).unwrap();
        let task = &phase.tasks[0];
        let prompt = build_prompt(
            &feat,
            &EntryKind::Single {
                task,
                siblings: &[],
                phase_entry: None,
            },
        );
        assert!(prompt.contains("## Feature Context"));
        assert!(!prompt.contains("## Implementation Plan"));
    }

    #[test]
    fn prompt_includes_checklists_when_present() {
        let mut feat = feature_fixture("003-user-list", "## Phase 1: Setup\n- [ ] T001 one\n");
        feat.checklists = vec![
            ("auth.md".to_string(), "auth criteria".to_string()),
            ("data.md".to_string(), "data criteria".to_string()),
        ];
        let phase = current_phase(&feat.phases).unwrap();
        let task = &phase.tasks[0];
        let prompt = build_prompt(
            &feat,
            &EntryKind::Single {
                task,
                siblings: &[],
                phase_entry: None,
            },
        );
        assert!(prompt.contains("## Validation Criteria (advisory)"));
        assert!(prompt.contains("### auth.md"));
        assert!(prompt.contains("auth criteria"));
        assert!(prompt.contains("### data.md"));
        assert!(prompt.contains("data criteria"));
        assert!(prompt.contains("advisory"));
    }

    #[test]
    fn prompt_omits_checklists_when_empty() {
        let feat = feature_fixture("003-user-list", "## Phase 1: Setup\n- [ ] T001 one\n");
        let phase = current_phase(&feat.phases).unwrap();
        let task = &phase.tasks[0];
        let prompt = build_prompt(
            &feat,
            &EntryKind::Single {
                task,
                siblings: &[],
                phase_entry: None,
            },
        );
        assert!(!prompt.contains("Validation Criteria"));
    }

    #[test]
    fn consolidated_prompt_lists_tasks_in_order_with_ids() {
        let feat = feature_fixture(
            "003-user-list",
            "## Phase 2: Foundational\n\
             - [ ] T004 Setup database schema\n\
             - [ ] T005 Create auth tables\n\
             - [ ] T006 Seed test data\n",
        );
        let phase = current_phase(&feat.phases).unwrap();
        let tasks: Vec<&Task> = phase.tasks.iter().filter(|t| !t.p_marker).collect();
        let kind = EntryKind::Consolidated {
            tasks,
            phase_number: phase.number,
            phase_name: &phase.name,
            parallel: &[],
        };
        let prompt = build_prompt(&feat, &kind);

        let p4 = prompt.find("T004").unwrap();
        let p5 = prompt.find("T005").unwrap();
        let p6 = prompt.find("T006").unwrap();
        assert!(p4 < p5 && p5 < p6, "tasks must appear in source order");
        assert!(prompt.contains("Setup database schema"));
        assert!(prompt.contains("Create auth tables"));
        assert!(prompt.contains("Seed test data"));
        assert!(prompt.contains("`- [x]`"));
        assert!(prompt.contains("commit your work"));
    }

    #[test]
    fn single_prompt_omits_sequential_instruction() {
        let feat = feature_fixture(
            "003-user-list",
            "## Phase 1: Setup\n- [ ] T009 [P] only one task\n",
        );
        let phase = current_phase(&feat.phases).unwrap();
        let task = &phase.tasks[0];
        let prompt = build_prompt(
            &feat,
            &EntryKind::Single {
                task,
                siblings: &[],
                phase_entry: None,
            },
        );
        assert!(prompt.contains("T009"));
        assert!(prompt.contains("only one task"));
        assert!(!prompt.contains("sequentially"));
        assert!(!prompt.contains("commit your work"));
    }

    #[test]
    fn prompt_sections_separated_by_delimiter() {
        let feat = feature_fixture("003-user-list", "## Phase 1: Setup\n- [ ] T001 one\n");
        let phase = current_phase(&feat.phases).unwrap();
        let task = &phase.tasks[0];
        let prompt = build_prompt(
            &feat,
            &EntryKind::Single {
                task,
                siblings: &[],
                phase_entry: None,
            },
        );
        assert!(prompt.contains("\n\n---\n\n"));
    }

    // Maps to scenario `Boot prompt omits Implementation Plan when plan.md is
    // missing` from spec-kit-format. Uses on-disk fixture via `read_feature`
    // so the path that real scans take is exercised end-to-end.
    // (test-coverage-v0-5-0 task 11.2)
    #[test]
    fn boot_prompt_omits_plan_section_when_plan_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let feat_dir = tmp.path().join("009-no-plan");
        fs::create_dir(&feat_dir).unwrap();
        fs::write(feat_dir.join("spec.md"), "feature spec body").unwrap();
        fs::write(
            feat_dir.join("tasks.md"),
            "## Phase 1: Setup\n- [ ] T001 do thing\n",
        )
        .unwrap();
        // Explicitly no plan.md on disk.

        let feature = read_feature(&feat_dir).unwrap().expect("feature loads");
        let phase = current_phase(&feature.phases).unwrap();
        let task = &phase.tasks[0];
        let prompt = build_prompt(
            &feature,
            &EntryKind::Single {
                task,
                siblings: &[],
                phase_entry: None,
            },
        );
        assert!(
            !prompt.contains("Implementation Plan"),
            "boot prompt must omit the Implementation Plan section when plan.md is missing; got:\n{prompt}"
        );
    }

    // Maps to scenario `Boot prompt includes checklists when present` from
    // spec-kit-format. (test-coverage-v0-5-0 task 11.3)
    #[test]
    fn boot_prompt_includes_checklists_section_when_present() {
        let tmp = tempfile::tempdir().unwrap();
        let feat_dir = tmp.path().join("010-checklisted");
        fs::create_dir(&feat_dir).unwrap();
        fs::write(feat_dir.join("spec.md"), "spec body").unwrap();
        fs::write(
            feat_dir.join("tasks.md"),
            "## Phase 1: Setup\n- [ ] T001 do thing\n",
        )
        .unwrap();
        fs::create_dir(feat_dir.join("checklists")).unwrap();
        fs::write(
            feat_dir.join("checklists/auth-checklist.md"),
            "auth criteria text",
        )
        .unwrap();
        fs::write(
            feat_dir.join("checklists/data-checklist.md"),
            "data criteria text",
        )
        .unwrap();

        let feature = read_feature(&feat_dir).unwrap().expect("feature loads");
        let phase = current_phase(&feature.phases).unwrap();
        let task = &phase.tasks[0];
        let prompt = build_prompt(
            &feature,
            &EntryKind::Single {
                task,
                siblings: &[],
                phase_entry: None,
            },
        );
        assert!(
            prompt.contains("Validation Criteria"),
            "boot prompt should include the Validation Criteria section; got:\n{prompt}"
        );
        assert!(
            prompt.contains("auth criteria text"),
            "boot prompt should include the auth checklist content; got:\n{prompt}"
        );
        assert!(
            prompt.contains("data criteria text"),
            "boot prompt should include the data checklist content; got:\n{prompt}"
        );
    }

    // Maps to scenario `Single-[P] boot prompt contains one task description`
    // from spec-kit-format. (test-coverage-v0-5-0 task 11.4)
    #[test]
    fn single_p_boot_prompt_contains_one_task_description() {
        let feat = feature_fixture(
            "011-login",
            "## Phase 1: Build\n- [ ] T009 [P] Add login form\n",
        );
        let phase = current_phase(&feat.phases).unwrap();
        let task = &phase.tasks[0];
        let prompt = build_prompt(
            &feat,
            &EntryKind::Single {
                task,
                siblings: &[],
                phase_entry: None,
            },
        );
        assert!(
            prompt.contains("T009"),
            "prompt should include task id; got:\n{prompt}"
        );
        assert!(
            prompt.contains("Add login form"),
            "prompt should include the description; got:\n{prompt}"
        );
        assert!(
            !prompt.contains("agent.done only when"),
            "single-[P] prompt must not carry the consolidated-set sequential instruction; got:\n{prompt}"
        );
        assert!(
            !prompt.contains("sequentially"),
            "single-[P] prompt must not carry sequential ordering text; got:\n{prompt}"
        );
    }

    // --- detect_constitution ---

    #[test]
    fn detect_constitution_present() {
        let tmp = tempfile::tempdir().unwrap();
        let specify = tmp.path().join(".specify");
        let specs = specify.join("specs");
        let memory = specify.join("memory");
        fs::create_dir_all(&specs).unwrap();
        fs::create_dir_all(&memory).unwrap();
        let cons = memory.join("constitution.md");
        fs::write(&cons, "Be excellent.").unwrap();

        let detected = detect_constitution(&specs).unwrap();
        assert_eq!(detected, cons);
    }

    #[test]
    fn detect_constitution_next_to_a_root_level_specs_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let specs = tmp.path().join("specs");
        let memory = tmp.path().join(".specify").join("memory");
        fs::create_dir_all(&specs).unwrap();
        fs::create_dir_all(&memory).unwrap();
        let cons = memory.join("constitution.md");
        fs::write(&cons, "Be excellent.").unwrap();

        assert_eq!(detect_constitution(&specs), Some(cons));
    }

    #[test]
    fn detect_constitution_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let specs = tmp.path().join(".specify").join("specs");
        fs::create_dir_all(&specs).unwrap();
        assert!(detect_constitution(&specs).is_none());
    }

    #[test]
    fn detect_constitution_no_parent() {
        // The root directory `/` has no parent — defensive: returns None.
        let root = Path::new("/");
        // We do not assert presence of /memory/constitution.md; we only
        // assert the call returns None when no parent exists. On Unix `/`
        // has no parent so `parent()` returns None. On Windows roots also
        // return None.
        assert!(detect_constitution(root).is_none());
    }

    // --- Round-trip: scan a fixture .specify/specs/ tree ---

    #[test]
    fn scan_multi_feature_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let specs_dir = tmp.path().join("specs");
        fs::create_dir_all(&specs_dir).unwrap();

        // Feature 1: phase 1 done, phase 2 mixed → 1 [P] entry + 1 consolidated.
        let f1 = specs_dir.join("001-alpha");
        fs::create_dir(&f1).unwrap();
        fs::write(f1.join("spec.md"), "alpha spec").unwrap();
        fs::write(f1.join("plan.md"), "alpha plan").unwrap();
        fs::write(
            f1.join("tasks.md"),
            "## Phase 1: Setup\n\
             - [x] T001 done\n\
             ## Phase 2: Foundational\n\
             - [ ] T002 [P] parallel one\n\
             - [ ] T003 sequential task\n\
             - [ ] T004 sequential other\n",
        )
        .unwrap();

        // Feature 2: phase 1 only [P] (2 entries), phase 2 only non-[P] (deferred).
        let f2 = specs_dir.join("002-beta");
        fs::create_dir(&f2).unwrap();
        fs::write(f2.join("spec.md"), "beta spec").unwrap();
        fs::write(
            f2.join("tasks.md"),
            "## Phase 1: Setup\n\
             - [ ] T010 [P] alpha\n\
             - [ ] T011 [P] beta\n\
             ## Phase 2: Polish\n\
             - [ ] T020 deferred\n",
        )
        .unwrap();

        // Feature 3: fully complete (skipped).
        let f3 = specs_dir.join("003-gamma");
        fs::create_dir(&f3).unwrap();
        fs::write(f3.join("tasks.md"), "## Phase 1: Setup\n- [x] T030 done\n").unwrap();

        let backend = SpecKitBackend;
        let entries = backend.scan(&specs_dir).unwrap();
        // F1: 1 [P] + 1 consolidated = 2.  F2: 2 [P] = 2.  F3: 0.
        assert_eq!(entries.len(), 4, "got entries: {entries:?}");
        let ids: std::collections::HashSet<String> = entries.iter().map(|e| e.id.clone()).collect();
        assert!(ids.contains("001-alpha-T002"));
        assert!(ids.contains("001-alpha-phase-2"));
        assert!(ids.contains("002-beta-T010"));
        assert!(ids.contains("002-beta-T011"));
        // Gamma is skipped.
        assert!(!ids.iter().any(|id| id.starts_with("003-gamma")));

        // Spec/plan content is included.
        let alpha = entries
            .iter()
            .find(|e| e.id == "001-alpha-phase-2")
            .unwrap();
        assert!(alpha.prompt.contains("alpha spec"));
        assert!(alpha.prompt.contains("alpha plan"));

        let beta = entries.iter().find(|e| e.id == "002-beta-T010").unwrap();
        assert!(beta.prompt.contains("beta spec"));
        // No plan.md for beta — plan section is absent.
        assert!(!beta.prompt.contains("## Implementation Plan"));
    }

    #[test]
    fn scan_advances_phase_when_phase_one_clears() {
        let tmp = tempfile::tempdir().unwrap();
        let specs_dir = tmp.path().join("specs");
        let feat = specs_dir.join("001-feature");
        fs::create_dir_all(&feat).unwrap();
        let tasks_path = feat.join("tasks.md");

        // Initial state: phase 1 has one incomplete; phase 2 deferred.
        fs::write(
            &tasks_path,
            "## Phase 1: Setup\n- [ ] T001 a\n## Phase 2: Build\n- [ ] T002 b\n",
        )
        .unwrap();
        let backend = SpecKitBackend;
        let entries = backend.scan(&specs_dir).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "001-feature-phase-1");

        // Clear phase 1 — phase 2 becomes current.
        fs::write(
            &tasks_path,
            "## Phase 1: Setup\n- [x] T001 a\n## Phase 2: Build\n- [ ] T002 b\n",
        )
        .unwrap();
        let entries = backend.scan(&specs_dir).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "001-feature-phase-2");
    }

    // --- [HUMAN] marker ---

    #[test]
    fn human_marker_parses_in_any_position_and_case() {
        let cases = [
            ("- [ ] T005 [HUMAN] Register the app", false, true),
            ("- [ ] T005 [human] Register the app", false, true),
            ("- [ ] T005 [P] [HUMAN] Register the app", true, true),
            ("- [ ] T005 [Human] [P] Register the app", true, true),
            ("- [x] T005 [HUMAN] Register the app", false, true),
            ("- [ ] T005 [P] Register the app", true, false),
            ("- [ ] T005 Register the app", false, false),
        ];
        for (line, p, human) in cases {
            let phases = parse_tasks_md(line);
            let t = &phases[0].tasks[0];
            assert_eq!(t.id, "T005", "{line}");
            assert_eq!(t.p_marker, p, "{line}");
            assert_eq!(t.human, human, "{line}");
            assert_eq!(t.description, "Register the app", "{line}");
        }
    }

    #[test]
    fn human_task_is_left_out_of_the_consolidated_list() {
        let feat = feature_fixture(
            "003-users",
            "## Phase 1: Setup\n\
             - [ ] T004 Create schema\n\
             - [ ] T005 [HUMAN] Register the OAuth app\n",
        );
        let entries = decompose_feature(&feat);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].prompt.contains("T004"));
        assert!(!entries[0].prompt.contains("T005"));
    }

    #[test]
    fn phase_of_only_human_tasks_produces_no_entry_and_waits() {
        let feat = feature_fixture(
            "003-users",
            "## Phase 1: Setup\n\
             - [x] T001 done\n\
             - [ ] T010 [HUMAN] [P] Approve copy\n\
             ## Phase 2: Build\n\
             - [ ] T011 later\n",
        );
        assert!(decompose_feature(&feat).is_empty());
        assert_eq!(waiting_on_human(&feat), Some(vec!["T010".to_string()]));
    }

    #[test]
    fn a_phase_with_worker_tasks_is_not_waiting() {
        let feat = feature_fixture(
            "003-users",
            "## Phase 1: Setup\n- [ ] T004 work\n- [ ] T005 [HUMAN] sign off\n",
        );
        assert_eq!(waiting_on_human(&feat), None);
    }

    // --- parallel-ready [P] ---

    /// (tasks.md body, task ids with their own entry, consolidated ids in order)
    #[test]
    fn parallel_ready_rule() {
        let cases: [(&str, &[&str], &[&str]); 6] = [
            (
                "- [ ] T004 Create models\n- [ ] T005 [P] Add login form\n- [ ] T006 [P] Add list view\n",
                &[],
                &["T004", "T005", "T006"],
            ),
            (
                "- [ ] T001 [P] Add lint config\n- [ ] T002 Create models\n",
                &["T001"],
                &["T002"],
            ),
            (
                "- [ ] T009 [P] Add store\n- [ ] T010 [P] Add view using the store from T009\n",
                &["T009"],
                &["T010"],
            ),
            (
                "- [x] T009 [P] Add store\n- [ ] T010 [P] Add view using T009\n",
                &["T010"],
                &[],
            ),
            // A human task before a [P] task does not hold it back.
            (
                "- [ ] T001 [HUMAN] Sign off\n- [ ] T002 [P] Add form\n",
                &["T002"],
                &[],
            ),
            // A completed sequential task does not hold a [P] task back.
            (
                "- [x] T001 Create models\n- [ ] T002 [P] Add form\n- [ ] T003 [P] Add list\n",
                &["T002", "T003"],
                &[],
            ),
        ];
        for (body, singles, consolidated) in cases {
            let feat = feature_fixture("003-users", &format!("## Phase 2: Build\n{body}"));
            let entries = decompose_feature(&feat);
            let single_ids: Vec<&str> = entries
                .iter()
                .filter(|e| e.branch.starts_with("task/"))
                .map(|e| e.id.trim_start_matches("003-users-"))
                .collect();
            assert_eq!(single_ids, singles, "{body}");
            let phase = entries.iter().find(|e| e.branch.starts_with("phase/"));
            match phase {
                None => assert!(consolidated.is_empty(), "{body}"),
                Some(entry) => {
                    // The consolidated worker's own list ends where the
                    // list of `[P]` entries running beside it begins.
                    let task_list = entry.prompt.split("## Your Task").nth(1).unwrap();
                    let task_list = task_list.split(PHASE_PARALLEL_ENTRIES).next().unwrap();
                    let positions: Vec<usize> = consolidated
                        .iter()
                        .map(|id| task_list.find(&format!("- {id} —")).expect(id))
                        .collect();
                    assert!(positions.is_sorted(), "{body}: order {positions:?}");
                    for id in singles {
                        assert!(!task_list.contains(&format!("- {id} —")), "{body}");
                    }
                }
            }
        }
    }

    // --- sibling list ---

    #[test]
    fn p_prompt_lists_its_siblings_with_the_no_import_rule() {
        let feat = feature_fixture(
            "003-users",
            "## Phase 2: Build\n- [ ] T009 [P] Add store\n- [ ] T010 [P] Add form\n",
        );
        let entries = decompose_feature(&feat);
        let t009 = entries.iter().find(|e| e.id == "003-users-T009").unwrap();
        assert!(t009.prompt.contains(PARALLEL_SIBLINGS));
        assert!(
            t009.prompt
                .contains("- T010 — Add form (branch `task/t010-add-form`)"),
            "{}",
            t009.prompt
        );
        assert!(!t009.prompt.contains("- T009 —"));
        assert!(PARALLEL_SIBLINGS.contains("not available"));
        assert!(PARALLEL_SIBLINGS.contains("ask the orchestrator"));
    }

    #[test]
    fn a_lone_p_task_has_no_sibling_list() {
        let feat = feature_fixture(
            "003-users",
            "## Phase 2: Build\n- [ ] T009 [P] Add store\n- [ ] T010 Wire it\n",
        );
        let entries = decompose_feature(&feat);
        let t009 = entries.iter().find(|e| e.id == "003-users-T009").unwrap();
        assert!(!t009.prompt.contains("Running in parallel"));
    }

    // --- phase siblings: consolidated <-> [P] ---

    const POKER_PHASE: &str = "## Phase 3: Cards\n\
        - [ ] T019 [P] Create PokerCard component\n\
        - [ ] T020 [P] Create CardDeck component\n\
        - [ ] T021 Implement card selection logic\n\
        - [ ] T027 Add mobile touch optimization for cards\n";

    fn entry<'a>(entries: &'a [SpecEntry], id: &str) -> &'a SpecEntry {
        entries.iter().find(|e| e.id == id).unwrap()
    }

    fn your_task(prompt: &str) -> &str {
        prompt.split("## Your Task").nth(1).unwrap()
    }

    #[test]
    fn consolidated_prompt_lists_the_phase_p_entries_with_the_no_build_rule() {
        let feat = feature_fixture("004-poker", POKER_PHASE);
        let entries = decompose_feature(&feat);
        let phase = entry(&entries, "004-poker-phase-3");
        let task = your_task(&phase.prompt);
        assert!(task.contains(PHASE_PARALLEL_ENTRIES), "{task}");
        for (id, desc) in [
            ("T019", "Create PokerCard component"),
            ("T020", "Create CardDeck component"),
        ] {
            let branch = &entry(&entries, &format!("004-poker-{id}")).branch;
            assert!(branch.starts_with("task/"));
            assert!(
                task.contains(&format!("- {id} — {desc} (branch `{branch}`)")),
                "{task}"
            );
        }
        assert!(PHASE_PARALLEL_ENTRIES.contains("Do not implement, re-declare or extend"));
        assert!(PHASE_PARALLEL_ENTRIES.contains("ask the orchestrator"));
        // Its own list and the sequential instruction are kept, in order.
        let t21 = task
            .find("- T021 — Implement card selection logic")
            .unwrap();
        let t27 = task.find("- T027 — Add mobile touch optimization").unwrap();
        assert!(t21 < t27);
        assert!(task.contains(CONSOLIDATED_FOOTER));
    }

    #[test]
    fn consolidated_prompt_without_p_entries_has_no_p_list() {
        let feat = feature_fixture(
            "004-poker",
            "## Phase 3: Cards\n- [ ] T021 a\n- [ ] T022 b\n",
        );
        let entries = decompose_feature(&feat);
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].prompt.contains("Running beside you"));
    }

    #[test]
    fn a_p_task_that_is_not_parallel_ready_is_not_listed_as_an_entry() {
        let feat = feature_fixture(
            "004-poker",
            "## Phase 3: Cards\n- [ ] T011 Create models\n- [ ] T012 [P] Add store\n",
        );
        let entries = decompose_feature(&feat);
        assert_eq!(entries.len(), 1);
        let task = your_task(&entries[0].prompt);
        assert!(task.contains("- T012 — Add store"), "{task}");
        assert!(!task.contains("Running beside you"), "{task}");
        assert!(!task.contains("(branch `task/t012"), "{task}");
    }

    #[test]
    fn p_prompt_names_the_phase_entry_and_its_tasks() {
        let feat = feature_fixture("004-poker", POKER_PHASE);
        let entries = decompose_feature(&feat);
        let phase_branch = &entry(&entries, "004-poker-phase-3").branch;
        assert!(phase_branch.starts_with("phase/"));
        let task = your_task(&entry(&entries, "004-poker-T019").prompt);
        assert!(task.contains(&format!("`{phase_branch}`")), "{task}");
        assert!(
            task.contains("- T021 — Implement card selection logic"),
            "{task}"
        );
        assert!(
            task.contains("- T027 — Add mobile touch optimization for cards"),
            "{task}"
        );
        assert!(PHASE_ENTRY.contains("Do not build them"));
    }

    #[test]
    fn p_prompt_in_a_phase_of_only_p_tasks_names_no_phase_entry() {
        let feat = feature_fixture(
            "004-poker",
            "## Phase 3: Cards\n- [ ] T019 [P] Add card\n- [ ] T020 [P] Add deck\n",
        );
        let entries = decompose_feature(&feat);
        assert!(entries.iter().all(|e| e.branch.starts_with("task/")));
        for e in &entries {
            assert!(!e.prompt.contains("The phase worker"), "{}", e.prompt);
            assert!(!e.prompt.contains("phase/"), "{}", e.prompt);
        }
    }

    // --- branch cap ---

    #[test]
    fn cap_segment_cuts_at_a_word_boundary() {
        let cases = [
            (
                "t009-add-login-form-component",
                "t009-add-login-form-component",
            ),
            (
                "t012-implement-the-websocket-reconnection-handler-with-exponential",
                "t012-implement-the-websocket-reconnection",
            ),
            (&"a".repeat(60), &"a".repeat(48)),
            (
                "t001-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa_-bbbbbbbbbb",
                "t001-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            ),
        ];
        for (input, want) in cases {
            let got = cap_segment(input, BRANCH_SEGMENT_CAP);
            assert_eq!(got, want, "{input}");
            assert!(got.len() <= BRANCH_SEGMENT_CAP);
        }
    }

    #[test]
    fn long_task_description_yields_a_short_branch() {
        let feat = feature_fixture(
            "004-voting",
            "## Phase 1: Setup\n- [ ] T012 [P] Implement the websocket reconnection handler with exponential backoff and jitter for the voting room\n",
        );
        let entries = decompose_feature(&feat);
        assert_eq!(
            entries[0].branch,
            "task/t012-implement-the-websocket-reconnection"
        );
        assert!(entries[0].branch["task/".len()..].len() <= BRANCH_SEGMENT_CAP);
    }

    #[test]
    fn capped_branch_collision_refuses_the_scan_naming_both_ids() {
        // `task/` branches carry no feature name, so the same task id in two
        // features meets once the cap drops the words that told them apart.
        let tmp = tempfile::tempdir().unwrap();
        let long = "implement the websocket reconnection handler";
        for (dir, tail) in [("001-rooms", "with backoff"), ("002-votes", "with jitter")] {
            let feat = tmp.path().join(dir);
            fs::create_dir(&feat).unwrap();
            fs::write(
                feat.join("tasks.md"),
                format!("## Phase 1: Setup\n- [ ] T012 [P] {long} {tail}\n"),
            )
            .unwrap();
        }
        let backend = SpecKitBackend;
        for result in [
            backend.scan(tmp.path()).map(|_| ()),
            backend
                .plan_all(tmp.path(), WaveMode::AllFeatures)
                .map(|_| ()),
        ] {
            let err = result.unwrap_err().to_string();
            assert!(err.contains("001-rooms-T012"), "{err}");
            assert!(err.contains("002-votes-T012"), "{err}");
        }
    }

    #[test]
    fn identical_uncapped_branches_are_not_a_cap_collision() {
        let tmp = tempfile::tempdir().unwrap();
        for dir in ["001-rooms", "002-votes"] {
            let feat = tmp.path().join(dir);
            fs::create_dir(&feat).unwrap();
            fs::write(
                feat.join("tasks.md"),
                "## Phase 1: Setup\n- [ ] T001 [P] build\n",
            )
            .unwrap();
        }
        assert_eq!(SpecKitBackend.scan(tmp.path()).unwrap().len(), 2);
    }

    // --- plan_wave ---

    fn open_feature(dir: &str, body: &str) -> Feature {
        feature_fixture(dir, &format!("## Phase 1: Setup\n{body}"))
    }

    fn launched_features(plan: &WavePlan) -> Vec<String> {
        let mut out: Vec<String> = plan.launch.iter().map(|e| feature_id_of(&e.id)).collect();
        out.dedup();
        out
    }

    #[test]
    fn feature_wave_launches_the_first_open_feature_and_holds_the_rest() {
        let features = [
            feature_fixture("000-done", "## Phase 1: Setup\n- [x] T001 done\n"),
            open_feature("001-setup", "- [ ] T001 a\n"),
            open_feature("002-voting", "- [ ] T001 b\n"),
            open_feature("003-users", "- [ ] T001 c\n"),
        ];
        let plan = plan_wave(&features, WaveMode::Feature);
        assert_eq!(launched_features(&plan), ["001-setup"]);
        let held: Vec<(&str, u32, &str)> = plan
            .held
            .iter()
            .map(|h| (h.feature.as_str(), h.phase_number, h.phase_name.as_str()))
            .collect();
        assert_eq!(
            held,
            [("002-voting", 1, "Setup"), ("003-users", 1, "Setup")]
        );
        assert!(plan.waiting.is_empty());
    }

    #[test]
    fn all_features_wave_launches_every_current_phase() {
        let features = [
            open_feature("001-setup", "- [ ] T001 a\n"),
            open_feature("002-voting", "- [ ] T001 b\n"),
            open_feature("003-users", "- [ ] T001 c\n"),
        ];
        let plan = plan_wave(&features, WaveMode::AllFeatures);
        assert_eq!(
            launched_features(&plan),
            ["001-setup", "002-voting", "003-users"]
        );
        assert!(plan.held.is_empty());
    }

    #[test]
    fn a_feature_waiting_on_a_human_holds_the_wave() {
        let features = [
            open_feature("001-setup", "- [ ] T010 [HUMAN] [P] Approve copy\n"),
            open_feature("002-voting", "- [ ] T001 b\n"),
        ];
        let plan = plan_wave(&features, WaveMode::Feature);
        assert!(plan.launch.is_empty());
        assert_eq!(plan.waiting.len(), 1);
        assert_eq!(plan.waiting[0].feature, "001-setup");
        assert_eq!(plan.waiting[0].tasks, ["T010"]);
        assert_eq!(plan.held.len(), 1);
        let report = plan.report_lines().join("\n");
        assert!(
            report.contains("waiting on a human: 001-setup (T010)"),
            "{report}"
        );
        assert!(
            report.contains("held: 002-voting (phase 1: Setup)"),
            "{report}"
        );
    }

    #[test]
    fn a_short_task_id_in_a_description_folds_like_a_long_one() {
        let feat = feature_fixture(
            "003-users",
            "## Phase 2: Build\n- [ ] T9 [P] Add store\n- [ ] T10 [P] Add view using T9\n",
        );
        let ids: Vec<String> = decompose_feature(&feat)
            .into_iter()
            .filter(|e| e.branch.starts_with("task/"))
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, ["003-users-T9"]);
    }

    #[test]
    fn a_held_feature_branch_collision_refuses_the_wave() {
        // 002 and 003 collide under the cap; only 001 launches now, but the
        // held two launch together later.
        let tmp = tempfile::tempdir().unwrap();
        let long = "implement the websocket reconnection handler";
        for (dir, body) in [
            ("001-setup", "- [ ] T001 Scaffold\n".to_string()),
            ("002-rooms", format!("- [ ] T012 [P] {long} with backoff\n")),
            ("003-votes", format!("- [ ] T012 [P] {long} with jitter\n")),
        ] {
            let feat = tmp.path().join(dir);
            fs::create_dir(&feat).unwrap();
            fs::write(feat.join("tasks.md"), format!("## Phase 1: Setup\n{body}")).unwrap();
        }
        for mode in [WaveMode::Feature, WaveMode::AllFeatures] {
            assert!(
                SpecKitBackend.plan_all(tmp.path(), mode).is_err(),
                "{mode:?}"
            );
        }
    }
}
