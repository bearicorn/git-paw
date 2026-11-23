//! Session-state reconciliation: the pure decision behind `git paw doctor`'s
//! Session group and `git paw doctor --fix`.
//!
//! A session record ([`Session`]) and its per-repo discovery file
//! ([`RepoSessionFile`]) describe what git-paw believes. [`Observations`] say
//! what is actually there — the terminal session and its surfaces, git's
//! worktree registrations, the broker, the filesystem — gathered by the
//! caller through its ports. [`reconcile`] compares the two and returns every
//! [`Drift`]; [`repair_plan`] decides which drifts `--fix` may repair. Neither
//! performs I/O: paths are compared by plain equality, so the caller
//! canonicalizes them while observing ([`Observations::canonical_paths`]), and
//! every decision is table-testable from fixtures.
//!
//! An observation that could not be made never produces drift: a terminal
//! backend that cannot be asked is not evidence the session died.
//!
//! This is not the receipt-staleness probe `status`, `start` and
//! `purge --stale` use; that stays a single liveness call.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{RepoSessionFile, Session, SessionStatus};

/// The highest session-file `schema_version` this binary understands:
/// [`super::wire::SCHEMA_VERSION`]. A file that declares none is version 1.
pub const SUPPORTED_SESSION_SCHEMA: u64 = super::wire::SCHEMA_VERSION as u64;

/// How old a session temp file must be before it counts as left over. A
/// younger one may belong to a save still in flight.
pub const TEMP_FILE_MIN_AGE: Duration = Duration::from_secs(60);

/// What the terminal backend says about the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalObs {
    /// The terminal session exists and an agent CLI still runs (or the launch
    /// grace period has not passed).
    Alive,
    /// The terminal session exists but every agent CLI has exited.
    AgentsExited,
    /// The terminal session is determinately gone.
    Gone,
    /// The backend could not be asked.
    Indeterminate,
}

impl TerminalObs {
    /// Whether the terminal session exists.
    #[must_use]
    pub fn is_up(self) -> bool {
        matches!(self, Self::Alive | Self::AgentsExited)
    }
}

/// One live surface of the session: its layout position and the working tree
/// it runs in, when the backend can tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceObs {
    /// The surface's position in the session layout.
    pub position: usize,
    /// The working tree the surface's process runs in.
    pub owner: Option<PathBuf>,
}

/// One worktree git has registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationObs {
    /// The registered worktree path.
    pub path: PathBuf,
    /// Whether git marks the registration prunable (its directory is gone).
    pub prunable: bool,
}

/// One registration `git worktree prune --dry-run` would remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneCandidate {
    /// The registration's id under git's `worktrees/` metadata directory.
    pub id: String,
    /// The worktree path the registration points at, when it could be read.
    pub path: Option<PathBuf>,
}

/// What answers on the session's recorded broker address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrokerObs {
    /// The record names no broker.
    NotRecorded,
    /// The probe reached no verdict (it timed out).
    Indeterminate,
    /// No git-paw broker answers `/status` there.
    Unreachable {
        /// The probed broker URL.
        url: String,
    },
    /// A git-paw broker for this repository answers.
    ThisRepo,
    /// A git-paw broker answers for another repository, or reports none.
    OtherRepo {
        /// The probed broker URL.
        url: String,
        /// The repository the broker reported serving, if any.
        repo_root: Option<String>,
    },
}

/// A session temp file (`<session>.json.*.tmp`) in the sessions directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TempFileObs {
    /// The file's path.
    pub path: PathBuf,
    /// Its age, or `None` when its modification time could not be read.
    pub age: Option<Duration>,
}

/// Everything observed about a session, gathered by the caller.
///
/// Every field that may be unobservable is an `Option`; `None` means "could
/// not look" and yields no drift.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observations {
    /// The repository root, canonical (`.git-paw/worktrees/` under it is
    /// git-paw-owned).
    pub repo_root: PathBuf,
    /// The canonical form of each recorded worktree path that could be
    /// canonicalized; a recorded path missing here compares as written.
    pub canonical_paths: BTreeMap<PathBuf, PathBuf>,
    /// The terminal session's liveness.
    pub terminal: TerminalObs,
    /// The session's live surfaces, with canonical owners.
    pub surfaces: Option<Vec<SurfaceObs>>,
    /// The recorded worktree paths that exist on disk. A recorded path that is
    /// neither here nor in [`Self::missing_dirs`] was not checked.
    pub existing_dirs: BTreeSet<PathBuf>,
    /// The recorded worktree paths that do not exist on disk.
    pub missing_dirs: BTreeSet<PathBuf>,
    /// Every worktree git has registered, with canonical paths where the
    /// directory exists.
    pub registrations: Option<Vec<RegistrationObs>>,
    /// What `git worktree prune --dry-run` would remove.
    pub prune_dry_run: Option<Vec<PruneCandidate>>,
    /// The broker on the recorded address.
    pub broker: BrokerObs,
    /// The directories directly under `<repo>/.git-paw/worktrees/`,
    /// canonical.
    pub worktree_dir_entries: Vec<PathBuf>,
    /// The session's temp files in the sessions directory.
    pub temp_files: Vec<TempFileObs>,
    /// The `schema_version` the session file declares (`None` = absent = 1).
    pub session_schema: Option<u64>,
}

impl Observations {
    /// The `.git-paw/worktrees/` directory of the repository.
    #[must_use]
    pub fn owned_worktrees_root(&self) -> PathBuf {
        self.repo_root.join(".git-paw").join("worktrees")
    }

    /// The canonical form of recorded worktree path `p`, or `p` itself.
    #[must_use]
    pub fn canonical<'a>(&'a self, p: &'a Path) -> &'a Path {
        self.canonical_paths.get(p).map_or(p, PathBuf::as_path)
    }
}

/// One way the record and the world disagree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drift {
    /// The record says active or paused, but the terminal session is gone.
    SessionGone {
        /// The session name.
        session: String,
        /// The recorded status.
        status: SessionStatus,
    },
    /// A recorded worktree's directory does not exist.
    WorktreeMissing {
        /// The worktree's branch.
        branch: String,
        /// The recorded path.
        path: PathBuf,
        /// Whether the terminal session was determinately gone.
        session_gone: bool,
    },
    /// git still registers a git-paw-owned worktree whose directory is gone.
    RegistrationStale {
        /// The registered path.
        path: PathBuf,
    },
    /// A recorded agent's worktree exists but no live surface runs in it.
    SurfaceMissing {
        /// The agent's branch.
        branch: String,
        /// Its worktree path.
        path: PathBuf,
    },
    /// The terminal session is up but every agent CLI has exited.
    AgentsExited {
        /// The session name.
        session: String,
    },
    /// A directory under `.git-paw/worktrees/` that the record does not list.
    UntrackedWorktree {
        /// The directory.
        path: PathBuf,
    },
    /// The recorded broker does not answer.
    BrokerUnreachable {
        /// The probed URL.
        url: String,
    },
    /// The recorded broker address answers for another repository.
    BrokerForeign {
        /// The probed URL.
        url: String,
        /// The repository it reported, if any.
        repo_root: Option<String>,
    },
    /// The discovery file is missing or lists different agents than the record.
    DiscoveryStale {
        /// Why it is out of sync.
        reason: String,
    },
    /// A session temp file older than [`TEMP_FILE_MIN_AGE`].
    TempLeftover {
        /// The file.
        path: PathBuf,
    },
    /// The session file declares a schema newer than this binary supports.
    NewerSchema {
        /// The declared version.
        declared: u64,
    },
}

/// The drift kinds, in report order. Each becomes one doctor check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DriftKind {
    /// [`Drift::NewerSchema`].
    NewerSchema,
    /// [`Drift::SessionGone`].
    SessionGone,
    /// [`Drift::AgentsExited`].
    AgentsExited,
    /// [`Drift::WorktreeMissing`].
    WorktreeMissing,
    /// [`Drift::RegistrationStale`].
    RegistrationStale,
    /// [`Drift::SurfaceMissing`].
    SurfaceMissing,
    /// [`Drift::UntrackedWorktree`].
    UntrackedWorktree,
    /// [`Drift::BrokerUnreachable`].
    BrokerUnreachable,
    /// [`Drift::BrokerForeign`].
    BrokerForeign,
    /// [`Drift::DiscoveryStale`].
    DiscoveryStale,
    /// [`Drift::TempLeftover`].
    TempLeftover,
}

impl DriftKind {
    /// Every kind, in report order.
    pub const ALL: [Self; 11] = [
        Self::NewerSchema,
        Self::SessionGone,
        Self::AgentsExited,
        Self::WorktreeMissing,
        Self::RegistrationStale,
        Self::SurfaceMissing,
        Self::UntrackedWorktree,
        Self::BrokerUnreachable,
        Self::BrokerForeign,
        Self::DiscoveryStale,
        Self::TempLeftover,
    ];

    /// The check-id suffix: `session.<slug>`.
    #[must_use]
    pub fn slug(self) -> &'static str {
        match self {
            Self::NewerSchema => "newer-schema",
            Self::SessionGone => "gone",
            Self::AgentsExited => "agents-exited",
            Self::WorktreeMissing => "worktree-missing",
            Self::RegistrationStale => "registration-stale",
            Self::SurfaceMissing => "surface-missing",
            Self::UntrackedWorktree => "untracked-worktree",
            Self::BrokerUnreachable => "broker-unreachable",
            Self::BrokerForeign => "broker-foreign",
            Self::DiscoveryStale => "discovery-stale",
            Self::TempLeftover => "temp-leftover",
        }
    }
}

impl Drift {
    /// This drift's kind.
    #[must_use]
    pub fn kind(&self) -> DriftKind {
        match self {
            Self::SessionGone { .. } => DriftKind::SessionGone,
            Self::WorktreeMissing { .. } => DriftKind::WorktreeMissing,
            Self::RegistrationStale { .. } => DriftKind::RegistrationStale,
            Self::SurfaceMissing { .. } => DriftKind::SurfaceMissing,
            Self::AgentsExited { .. } => DriftKind::AgentsExited,
            Self::UntrackedWorktree { .. } => DriftKind::UntrackedWorktree,
            Self::BrokerUnreachable { .. } => DriftKind::BrokerUnreachable,
            Self::BrokerForeign { .. } => DriftKind::BrokerForeign,
            Self::DiscoveryStale { .. } => DriftKind::DiscoveryStale,
            Self::TempLeftover { .. } => DriftKind::TempLeftover,
            Self::NewerSchema { .. } => DriftKind::NewerSchema,
        }
    }
}

/// The recorded agents whose worktree no live surface owns.
///
/// `agents` are `(branch, worktree)` pairs; `owners` are the working trees the
/// live surfaces run in. A surface owns an agent when its working tree equals
/// the agent's worktree; callers canonicalize both sides first.
#[must_use]
pub fn agents_without_surface(agents: &[(String, PathBuf)], owners: &[PathBuf]) -> Vec<String> {
    agents
        .iter()
        .filter(|(_, wt)| !owners.contains(wt))
        .map(|(branch, _)| branch.clone())
        .collect()
}

/// Compares `record` (and its discovery file, `None` when absent or
/// unreadable) with `obs` and returns every drift, in [`DriftKind::ALL`]
/// order.
#[must_use]
pub fn reconcile(
    record: &Session,
    discovery: Option<&RepoSessionFile>,
    obs: &Observations,
) -> Vec<Drift> {
    let mut drifts = Vec::new();
    let recorded: Vec<(String, PathBuf)> = record
        .worktrees
        .iter()
        .map(|w| (w.branch.clone(), w.worktree_path.as_path().to_path_buf()))
        .collect();
    let recorded_paths: BTreeSet<&Path> = recorded.iter().map(|(_, p)| obs.canonical(p)).collect();
    let missing_paths: BTreeSet<&Path> =
        obs.missing_dirs.iter().map(|p| obs.canonical(p)).collect();
    let session_up = obs.terminal.is_up();
    let session_gone = obs.terminal == TerminalObs::Gone;
    let meant_running = matches!(record.status, SessionStatus::Active | SessionStatus::Paused);

    if let Some(declared) = obs.session_schema
        && declared > SUPPORTED_SESSION_SCHEMA
    {
        drifts.push(Drift::NewerSchema { declared });
    }

    if session_gone && meant_running {
        drifts.push(Drift::SessionGone {
            session: record.session_name.to_string(),
            status: record.status.clone(),
        });
    }

    if obs.terminal == TerminalObs::AgentsExited && meant_running && !record.worktrees.is_empty() {
        drifts.push(Drift::AgentsExited {
            session: record.session_name.to_string(),
        });
    }

    for (branch, path) in &recorded {
        if obs.missing_dirs.contains(path) {
            drifts.push(Drift::WorktreeMissing {
                branch: branch.clone(),
                path: path.clone(),
                session_gone,
            });
        }
    }

    if let Some(registrations) = &obs.registrations {
        let owned_root = obs.owned_worktrees_root();
        for reg in registrations {
            let owned =
                recorded_paths.contains(reg.path.as_path()) || reg.path.starts_with(&owned_root);
            let gone = reg.prunable || missing_paths.contains(reg.path.as_path());
            if owned && gone {
                drifts.push(Drift::RegistrationStale {
                    path: reg.path.clone(),
                });
            }
        }
    }

    if session_up && let Some(surfaces) = &obs.surfaces {
        let owners: Vec<PathBuf> = surfaces.iter().filter_map(|s| s.owner.clone()).collect();
        let present: Vec<(String, PathBuf)> = recorded
            .iter()
            .filter(|(_, p)| obs.existing_dirs.contains(p))
            .map(|(b, p)| (b.clone(), obs.canonical(p).to_path_buf()))
            .collect();
        for branch in agents_without_surface(&present, &owners) {
            if let Some((_, path)) = recorded.iter().find(|(b, _)| *b == branch) {
                drifts.push(Drift::SurfaceMissing {
                    branch,
                    path: path.clone(),
                });
            }
        }
    }

    for dir in &obs.worktree_dir_entries {
        if !recorded_paths.contains(dir.as_path()) {
            drifts.push(Drift::UntrackedWorktree { path: dir.clone() });
        }
    }

    match &obs.broker {
        BrokerObs::Unreachable { url } if session_up && record.status == SessionStatus::Active => {
            drifts.push(Drift::BrokerUnreachable { url: url.clone() });
        }
        BrokerObs::OtherRepo { url, repo_root } => drifts.push(Drift::BrokerForeign {
            url: url.clone(),
            repo_root: repo_root.clone(),
        }),
        _ => {}
    }

    if session_up && let Some(reason) = discovery_mismatch(record, discovery) {
        drifts.push(Drift::DiscoveryStale { reason });
    }

    for temp in &obs.temp_files {
        if temp.age.is_some_and(|age| age >= TEMP_FILE_MIN_AGE) {
            drifts.push(Drift::TempLeftover {
                path: temp.path.clone(),
            });
        }
    }

    drifts.sort_by_key(Drift::kind);
    drifts
}

/// The drift kinds [`reconcile`] could not evaluate because an observation
/// they need could not be made, in [`DriftKind::ALL`] order. Such a kind
/// yields no drift, and is reported as not evaluated rather than as clean.
#[must_use]
pub fn unobserved_kinds(record: &Session, obs: &Observations) -> Vec<DriftKind> {
    let terminal_unknown = obs.terminal == TerminalObs::Indeterminate;
    let unchecked_dir = record.worktrees.iter().any(|w| {
        !obs.existing_dirs.contains(w.worktree_path.as_path())
            && !obs.missing_dirs.contains(w.worktree_path.as_path())
    });
    let broker_unknown = obs.broker == BrokerObs::Indeterminate;
    DriftKind::ALL
        .into_iter()
        .filter(|kind| match kind {
            DriftKind::SessionGone | DriftKind::AgentsExited | DriftKind::DiscoveryStale => {
                terminal_unknown
            }
            DriftKind::SurfaceMissing => {
                terminal_unknown || (obs.terminal.is_up() && obs.surfaces.is_none())
            }
            DriftKind::WorktreeMissing => unchecked_dir,
            DriftKind::RegistrationStale => obs.registrations.is_none(),
            DriftKind::BrokerUnreachable => terminal_unknown || broker_unknown,
            DriftKind::BrokerForeign => broker_unknown,
            DriftKind::NewerSchema | DriftKind::UntrackedWorktree | DriftKind::TempLeftover => {
                false
            }
        })
        .collect()
}

/// Why the discovery file disagrees with the record, or `None` when it agrees.
fn discovery_mismatch(record: &Session, discovery: Option<&RepoSessionFile>) -> Option<String> {
    let Some(file) = discovery else {
        return Some("the discovery file is missing".to_string());
    };
    let expected: BTreeSet<(String, &Path)> = record
        .worktrees
        .iter()
        .map(|w| {
            (
                crate::domain::BranchName::new(&w.branch)
                    .agent_id()
                    .into_string(),
                w.worktree_path.as_path(),
            )
        })
        .collect();
    let listed: BTreeSet<(String, &Path)> = file
        .agents
        .iter()
        .map(|a| (a.branch_id.clone(), a.worktree_path.as_path()))
        .collect();
    (expected != listed || file.agents.len() != record.worktrees.len()).then(|| {
        format!(
            "the discovery file lists {} agent(s); the record has {}",
            file.agents.len(),
            record.worktrees.len()
        )
    })
}

/// A repair `--fix` may apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Repair {
    /// Set the session's status to `stopped`.
    MarkStopped,
    /// Drop the record entry (and discovery-file row) of a missing worktree.
    DropWorktreeEntry {
        /// The entry's branch.
        branch: String,
        /// Its recorded path.
        path: PathBuf,
    },
    /// Run `git worktree prune`.
    PruneRegistrations,
    /// Rewrite the discovery file from the record and the live surfaces.
    RewriteDiscovery,
    /// Delete a leftover session temp file.
    DeleteTempFile {
        /// The file.
        path: PathBuf,
    },
}

impl Repair {
    /// The kebab-case action name used in the `repairs` JSON array.
    #[must_use]
    pub fn action(&self) -> &'static str {
        match self {
            Self::MarkStopped => "mark-stopped",
            Self::DropWorktreeEntry { .. } => "drop-worktree-entry",
            Self::PruneRegistrations => "prune-registrations",
            Self::RewriteDiscovery => "rewrite-discovery",
            Self::DeleteTempFile { .. } => "delete-temp-file",
        }
    }

    /// The drift kind this repair resolves.
    #[must_use]
    pub fn kind(&self) -> DriftKind {
        match self {
            Self::MarkStopped => DriftKind::SessionGone,
            Self::DropWorktreeEntry { .. } => DriftKind::WorktreeMissing,
            Self::PruneRegistrations => DriftKind::RegistrationStale,
            Self::RewriteDiscovery => DriftKind::DiscoveryStale,
            Self::DeleteTempFile { .. } => DriftKind::TempLeftover,
        }
    }
}

/// One entry of the repair plan: a repair to apply, or one considered and
/// skipped with the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedRepair {
    /// The repair.
    pub repair: Repair,
    /// Why it is skipped, or `None` when it is to be applied.
    pub skip: Option<String>,
}

impl PlannedRepair {
    fn apply(repair: Repair) -> Self {
        Self { repair, skip: None }
    }

    fn skip(repair: Repair, reason: impl Into<String>) -> Self {
        Self {
            repair,
            skip: Some(reason.into()),
        }
    }
}

/// Decides which of `drifts` `--fix` repairs.
///
/// Only the session status, the record's missing-worktree entries, git-paw's
/// own stale registrations, the discovery file and leftover temp files are
/// ever repaired; every other drift stays report-only. A session file from a
/// newer schema is never written, so it suppresses every repair.
#[must_use]
pub fn repair_plan(record: &Session, drifts: &[Drift], obs: &Observations) -> Vec<PlannedRepair> {
    if drifts.iter().any(|d| d.kind() == DriftKind::NewerSchema) {
        return Vec::new();
    }
    let mut plan = Vec::new();
    for drift in drifts {
        match drift {
            Drift::SessionGone { .. } => plan.push(PlannedRepair::apply(Repair::MarkStopped)),
            Drift::WorktreeMissing {
                branch,
                path,
                session_gone,
            } => {
                let repair = Repair::DropWorktreeEntry {
                    branch: branch.clone(),
                    path: path.clone(),
                };
                plan.push(if *session_gone {
                    PlannedRepair::apply(repair)
                } else {
                    PlannedRepair::skip(
                        repair,
                        "the terminal session is not determinately gone; stop it first",
                    )
                });
            }
            Drift::TempLeftover { path } => {
                plan.push(PlannedRepair::apply(Repair::DeleteTempFile {
                    path: path.clone(),
                }));
            }
            _ => {}
        }
    }

    if drifts
        .iter()
        .any(|d| d.kind() == DriftKind::RegistrationStale)
    {
        plan.push(match prune_blocker(record, obs) {
            None => PlannedRepair::apply(Repair::PruneRegistrations),
            Some(reason) => PlannedRepair::skip(Repair::PruneRegistrations, reason),
        });
    }

    if drifts.iter().any(|d| d.kind() == DriftKind::DiscoveryStale) && obs.terminal.is_up() {
        plan.push(PlannedRepair::apply(Repair::RewriteDiscovery));
    }
    plan
}

/// Why `git worktree prune` must not run, or `None` when every registration
/// its dry run would remove is git-paw-owned.
pub fn prune_blocker(record: &Session, obs: &Observations) -> Option<String> {
    let Some(candidates) = &obs.prune_dry_run else {
        return Some("the prune dry run could not be read".to_string());
    };
    if candidates.is_empty() {
        return Some("git would prune nothing".to_string());
    }
    let owned_root = obs.owned_worktrees_root();
    let foreign: Vec<String> = candidates
        .iter()
        .filter(|c| {
            !c.path.as_ref().is_some_and(|p| {
                p.starts_with(&owned_root)
                    || record
                        .worktrees
                        .iter()
                        .any(|w| obs.canonical(w.worktree_path.as_path()) == p.as_path())
            })
        })
        .map(|c| {
            c.path.as_ref().map_or_else(
                || format!("worktrees/{}", c.id),
                |p| p.display().to_string(),
            )
        })
        .collect();
    (!foreign.is_empty()).then(|| {
        format!(
            "the prune would also remove registration(s) git-paw does not own: {}",
            foreign.join(", ")
        )
    })
}

#[cfg(test)]
#[path = "reconcile_tests.rs"]
mod tests;
