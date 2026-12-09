//! `git paw replay` — builds a session record's timeline, lists the records,
//! resolves an agent's raw terminal capture, or plays an agent's terminal
//! recording. Printing the first three is the caller's work.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use crate::agent_cli::CliProfile;
use crate::command_runner::{CommandRunner, RealCommandRunner};
use crate::config::PawConfig;
use crate::domain::BranchName;
use crate::error::PawError;
use crate::logging::{self, LogEntry, RecordInfo};
use crate::replay::player::{Asciinema, CastPlayer};
use crate::replay::record::{RecordContents, load_events, read_record};
use crate::replay::select::{match_agent, select_record};
use crate::replay::timeline::{AgentFilter, Timeline, TimelineInputs, build};
use crate::replay::transcript::{TranscriptEnv, read_transcript, source_for};
use crate::replay::{ListedAgent, RecordListing, RecordSources, commits};

use super::{CommandContext, Output};

/// Options for [`replay`]: the `git paw replay` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplayOptions {
    /// The agent to show (branch, agent id or capture stem); all when `None`.
    pub agent: Option<String>,
    /// `--list`: list the session records instead.
    pub list: bool,
    /// `--session`: a record name, or a session name for its latest record.
    pub session: Option<String>,
    /// `--raw`: resolve the agent's terminal capture instead.
    pub raw: bool,
    /// `--cast`: play the agent's terminal recording instead.
    pub cast: bool,
}

/// What [`replay`] produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayOutcome {
    /// The selected record's timeline.
    Timeline(Timeline),
    /// The session records, newest first.
    Records(Vec<RecordListing>),
    /// The capture file whose terminal output to write out unmodified.
    Raw(PathBuf),
    /// The recording that was played.
    Played(PathBuf),
}

/// Where transcripts may be found besides each CLI's own `settings_path`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranscriptDirs {
    /// The directory `CLAUDE_CONFIG_DIR` names.
    pub claude_config_dir: Option<PathBuf>,
    /// The home directory.
    pub home: Option<PathBuf>,
}

impl TranscriptDirs {
    /// The directories of this process's environment.
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            claude_config_dir: std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from),
            home: crate::dirs::home_dir(),
        }
    }
}

/// Builds the timeline of the selected session record, lists the records,
/// resolves an agent's raw capture, or plays its recording through
/// `asciinema`.
///
/// # Errors
///
/// Returns an error when no record exists or matches `--session`, the agent
/// matches none of the record's, a timeline is asked of a legacy record,
/// `--raw` or `--cast` finds no capture for the agent, `--cast` finds a
/// capture without timing, or the player is missing or fails.
pub fn replay(
    ctx: &CommandContext,
    opts: ReplayOptions,
    out: &mut dyn Output,
) -> Result<ReplayOutcome, PawError> {
    let config = ctx.config_or_default(out);
    replay_with(
        ctx.repo_root(),
        &config,
        opts,
        &RealCommandRunner,
        &TranscriptDirs::from_env(),
        &Asciinema::with_runner(RealCommandRunner),
    )
}

/// [`replay`] against an injected command runner, transcript dirs and
/// player.
///
/// # Errors
///
/// See [`replay`].
pub fn replay_with(
    repo_root: &Path,
    config: &PawConfig,
    opts: ReplayOptions,
    runner: &dyn CommandRunner,
    dirs: &TranscriptDirs,
    player: &dyn CastPlayer,
) -> Result<ReplayOutcome, PawError> {
    let ReplayOptions {
        agent,
        list,
        session,
        raw,
        cast,
    } = opts;
    let records = logging::list_records(repo_root)?;
    if list {
        return records
            .iter()
            .map(|info| read_record(repo_root, info).map(|c| listing(&c)))
            .collect::<Result<_, _>>()
            .map(ReplayOutcome::Records);
    }

    let contents = read_record(repo_root, select_record(&records, session.as_deref())?)?;
    if raw {
        let query = agent.as_deref().ok_or_else(|| {
            PawError::ReplayError("--raw needs the agent whose capture to write".into())
        })?;
        return raw_capture(&contents, query).map(|c| ReplayOutcome::Raw(c.path.clone()));
    }
    if cast {
        let query = agent.as_deref().ok_or_else(|| {
            PawError::ReplayError("--cast needs the agent whose recording to play".into())
        })?;
        let capture = raw_capture(&contents, query)?;
        if !capture.timed {
            return Err(PawError::ReplayError(format!(
                "the capture of agent '{}' ({}) was recorded before timed capture, so it has \
                 no timing to play back. Write its terminal output instead: \
                 git paw replay {} --raw --session {}",
                capture.branch,
                capture.path.display(),
                capture.branch,
                contents.info.name
            )));
        }
        player.play(&capture.path)?;
        return Ok(ReplayOutcome::Played(capture.path.clone()));
    }
    timeline(repo_root, config, &contents, agent.as_deref(), runner, dirs)
        .map(ReplayOutcome::Timeline)
}

/// The branches a record knows: its manifest's agents, or a legacy record's
/// capture files.
fn record_branches(contents: &RecordContents) -> Vec<&str> {
    match &contents.manifest {
        Some(manifest) => manifest.agents.iter().map(|a| a.branch.as_str()).collect(),
        None => contents
            .captures
            .iter()
            .map(|c| c.branch.as_str())
            .collect(),
    }
}

/// The capture of the agent `query` names.
fn raw_capture<'a>(contents: &'a RecordContents, query: &str) -> Result<&'a LogEntry, PawError> {
    let record = &contents.info.name;
    let branch = match_agent(record_branches(contents), query, record)?;
    contents.capture_for(branch).ok_or_else(|| {
        PawError::ReplayError(format!(
            "no terminal capture for agent '{branch}' in session record '{record}': \
                 terminal capture was off or its capture file is missing."
        ))
    })
}

/// The timeline of `contents`, filtered to the agent `query` names.
fn timeline(
    repo_root: &Path,
    config: &PawConfig,
    contents: &RecordContents,
    query: Option<&str>,
    runner: &dyn CommandRunner,
    dirs: &TranscriptDirs,
) -> Result<Timeline, PawError> {
    let record = &contents.info.name;
    let Some(manifest) = contents.manifest.clone() else {
        let branch = contents
            .captures
            .first()
            .map_or("<branch>", |c| c.branch.as_str());
        return Err(PawError::ReplayError(format!(
            "session record '{record}' is a legacy record with no manifest, so it has no \
             timeline. Its terminal capture can still be shown: \
             git paw replay {branch} --raw --session {record}"
        )));
    };
    let filter = match query {
        Some(query) => {
            let branch = match_agent(record_branches(contents), query, record)?;
            AgentFilter::Agent(BranchName::new(branch).agent_id().to_string())
        }
        None => AgentFilter::All,
    };

    let (events, events_note) = load_events(contents)?;
    let mut inputs = TimelineInputs {
        record: record.clone(),
        manifest: manifest.clone(),
        events,
        commits: Vec::new(),
        transcripts: Vec::new(),
        notes: events_note.into_iter().collect(),
    };
    let wanted = |agent_id: &str| match &filter {
        AgentFilter::All => true,
        AgentFilter::Agent(id) => id == agent_id,
    };
    for agent in manifest.agents.iter().filter(|a| wanted(&a.agent_id)) {
        match commits::agent_commits(runner, repo_root, agent) {
            Ok(list) => inputs.commits.push((agent.agent_id.clone(), list)),
            Err(note) => inputs.notes.push(note),
        }
        let profile = CliProfile::resolve_in(&agent.cli, &config.clis, None);
        let env = TranscriptEnv {
            settings_dir: profile.config_dir(),
            claude_config_dir: dirs.claude_config_dir.clone(),
            home: dirs.home.clone(),
        };
        let (turns, notes) = read_transcript(source_for(&profile), agent, &env);
        inputs.transcripts.push((agent.agent_id.clone(), turns));
        inputs.notes.extend(notes);
    }
    Ok(build(inputs, &filter))
}

/// The `--list` entry of one record.
fn listing(contents: &RecordContents) -> RecordListing {
    let info: &RecordInfo = &contents.info;
    let agents = match &contents.manifest {
        Some(manifest) => manifest
            .agents
            .iter()
            .map(|a| ListedAgent {
                agent_id: a.agent_id.clone(),
                branch: a.branch.clone(),
                cli: Some(a.cli.clone()),
            })
            .collect(),
        None => contents
            .captures
            .iter()
            .map(|c| ListedAgent {
                agent_id: BranchName::new(&c.branch).agent_id().to_string(),
                branch: c.branch.clone(),
                cli: None,
            })
            .collect(),
    };
    RecordListing {
        name: info.name.clone(),
        session: contents
            .manifest
            .as_ref()
            .map_or_else(|| info.session_name.clone(), |m| m.session.clone()),
        started_at: contents
            .manifest
            .as_ref()
            .map_or_else(|| DateTime::<Utc>::from(info.started_at), |m| m.started_at),
        legacy: contents.manifest.is_none(),
        sources: RecordSources {
            manifest: contents.manifest.is_some(),
            events: contents.has_events,
            terminal_capture: !contents.captures.is_empty(),
        },
        agents,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_runner::test_support::FakeCommandRunner;
    use crate::replay::player::fake::FakePlayer;
    use crate::replay::timeline::EntrySource;
    use tempfile::TempDir;

    const ID: &str = "0b6c1f0e-8d2a-4c55-9a51-3f0e7d2b9c11";

    fn manifest(agents: &[(&str, &str, Option<&str>)]) -> String {
        let agents: Vec<String> = agents
            .iter()
            .map(|(branch, cli, id)| {
                let id = id.map(|i| format!(r#","cli_session_id":"{i}""#)).unwrap_or_default();
                format!(
                    r#"{{"agent_id":"{}","branch":"{branch}","cli":"{cli}"{id},"worktree_path":"/wt","start_commit":"s","attached_at":"2026-10-18T10:00:01Z"}}"#,
                    BranchName::new(*branch).agent_id()
                )
            })
            .collect();
        format!(
            r#"{{"version":1,"session":"paw-x","repo_path":"/repo","started_at":"2026-10-18T10:00:00Z","agents":[{}]}}"#,
            agents.join(",")
        )
    }

    fn write(repo: &Path, record: &str, files: &[(&str, &[u8])]) {
        let dir = logging::logs_dir(repo).join(record);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
    }

    fn run(repo: &Path, opts: ReplayOptions) -> Result<ReplayOutcome, PawError> {
        run_with(
            repo,
            opts,
            &FakeCommandRunner::failing("fatal: bad revision"),
        )
    }

    fn run_with(
        repo: &Path,
        opts: ReplayOptions,
        runner: &dyn CommandRunner,
    ) -> Result<ReplayOutcome, PawError> {
        // No transcript dir exists, so no test reads the real home.
        let dirs = TranscriptDirs {
            claude_config_dir: None,
            home: Some(repo.join("no-home")),
        };
        replay_with(
            repo,
            &PawConfig::default(),
            opts,
            runner,
            &dirs,
            &FakePlayer::default(),
        )
    }

    /// Runs `opts` with `player`.
    fn run_playing(
        repo: &Path,
        opts: ReplayOptions,
        player: &FakePlayer,
    ) -> Result<ReplayOutcome, PawError> {
        let dirs = TranscriptDirs {
            claude_config_dir: None,
            home: Some(repo.join("no-home")),
        };
        replay_with(
            repo,
            &PawConfig::default(),
            opts,
            &FakeCommandRunner::failing("fatal: bad revision"),
            &dirs,
            player,
        )
    }

    fn records(outcome: ReplayOutcome) -> Vec<RecordListing> {
        match outcome {
            ReplayOutcome::Records(records) => records,
            other => panic!("expected records, got {other:?}"),
        }
    }

    fn timeline_of(outcome: ReplayOutcome) -> Timeline {
        match outcome {
            ReplayOutcome::Timeline(timeline) => timeline,
            other => panic!("expected a timeline, got {other:?}"),
        }
    }

    fn list() -> ReplayOptions {
        ReplayOptions {
            list: true,
            ..ReplayOptions::default()
        }
    }

    fn raw(agent: &str, session: Option<&str>) -> ReplayOptions {
        ReplayOptions {
            agent: Some(agent.into()),
            raw: true,
            session: session.map(str::to_owned),
            ..ReplayOptions::default()
        }
    }

    /// Two per-run records, the newer holding every source.
    fn two_records(repo: &Path) {
        let m = manifest(&[("feat/a", "claude", None)]);
        write(
            repo,
            "paw-x-20261017T080000Z",
            &[("manifest.json", m.as_bytes())],
        );
        write(
            repo,
            "paw-x-20261018T100000Z",
            &[
                ("manifest.json", m.as_bytes()),
                ("events.jsonl", b""),
                ("feat--a.log", b"x"),
            ],
        );
    }

    #[test]
    fn sessions_available() {
        let tmp = TempDir::new().unwrap();
        two_records(tmp.path());
        let records = records(run(tmp.path(), list()).unwrap());
        let names: Vec<&str> = records.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["paw-x-20261018T100000Z", "paw-x-20261017T080000Z"]);
        assert_eq!(
            records[0].sources,
            RecordSources {
                manifest: true,
                events: true,
                terminal_capture: true
            }
        );
        assert_eq!(records[1].agents[0].cli.as_deref(), Some("claude"));
    }

    #[test]
    fn legacy_record_marked() {
        let tmp = TempDir::new().unwrap();
        write(tmp.path(), "paw-other", &[("feat--a.log", b"x")]);
        let records = records(run(tmp.path(), list()).unwrap());
        assert!(records[0].legacy);
        assert_eq!(records[0].agents[0].branch, "feat/a");
        assert_eq!(records[0].agents[0].cli, None);
    }

    #[test]
    fn listing_as_json() {
        let tmp = TempDir::new().unwrap();
        two_records(tmp.path());
        let records = records(run(tmp.path(), list()).unwrap());
        let doc =
            serde_json::to_value(crate::output::ReplayListDoc::from(records.as_slice())).unwrap();
        assert_eq!(doc["schema_version"], 1);
        let first = &doc["records"][0];
        assert_eq!(first["name"], "paw-x-20261018T100000Z");
        assert_eq!(first["started_at"], "2026-10-18T10:00:00Z");
        assert_eq!(first["sources"]["events"], true);
        assert_eq!(first["agents"][0]["branch"], "feat/a");
        assert_eq!(doc["records"].as_array().unwrap().len(), 2);
    }

    // cli-machine-output / Scenario: Both replay documents carry the schema
    // version, with the golden key sets of both documents.
    #[test]
    fn both_replay_documents_carry_the_schema_version_and_their_keys() {
        let tmp = TempDir::new().unwrap();
        write(
            tmp.path(),
            "paw-x-20261018T100000Z",
            &[(
                "manifest.json",
                manifest(&[("feat/a", "codex", None)]).as_bytes(),
            )],
        );

        let timeline = timeline_of(run(tmp.path(), ReplayOptions::default()).unwrap());
        let doc = serde_json::to_value(crate::output::TimelineDoc::from(&timeline)).unwrap();
        assert_eq!(doc["schema_version"], 1);
        for key in ["record", "session", "started_at"] {
            assert!(doc[key].is_string(), "`{key}`: {doc}");
        }
        assert!(doc["notes"].is_array(), "{doc}");
        let entries = doc["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2, "{doc}");
        for entry in entries {
            for key in ["at", "source", "kind", "summary"] {
                assert!(entry[key].is_string(), "`{key}`: {entry}");
            }
            assert!(
                entry["agent"].is_string() || entry["agent"].is_null(),
                "{entry}"
            );
            assert!(entry["repeat"].is_u64(), "{entry}");
        }

        let records = records(run(tmp.path(), list()).unwrap());
        let doc =
            serde_json::to_value(crate::output::ReplayListDoc::from(records.as_slice())).unwrap();
        assert_eq!(doc["schema_version"], 1);
        let listed = &doc["records"][0];
        for key in ["name", "session", "started_at"] {
            assert!(listed[key].is_string(), "`{key}`: {listed}");
        }
        assert!(listed["legacy"].is_boolean(), "{listed}");
        assert!(listed["sources"].is_object(), "{listed}");
        assert!(listed["agents"].is_array(), "{listed}");
    }

    #[test]
    fn no_sessions_available() {
        let tmp = TempDir::new().unwrap();
        assert!(records(run(tmp.path(), list()).unwrap()).is_empty());
    }

    #[test]
    fn no_logs_directory() {
        let tmp = TempDir::new().unwrap();
        let msg = run(tmp.path(), ReplayOptions::default())
            .unwrap_err()
            .to_string();
        assert!(msg.contains("logging may not be"), "{msg}");
    }

    #[test]
    fn timeline_requested_on_a_legacy_record() {
        let tmp = TempDir::new().unwrap();
        write(tmp.path(), "paw-other", &[("feat--a.log", b"x")]);
        let msg = run(tmp.path(), ReplayOptions::default())
            .unwrap_err()
            .to_string();
        assert!(
            msg.contains("paw-other")
                && msg.contains("git paw replay feat/a --raw --session paw-other"),
            "{msg}"
        );
    }

    #[test]
    fn raw_bytes_are_unmodified() {
        let tmp = TempDir::new().unwrap();
        let bytes = b"\x1b[31mred\x1b[0m";
        write(
            tmp.path(),
            "paw-x-20261018T100000Z",
            &[
                (
                    "manifest.json",
                    manifest(&[("feat/a", "claude", None)]).as_bytes(),
                ),
                ("feat--a.log", bytes),
            ],
        );
        let ReplayOutcome::Raw(path) = run(tmp.path(), raw("feat/a", None)).unwrap() else {
            panic!("expected a raw capture");
        };
        let mut out = Vec::new();
        crate::replay::record::copy_raw(&path, &mut out).unwrap();
        assert_eq!(out, bytes);
    }

    #[test]
    fn raw_works_on_a_legacy_record() {
        let tmp = TempDir::new().unwrap();
        write(tmp.path(), "paw-other", &[("feat--a.log", b"legacy bytes")]);
        let outcome = run(tmp.path(), raw("feat/a", Some("paw-other"))).unwrap();
        assert_eq!(
            outcome,
            ReplayOutcome::Raw(logging::logs_dir(tmp.path()).join("paw-other/feat--a.log"))
        );
    }

    fn cast(agent: &str) -> ReplayOptions {
        ReplayOptions {
            agent: Some(agent.into()),
            cast: true,
            ..ReplayOptions::default()
        }
    }

    /// A per-run record whose `feat/a` capture is `capture`.
    fn record_with_capture(repo: &Path, capture: (&str, &[u8])) -> PathBuf {
        write(
            repo,
            "paw-x-20261018T100000Z",
            &[
                (
                    "manifest.json",
                    manifest(&[("feat/a", "claude", None)]).as_bytes(),
                ),
                capture,
            ],
        );
        logging::logs_dir(repo)
            .join("paw-x-20261018T100000Z")
            .join(capture.0)
    }

    const CAST: &[u8] = b"{\"version\":2,\"width\":80,\"height\":24,\"timestamp\":1}\n\
        [0.1,\"o\",\"ab\"]\n[0.2,\"r\",\"100x30\"]\n[0.3,\"o\",\"\\u001b[2J\"]\n[0.4,\"o\",\"cd\"]\n";

    #[test]
    fn played_through_the_player() {
        let tmp = TempDir::new().unwrap();
        let path = record_with_capture(tmp.path(), ("feat--a.cast", CAST));
        let player = FakePlayer::default();
        let outcome = run_playing(tmp.path(), cast("feat/a"), &player).unwrap();
        assert_eq!(outcome, ReplayOutcome::Played(path.clone()));
        assert_eq!(*player.played.borrow(), [path]);
        // The recording is handed over unmodified.
        assert_eq!(std::fs::read(&player.played.borrow()[0]).unwrap(), CAST);
    }

    #[test]
    fn player_failure_propagates() {
        let tmp = TempDir::new().unwrap();
        record_with_capture(tmp.path(), ("feat--a.cast", CAST));
        let player = FakePlayer {
            fails_with: Some("asciinema exited with status 1".into()),
            ..FakePlayer::default()
        };
        let msg = run_playing(tmp.path(), cast("feat/a"), &player)
            .unwrap_err()
            .to_string();
        assert!(msg.contains("status 1"), "{msg}");
    }

    #[test]
    fn legacy_capture_has_no_timing() {
        let tmp = TempDir::new().unwrap();
        record_with_capture(tmp.path(), ("feat--a.log", b"bytes"));
        let player = FakePlayer::default();
        let msg = run_playing(tmp.path(), cast("feat/a"), &player)
            .unwrap_err()
            .to_string();
        assert!(
            msg.contains("no timing") && msg.contains("git paw replay feat/a --raw"),
            "{msg}"
        );
        assert!(player.played.borrow().is_empty());
    }

    #[test]
    fn raw_from_a_cast() {
        let tmp = TempDir::new().unwrap();
        record_with_capture(tmp.path(), ("feat--a.cast", CAST));
        let ReplayOutcome::Raw(path) = run(tmp.path(), raw("feat/a", None)).unwrap() else {
            panic!("expected a raw capture");
        };
        let mut out = Vec::new();
        crate::replay::record::copy_raw(&path, &mut out).unwrap();
        assert_eq!(out, b"ab\x1b[2Jcd");
    }

    #[test]
    fn no_capture_for_the_agent() {
        let tmp = TempDir::new().unwrap();
        write(
            tmp.path(),
            "paw-x-20261018T100000Z",
            &[(
                "manifest.json",
                manifest(&[("feat/a", "claude", None)]).as_bytes(),
            )],
        );
        let msg = run(tmp.path(), raw("feat/a", None))
            .unwrap_err()
            .to_string();
        assert!(msg.contains("feat/a") && msg.contains("capture"), "{msg}");
    }

    #[test]
    fn sparse_record() {
        let tmp = TempDir::new().unwrap();
        write(
            tmp.path(),
            "paw-x-20261018T100000Z",
            &[(
                "manifest.json",
                manifest(&[("feat/a", "claude", None), ("feat/b", "mycli", None)]).as_bytes(),
            )],
        );
        let timeline = timeline_of(run(tmp.path(), ReplayOptions::default()).unwrap());
        let kinds: Vec<(Option<&str>, &str)> = timeline
            .entries
            .iter()
            .map(|e| (e.agent.as_deref(), e.kind.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                (None, "started"),
                (Some("feat-a"), "attached"),
                (Some("feat-b"), "attached")
            ]
        );
        assert!(timeline.notes.iter().any(|n| n.contains("CLI 'mycli'")));
    }

    #[test]
    fn transcript_no_longer_present_keeps_broker_and_commit_entries() {
        let tmp = TempDir::new().unwrap();
        let event = r#"{"seq":1,"timestamp_unix_secs":1792317602,"message":{"type":"agent.status","agent_id":"feat-a","payload":{"status":"working","modified_files":[]}}}"#;
        write(
            tmp.path(),
            "paw-x-20261018T100000Z",
            &[
                (
                    "manifest.json",
                    manifest(&[("feat/a", "claude", Some(ID))]).as_bytes(),
                ),
                ("events.jsonl", event.as_bytes()),
            ],
        );
        let runner = FakeCommandRunner::succeeding(
            "aaaa\u{1f}abc1234\u{1f}2026-10-18T10:00:05Z\u{1f}add x\n",
        );
        let timeline =
            timeline_of(run_with(tmp.path(), ReplayOptions::default(), &runner).unwrap());
        let sources: Vec<EntrySource> = timeline.entries.iter().map(|e| e.source).collect();
        assert!(sources.contains(&EntrySource::Broker) && sources.contains(&EntrySource::Commit));
        assert!(
            timeline
                .notes
                .iter()
                .any(|n| n.contains("feat/a") && n.contains("not found")),
            "{:?}",
            timeline.notes
        );
    }

    #[test]
    fn no_matching_agent_lists_the_records_agents() {
        let tmp = TempDir::new().unwrap();
        two_records(tmp.path());
        let opts = ReplayOptions {
            agent: Some("nonexistent".into()),
            ..ReplayOptions::default()
        };
        let msg = run(tmp.path(), opts).unwrap_err().to_string();
        assert!(
            msg.contains("nonexistent") && msg.contains("feat/a"),
            "{msg}"
        );
    }
}
