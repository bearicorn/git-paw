use super::*;
use crate::session::{RepoAgentEntry, WorktreeEntry};

const REPO: &str = "/repo";
const NAME: &str = "paw-repo";

fn wt_path(name: &str) -> PathBuf {
    PathBuf::from(format!("{REPO}/.git-paw/worktrees/{name}"))
}

fn entry(branch: &str, dir: &str) -> WorktreeEntry {
    serde_json::from_value::<crate::session::wire::WorktreeEntryFile>(serde_json::json!({
        "branch": branch,
        "worktree_path": wt_path(dir),
        "cli": "claude",
    }))
    .expect("a minimal worktree entry parses")
    .into()
}

/// An active record with `feat/a`, `feat/b` and `feat/c`.
fn record() -> Session {
    let mut s: Session = crate::session::wire::decode_value(serde_json::json!({
        "session_name": NAME,
        "repo_path": REPO,
        "project_name": "repo",
        "created_at": "2024-03-23T13:20:00Z",
        "status": "active",
        "worktrees": [],
        "broker_port": 9119,
    }))
    .expect("a minimal session parses");
    s.worktrees = vec![
        entry("feat/a", "a"),
        entry("feat/b", "b"),
        entry("feat/c", "c"),
    ];
    s
}

fn discovery_for(record: &Session) -> RepoSessionFile {
    RepoSessionFile {
        schema_version: crate::session::REPO_SESSION_SCHEMA_VERSION,
        session_name: record.session_name.to_string(),
        agents: record
            .worktrees
            .iter()
            .enumerate()
            .map(|(i, w)| RepoAgentEntry {
                branch_id: crate::broker::messages::slugify_branch(&w.branch),
                worktree_path: w.worktree_path.as_path().to_path_buf(),
                cli: w.cli.clone(),
                pane_index: i + 1,
            })
            .collect(),
        orchestrator: None,
    }
}

/// Observations of a fully consistent live session for [`record`].
fn consistent() -> Observations {
    let dirs = ["a", "b", "c"].map(wt_path);
    Observations {
        repo_root: PathBuf::from(REPO),
        canonical_paths: std::collections::BTreeMap::new(),
        terminal: TerminalObs::Alive,
        surfaces: Some(
            dirs.iter()
                .enumerate()
                .map(|(i, p)| SurfaceObs {
                    position: i + 1,
                    owner: Some(p.clone()),
                })
                .collect(),
        ),
        existing_dirs: dirs.iter().cloned().collect(),
        missing_dirs: BTreeSet::new(),
        registrations: Some(
            dirs.iter()
                .map(|p| RegistrationObs {
                    path: p.clone(),
                    prunable: false,
                })
                .collect(),
        ),
        prune_dry_run: Some(Vec::new()),
        broker: BrokerObs::ThisRepo,
        worktree_dir_entries: dirs.to_vec(),
        temp_files: Vec::new(),
        session_schema: None,
    }
}

/// Removes `dir` from disk in the observations (and from git's view, as a
/// prunable registration).
fn delete_dir(obs: &mut Observations, dir: &str) {
    let path = wt_path(dir);
    obs.existing_dirs.remove(&path);
    obs.missing_dirs.insert(path.clone());
    obs.worktree_dir_entries.retain(|p| *p != path);
    for reg in obs.registrations.iter_mut().flatten() {
        if reg.path == path {
            reg.prunable = true;
        }
    }
}

fn kinds(drifts: &[Drift]) -> Vec<DriftKind> {
    drifts.iter().map(Drift::kind).collect()
}

#[test]
#[allow(clippy::too_many_lines)] // one row per drift rule — a data table
fn reconcile_decision_table() {
    type Mutate = fn(&mut Session, &mut Option<RepoSessionFile>, &mut Observations);
    let rows: &[(&str, Mutate, &[DriftKind])] = &[
        ("fully consistent", |_, _, _| {}, &[]),
        (
            "active record, terminal gone",
            |_, _, o| {
                o.terminal = TerminalObs::Gone;
                o.surfaces = Some(Vec::new());
            },
            &[DriftKind::SessionGone],
        ),
        (
            "paused record, terminal gone",
            |r, _, o| {
                r.status = SessionStatus::Paused;
                o.terminal = TerminalObs::Gone;
                o.surfaces = Some(Vec::new());
            },
            &[DriftKind::SessionGone],
        ),
        (
            "stopped record, terminal gone",
            |r, _, o| {
                r.status = SessionStatus::Stopped;
                o.terminal = TerminalObs::Gone;
                o.surfaces = Some(Vec::new());
            },
            &[],
        ),
        (
            "agents exited is not gone",
            |_, _, o| o.terminal = TerminalObs::AgentsExited,
            &[DriftKind::AgentsExited],
        ),
        (
            "indeterminate terminal yields no drift",
            |_, d, o| {
                o.terminal = TerminalObs::Indeterminate;
                o.surfaces = None;
                *d = None;
            },
            &[],
        ),
        (
            "missing worktree and missing surface are distinguished",
            |_, _, o| {
                delete_dir(o, "a");
                o.surfaces
                    .as_mut()
                    .unwrap()
                    .retain(|s| s.owner != Some(wt_path("b")));
            },
            &[
                DriftKind::WorktreeMissing,
                DriftKind::RegistrationStale,
                DriftKind::SurfaceMissing,
            ],
        ),
        (
            "discovery file lists two of three agents",
            |_, d, _| {
                d.as_mut().unwrap().agents.pop();
            },
            &[DriftKind::DiscoveryStale],
        ),
        (
            "discovery file missing on a live session",
            |_, d, _| *d = None,
            &[DriftKind::DiscoveryStale],
        ),
        (
            "discovery file missing on a gone session is not drift",
            |r, d, o| {
                r.status = SessionStatus::Stopped;
                o.terminal = TerminalObs::Gone;
                *d = None;
            },
            &[],
        ),
        (
            "foreign broker",
            |_, _, o| {
                o.broker = BrokerObs::OtherRepo {
                    url: "http://127.0.0.1:9119".into(),
                    repo_root: Some("/elsewhere".into()),
                };
            },
            &[DriftKind::BrokerForeign],
        ),
        (
            "unreachable broker on an active live session",
            |_, _, o| {
                o.broker = BrokerObs::Unreachable {
                    url: "http://127.0.0.1:9119".into(),
                };
            },
            &[DriftKind::BrokerUnreachable],
        ),
        (
            "unreachable broker on a paused session is expected",
            |r, _, o| {
                r.status = SessionStatus::Paused;
                o.broker = BrokerObs::Unreachable {
                    url: "http://127.0.0.1:9119".into(),
                };
            },
            &[],
        ),
        (
            "indeterminate broker probe",
            |_, _, o| o.broker = BrokerObs::Indeterminate,
            &[],
        ),
        (
            "newer schema",
            |_, _, o| o.session_schema = Some(SUPPORTED_SESSION_SCHEMA + 1),
            &[DriftKind::NewerSchema],
        ),
        (
            "current schema",
            |_, _, o| o.session_schema = Some(SUPPORTED_SESSION_SCHEMA),
            &[],
        ),
        (
            "untracked worktree directory",
            |_, _, o| o.worktree_dir_entries.push(wt_path("stray")),
            &[DriftKind::UntrackedWorktree],
        ),
        (
            "old temp file is left over, a young one is not",
            |_, _, o| {
                o.temp_files = vec![
                    TempFileObs {
                        path: "/s/paw-repo.json.1.0.tmp".into(),
                        age: Some(TEMP_FILE_MIN_AGE),
                    },
                    TempFileObs {
                        path: "/s/paw-repo.json.1.1.tmp".into(),
                        age: Some(Duration::from_secs(5)),
                    },
                    TempFileObs {
                        path: "/s/paw-repo.json.1.2.tmp".into(),
                        age: None,
                    },
                ];
            },
            &[DriftKind::TempLeftover],
        ),
        (
            "a user's own stale registration outside git-paw is not git-paw drift",
            |_, _, o| {
                o.registrations.as_mut().unwrap().push(RegistrationObs {
                    path: "/home/u/scratch".into(),
                    prunable: true,
                });
            },
            &[],
        ),
    ];

    for (label, mutate, expected) in rows {
        let mut rec = record();
        let mut disc = Some(discovery_for(&rec));
        let mut obs = consistent();
        mutate(&mut rec, &mut disc, &mut obs);
        let drifts = reconcile(&rec, disc.as_ref(), &obs);
        assert_eq!(
            kinds(&drifts),
            *expected,
            "row: {label}; drifts: {drifts:?}"
        );
    }
}

#[test]
fn missing_worktree_and_missing_surface_name_their_branches() {
    let rec = record();
    let mut obs = consistent();
    delete_dir(&mut obs, "a");
    obs.surfaces
        .as_mut()
        .unwrap()
        .retain(|s| s.owner != Some(wt_path("b")));

    let drifts = reconcile(&rec, Some(&discovery_for(&rec)), &obs);

    assert!(drifts.contains(&Drift::WorktreeMissing {
        branch: "feat/a".into(),
        path: wt_path("a"),
        session_gone: false,
    }));
    assert!(drifts.contains(&Drift::SurfaceMissing {
        branch: "feat/b".into(),
        path: wt_path("b"),
    }));
    assert!(
        !drifts
            .iter()
            .any(|d| matches!(d, Drift::SurfaceMissing { branch, .. } if branch == "feat/a")),
        "a missing worktree is not also reported as a missing surface: {drifts:?}"
    );
}

fn actions(plan: &[PlannedRepair]) -> Vec<(&'static str, bool)> {
    plan.iter()
        .map(|p| (p.repair.action(), p.skip.is_none()))
        .collect()
}

#[test]
#[allow(clippy::too_many_lines)] // one row per repair rule — a data table
fn repair_plan_table() {
    type Mutate = fn(&mut Session, &mut Option<RepoSessionFile>, &mut Observations);
    type Row = (&'static str, Mutate, &'static [(&'static str, bool)]);
    let rows: &[Row] = &[
        ("consistent: nothing to repair", |_, _, _| {}, &[]),
        (
            "gone session is marked stopped",
            |_, _, o| {
                o.terminal = TerminalObs::Gone;
                o.surfaces = Some(Vec::new());
            },
            &[("mark-stopped", true)],
        ),
        (
            "missing worktree of a gone session is dropped and its registration pruned",
            |_, _, o| {
                o.terminal = TerminalObs::Gone;
                o.surfaces = Some(Vec::new());
                delete_dir(o, "a");
                o.prune_dry_run = Some(vec![PruneCandidate {
                    id: "a".into(),
                    path: Some(wt_path("a")),
                }]);
            },
            &[
                ("mark-stopped", true),
                ("drop-worktree-entry", true),
                ("prune-registrations", true),
            ],
        ),
        (
            "missing worktree of a live session is kept",
            |_, _, o| {
                delete_dir(o, "a");
                o.prune_dry_run = Some(vec![PruneCandidate {
                    id: "a".into(),
                    path: Some(wt_path("a")),
                }]);
            },
            &[
                ("drop-worktree-entry", false),
                ("prune-registrations", true),
            ],
        ),
        (
            "a foreign stale registration blocks the prune",
            |_, _, o| {
                o.terminal = TerminalObs::Gone;
                o.surfaces = Some(Vec::new());
                delete_dir(o, "a");
                o.prune_dry_run = Some(vec![
                    PruneCandidate {
                        id: "a".into(),
                        path: Some(wt_path("a")),
                    },
                    PruneCandidate {
                        id: "scratch".into(),
                        path: Some("/home/u/scratch".into()),
                    },
                ]);
            },
            &[
                ("mark-stopped", true),
                ("drop-worktree-entry", true),
                ("prune-registrations", false),
            ],
        ),
        (
            "an unmapped dry-run entry blocks the prune",
            |_, _, o| {
                delete_dir(o, "a");
                o.prune_dry_run = Some(vec![PruneCandidate {
                    id: "mystery".into(),
                    path: None,
                }]);
            },
            &[
                ("drop-worktree-entry", false),
                ("prune-registrations", false),
            ],
        ),
        (
            "stale discovery of a live session is rewritten",
            |_, d, _| *d = None,
            &[("rewrite-discovery", true)],
        ),
        (
            "leftover temp file is deleted",
            |_, _, o| {
                o.temp_files = vec![TempFileObs {
                    path: "/s/paw-repo.json.1.0.tmp".into(),
                    age: Some(Duration::from_secs(600)),
                }];
            },
            &[("delete-temp-file", true)],
        ),
        (
            "report-only drifts plan nothing",
            |_, _, o| {
                o.broker = BrokerObs::Unreachable {
                    url: "http://127.0.0.1:9119".into(),
                };
                o.worktree_dir_entries.push(wt_path("stray"));
                o.surfaces.as_mut().unwrap().clear();
            },
            &[],
        ),
        (
            "a newer schema suppresses every repair",
            |_, _, o| {
                o.session_schema = Some(SUPPORTED_SESSION_SCHEMA + 1);
                o.terminal = TerminalObs::Gone;
                o.surfaces = Some(Vec::new());
            },
            &[],
        ),
    ];

    for (label, mutate, expected) in rows {
        let mut rec = record();
        let mut disc = Some(discovery_for(&rec));
        let mut obs = consistent();
        mutate(&mut rec, &mut disc, &mut obs);
        let drifts = reconcile(&rec, disc.as_ref(), &obs);
        let plan = repair_plan(&rec, &drifts, &obs);
        assert_eq!(actions(&plan), *expected, "row: {label}; plan: {plan:?}");
    }
}

#[test]
fn agents_without_surface_reports_only_unowned_agents() {
    let agents = vec![
        ("feat/a".to_string(), wt_path("a")),
        ("feat/b".to_string(), wt_path("b")),
    ];
    for (owners, expected) in [
        (vec![wt_path("a"), wt_path("b")], Vec::<&str>::new()),
        (vec![wt_path("a")], vec!["feat/b"]),
        (vec![], vec!["feat/a", "feat/b"]),
        (vec![wt_path("a").join("sub")], vec!["feat/a", "feat/b"]),
    ] {
        assert_eq!(
            agents_without_surface(&agents, &owners),
            expected,
            "owners: {owners:?}"
        );
    }
}

#[test]
fn recorded_paths_compare_through_their_canonical_form() {
    // The record names a symlinked spelling; the observer saw the canonical
    // one for the surface owner, the registration and the directory entry.
    let mut rec = record();
    rec.worktrees[0].worktree_path = crate::domain::WorktreePath::new(PathBuf::from("/link/a"));
    let mut obs = consistent();
    obs.existing_dirs.insert(PathBuf::from("/link/a"));
    obs.canonical_paths
        .insert(PathBuf::from("/link/a"), wt_path("a"));
    let mut disc = discovery_for(&rec);
    disc.agents[0].worktree_path = PathBuf::from("/link/a");

    assert_eq!(kinds(&reconcile(&rec, Some(&disc), &obs)), Vec::new());

    obs.canonical_paths.clear();
    assert_eq!(
        kinds(&reconcile(&rec, Some(&disc), &obs)),
        vec![DriftKind::SurfaceMissing, DriftKind::UntrackedWorktree],
        "without the canonical form the spellings differ"
    );
}

#[test]
fn unobserved_kinds_name_what_could_not_be_evaluated() {
    type Mutate = fn(&mut Observations);
    let rows: &[(&str, Mutate, &[DriftKind])] = &[
        ("everything observed", |_| {}, &[]),
        (
            "terminal backend unavailable",
            |o| {
                o.terminal = TerminalObs::Indeterminate;
                o.surfaces = None;
            },
            &[
                DriftKind::SessionGone,
                DriftKind::AgentsExited,
                DriftKind::SurfaceMissing,
                DriftKind::BrokerUnreachable,
                DriftKind::DiscoveryStale,
            ],
        ),
        (
            "surfaces could not be listed",
            |o| o.surfaces = None,
            &[DriftKind::SurfaceMissing],
        ),
        (
            "git could not be asked",
            |o| o.registrations = None,
            &[DriftKind::RegistrationStale],
        ),
        (
            "broker probe timed out",
            |o| o.broker = BrokerObs::Indeterminate,
            &[DriftKind::BrokerUnreachable, DriftKind::BrokerForeign],
        ),
        (
            "a recorded directory was not checked",
            |o| {
                o.existing_dirs.remove(&wt_path("a"));
            },
            &[DriftKind::WorktreeMissing],
        ),
    ];
    for (label, mutate, expected) in rows {
        let mut obs = consistent();
        mutate(&mut obs);
        assert_eq!(unobserved_kinds(&record(), &obs), *expected, "row: {label}");
    }
}
