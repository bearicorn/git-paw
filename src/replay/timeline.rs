//! The replay timeline's pure core: merges the record's sources into one
//! ordered, collapsed and sanitized list of entries.
//!
//! [`build`] does no I/O and reads no clock. The adapters in the sibling
//! modules read the record, the commit history and the transcripts and hand
//! the results in as [`TimelineInputs`].

use chrono::{DateTime, Utc};

use crate::broker::messages::BrokerMessage;
use crate::broker::summary::{derive_summary, heartbeat_key, type_short};
use crate::broker::wire::LogEntry;
use crate::logging::manifest::Manifest;

// ---------------------------------------------------------------------------
// ANSI stripping
// ---------------------------------------------------------------------------

/// State machine states for ANSI escape code parsing.
#[derive(Debug, Clone, Copy)]
enum AnsiState {
    Normal,
    SeenEsc,
    InCsi,
    InOsc,
    InOscEscSeen,
}

/// Strips ANSI CSI and OSC escape sequences from the input using a
/// char-by-char state machine. Non-escape content passes through unchanged.
///
/// Handles:
/// - CSI sequences: `ESC [` followed by parameters until a final byte (0x40-0x7E)
/// - OSC sequences: `ESC ]` followed by content until BEL (`\x07`) or ST (`ESC \`)
#[must_use]
pub fn strip_ansi(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut state = AnsiState::Normal;

    for ch in input.chars() {
        match state {
            AnsiState::Normal => {
                if ch == '\x1b' {
                    state = AnsiState::SeenEsc;
                } else {
                    output.push(ch);
                }
            }
            AnsiState::SeenEsc => {
                if ch == '[' {
                    state = AnsiState::InCsi;
                } else if ch == ']' {
                    state = AnsiState::InOsc;
                } else {
                    // Not a CSI/OSC sequence — drop ESC, emit the character
                    output.push(ch);
                    state = AnsiState::Normal;
                }
            }
            AnsiState::InCsi => {
                // Final byte of a CSI sequence is in the range 0x40–0x7E
                if ('@'..='~').contains(&ch) {
                    state = AnsiState::Normal;
                }
                // Parameter and intermediate bytes are consumed silently
            }
            AnsiState::InOsc => {
                if ch == '\x07' {
                    // BEL terminates the OSC sequence
                    state = AnsiState::Normal;
                } else if ch == '\x1b' {
                    // Possible start of ST (ESC \)
                    state = AnsiState::InOscEscSeen;
                }
                // All other characters inside OSC are consumed silently
            }
            AnsiState::InOscEscSeen => {
                if ch == '\\' {
                    // ST (ESC \) terminates the OSC sequence
                    state = AnsiState::Normal;
                } else {
                    // False alarm — still inside OSC, re-evaluate this char
                    // (the ESC was part of the OSC payload, which is unusual
                    // but we stay in OSC to be safe)
                    state = AnsiState::InOsc;
                }
            }
        }
    }
    // Incomplete sequences at end of input are silently dropped
    output
}

/// Makes untrusted text safe to print on a terminal: removes CSI and OSC
/// sequences as [`strip_ansi`] does, then replaces every remaining control
/// character (C0, DEL and C1, line breaks and tabs included) with a space,
/// so the text stays on one line and cannot drive the terminal.
#[must_use]
pub fn sanitize_terminal_text(input: &str) -> String {
    strip_ansi(input)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

// ---------------------------------------------------------------------------
// Domain types
// ---------------------------------------------------------------------------

/// Where a timeline entry came from. The declaration order is the tie-break
/// order for entries with the same timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntrySource {
    /// The session record's manifest: session and agent lifecycle.
    Session,
    /// The broker event record.
    Broker,
    /// An agent's commit history.
    Commit,
    /// An agent's CLI transcript.
    Transcript,
}

impl EntrySource {
    /// The source's name in the JSON document.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Broker => "broker",
            Self::Commit => "commit",
            Self::Transcript => "transcript",
        }
    }
}

/// One line of the timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineEntry {
    /// When it happened.
    pub at: DateTime<Utc>,
    /// The agent id, or `None` for a session-level entry.
    pub agent: Option<String>,
    /// Where it came from.
    pub source: EntrySource,
    /// What kind of entry it is (`started`, `status`, `commit`, `prompt`, ...).
    pub kind: String,
    /// One sanitized line describing it.
    pub summary: String,
    /// How many identical status heartbeats this entry stands for; `1` for
    /// every entry that was not collapsed.
    pub repeat: usize,
}

/// A built timeline: the record it came from, its ordered entries, and notes
/// about sources that could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timeline {
    /// The record's directory name.
    pub record: String,
    /// The session name.
    pub session: String,
    /// When the session started.
    pub started_at: DateTime<Utc>,
    /// The entries, oldest first.
    pub entries: Vec<TimelineEntry>,
    /// Why some source contributed nothing (a missing transcript, an
    /// unresolvable commit range, skipped lines).
    pub notes: Vec<String>,
}

/// One commit on an agent's branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineCommit {
    /// The author date.
    pub at: DateTime<Utc>,
    /// The abbreviated commit id.
    pub short_sha: String,
    /// The subject line.
    pub subject: String,
}

/// What a transcript turn records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnKind {
    /// A user prompt.
    Prompt,
    /// An assistant text block.
    Message,
    /// A tool call.
    Tool,
}

impl TurnKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Prompt => "prompt",
            Self::Message => "message",
            Self::Tool => "tool",
        }
    }
}

/// One turn of an agent's CLI transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptTurn {
    /// When the CLI recorded it.
    pub at: DateTime<Utc>,
    /// What it records.
    pub kind: TurnKind,
    /// Its one-line text: the first line of a prompt or message, or the tool
    /// name and its primary target.
    pub text: String,
}

/// Everything [`build`] merges, already read from disk.
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineInputs {
    /// The record's directory name.
    pub record: String,
    /// The record's manifest.
    pub manifest: Manifest,
    /// The broker event record, in file order.
    pub events: Vec<LogEntry>,
    /// Each agent's commits (agent id, commits oldest first).
    pub commits: Vec<(String, Vec<TimelineCommit>)>,
    /// Each agent's transcript turns (agent id, turns in file order).
    pub transcripts: Vec<(String, Vec<TranscriptTurn>)>,
    /// Notes the adapters collected while reading.
    pub notes: Vec<String>,
}

/// Which entries a timeline keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentFilter {
    /// Every entry.
    All,
    /// Only this agent id's entries and the session-level entries.
    Agent(String),
}

impl AgentFilter {
    fn keeps(&self, agent: Option<&str>) -> bool {
        match (self, agent) {
            (Self::All, _) | (Self::Agent(_), None) => true,
            (Self::Agent(id), Some(agent)) => id == agent,
        }
    }
}

// ---------------------------------------------------------------------------
// Build
// ---------------------------------------------------------------------------

/// The identity of a status heartbeat: agent, status, activity, message.
type HeartbeatKey = (String, String, Option<String>, Option<String>);

/// An entry being built, with its heartbeat identity when it is a status.
struct Draft {
    entry: TimelineEntry,
    heartbeat: Option<HeartbeatKey>,
}

impl Draft {
    fn new(
        at: DateTime<Utc>,
        agent: Option<&str>,
        source: EntrySource,
        kind: &str,
        summary: &str,
    ) -> Self {
        Self {
            entry: TimelineEntry {
                at,
                agent: agent.map(str::to_owned),
                source,
                kind: kind.to_owned(),
                summary: sanitize_terminal_text(summary),
                repeat: 1,
            },
            heartbeat: None,
        }
    }
}

/// Builds the timeline: one entry per manifest event, broker message, commit
/// and transcript turn, kept by `filter`, ordered by time (ties by source,
/// then by order within the source), with each agent's runs of identical
/// status heartbeats collapsed into one counted entry. Every summary is
/// sanitized.
#[must_use]
pub fn build(inputs: TimelineInputs, filter: &AgentFilter) -> Timeline {
    let TimelineInputs {
        record,
        manifest,
        events,
        commits,
        transcripts,
        notes,
    } = inputs;

    let mut drafts = session_drafts(&manifest);
    drafts.extend(events.iter().map(broker_draft));
    for (agent, commits) in &commits {
        drafts.extend(commits.iter().map(|c| {
            Draft::new(
                c.at,
                Some(agent),
                EntrySource::Commit,
                "commit",
                &format!("{} {}", c.short_sha, c.subject),
            )
        }));
    }
    for (agent, turns) in &transcripts {
        drafts.extend(turns.iter().map(|t| {
            Draft::new(
                t.at,
                Some(agent),
                EntrySource::Transcript,
                t.kind.as_str(),
                &t.text,
            )
        }));
    }

    drafts.retain(|d| filter.keeps(d.entry.agent.as_deref()));
    // A stable sort keeps each source's own order among equal keys.
    drafts.sort_by_key(|d| (d.entry.at, d.entry.source));

    Timeline {
        record,
        session: sanitize_terminal_text(&manifest.session),
        started_at: manifest.started_at,
        entries: collapse_heartbeats(drafts),
        notes: notes.iter().map(|n| sanitize_terminal_text(n)).collect(),
    }
}

/// The manifest's session and agent lifecycle entries.
fn session_drafts(manifest: &Manifest) -> Vec<Draft> {
    let mut drafts = vec![Draft::new(
        manifest.started_at,
        None,
        EntrySource::Session,
        "started",
        &format!("session {} started", manifest.session),
    )];
    for agent in &manifest.agents {
        drafts.push(Draft::new(
            agent.attached_at,
            Some(&agent.agent_id),
            EntrySource::Session,
            "attached",
            &format!("{} attached ({})", agent.branch, agent.cli),
        ));
        if let Some(at) = agent.detached_at {
            let summary = match agent.end_commit.as_deref() {
                Some(end) if !end.is_empty() => {
                    format!("{} detached at {}", agent.branch, short_sha(end))
                }
                _ => format!("{} detached", agent.branch),
            };
            drafts.push(Draft::new(
                at,
                Some(&agent.agent_id),
                EntrySource::Session,
                "detached",
                &summary,
            ));
        }
    }
    if let Some(at) = manifest.ended_at {
        drafts.push(Draft::new(
            at,
            None,
            EntrySource::Session,
            "ended",
            &format!("session {} ended", manifest.session),
        ));
    }
    drafts
}

/// The first seven characters of a commit id.
fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// One broker message's entry, timed by its publish time.
fn broker_draft(event: &LogEntry) -> Draft {
    let msg: &BrokerMessage = &event.message;
    let at = i64::try_from(event.timestamp_unix_secs)
        .ok()
        .and_then(|secs| DateTime::from_timestamp(secs, 0))
        .unwrap_or_default();
    let mut draft = Draft::new(
        at,
        Some(msg.agent_id()),
        EntrySource::Broker,
        type_short(msg),
        &derive_summary(msg),
    );
    draft.heartbeat = heartbeat_key(msg).map(|(agent, status, activity, message)| {
        (
            agent.to_owned(),
            status.to_owned(),
            activity.map(str::to_owned),
            message.map(str::to_owned),
        )
    });
    draft
}

/// Folds each status entry into the agent's previous entry when that entry
/// is an identical status heartbeat, so the earlier entry survives with the
/// run length. Runs are kept per agent: another agent's entries in between
/// do not end one, any other entry for the same agent does.
fn collapse_heartbeats(drafts: Vec<Draft>) -> Vec<TimelineEntry> {
    let mut kept: Vec<Draft> = Vec::with_capacity(drafts.len());
    // Each agent's latest kept entry.
    let mut last: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for draft in drafts {
        let agent = draft.entry.agent.clone();
        if let (Some(key), Some(agent)) = (&draft.heartbeat, &agent)
            && let Some(&at) = last.get(agent)
            && kept[at].heartbeat.as_ref() == Some(key)
        {
            kept[at].entry.repeat += 1;
            continue;
        }
        kept.push(draft);
        if let Some(agent) = agent {
            last.insert(agent, kept.len() - 1);
        }
    }
    kept.into_iter().map(|d| d.entry).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- strip_ansi --

    #[test]
    fn plain_text_unchanged() {
        assert_eq!(strip_ansi("hello world"), "hello world");
    }

    #[test]
    fn sgr_removed() {
        assert_eq!(strip_ansi("\x1b[31mred text\x1b[0m"), "red text");
    }

    #[test]
    fn cursor_sequences_removed() {
        assert_eq!(strip_ansi("\x1b[Hhello\x1b[2J"), "hello");
    }

    #[test]
    fn multiple_sequences_per_line() {
        assert_eq!(
            strip_ansi("\x1b[1m\x1b[31mBold Red\x1b[0m Normal"),
            "Bold Red Normal"
        );
    }

    #[test]
    fn incomplete_csi_at_end() {
        assert_eq!(strip_ansi("hello\x1b["), "hello");
    }

    #[test]
    fn incomplete_esc_at_end() {
        assert_eq!(strip_ansi("hello\x1b"), "hello");
    }

    #[test]
    fn empty_input() {
        assert_eq!(strip_ansi(""), "");
    }

    #[test]
    fn cursor_movement_codes() {
        assert_eq!(strip_ansi("\x1b[5Aup\x1b[3Bdown"), "updown");
    }

    #[test]
    fn erase_line_codes() {
        assert_eq!(strip_ansi("\x1b[Ktext\x1b[2K"), "text");
    }

    #[test]
    fn complex_sgr_params() {
        assert_eq!(strip_ansi("\x1b[38;5;196mcolor\x1b[0m"), "color");
    }

    // -- OSC stripping --

    #[test]
    fn osc_title_bel_terminated() {
        // \x1b]0;title\x07 — set terminal title, terminated by BEL
        assert_eq!(strip_ansi("\x1b]0;my title\x07hello"), "hello");
    }

    #[test]
    fn osc_title_st_terminated() {
        // \x1b]0;title\x1b\\ — set terminal title, terminated by ST
        assert_eq!(strip_ansi("\x1b]0;my title\x1b\\hello"), "hello");
    }

    #[test]
    fn osc_file_uri() {
        // Common OSC 7 sequence from shells reporting CWD
        assert_eq!(
            strip_ansi("\x1b]7;file:///Users/me/project\x07prompt$ "),
            "prompt$ "
        );
    }

    #[test]
    fn osc_hyperlink() {
        // OSC 8 hyperlink: \x1b]8;;url\x07text\x1b]8;;\x07
        assert_eq!(
            strip_ansi("\x1b]8;;https://example.com\x07click me\x1b]8;;\x07"),
            "click me"
        );
    }

    #[test]
    fn osc_mixed_with_csi() {
        // OSC title + CSI color in the same string
        assert_eq!(
            strip_ansi("\x1b]0;title\x07\x1b[31mred\x1b[0m plain"),
            "red plain"
        );
    }

    #[test]
    fn osc_incomplete_at_end() {
        // Incomplete OSC at end of input is silently dropped
        assert_eq!(strip_ansi("hello\x1b]0;partial title"), "hello");
    }

    #[test]
    fn osc_incomplete_st_at_end() {
        // OSC with ESC at end but no backslash
        assert_eq!(strip_ansi("hello\x1b]0;title\x1b"), "hello");
    }

    // -- sanitize_terminal_text --

    /// Spec scenario "Control characters neutralised".
    #[test]
    fn control_characters_neutralised() {
        let out = sanitize_terminal_text("line one\nline\rtwo\x07");
        assert!(!out.chars().any(char::is_control), "{out:?}");
        assert_eq!(out, "line one line two ");
    }

    #[test]
    fn sanitize_strips_escapes_and_a_lone_esc() {
        assert_eq!(
            sanitize_terminal_text("\x1b]52;c;ZXZpbA==\x07ok\x1b[31m!\x1b"),
            "ok!"
        );
    }

    #[test]
    fn sanitize_keeps_plain_and_non_ascii_text() {
        assert_eq!(
            sanitize_terminal_text("plain \u{2192} text"),
            "plain \u{2192} text"
        );
    }

    // -- build --

    use crate::broker::messages::StatusPayload;
    use crate::logging::manifest::{MANIFEST_VERSION, ManifestAgent};
    use std::path::PathBuf;

    /// 2026-10-18T10:00:00Z plus `secs`.
    fn t(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_792_317_600 + secs, 0).unwrap()
    }

    fn agent(branch: &str) -> ManifestAgent {
        ManifestAgent {
            agent_id: crate::domain::BranchName::new(branch)
                .agent_id()
                .to_string(),
            branch: branch.to_string(),
            cli: "claude".to_string(),
            cli_session_id: None,
            worktree_path: PathBuf::from("/wt"),
            start_commit: "s".to_string(),
            attached_at: t(0),
            detached_at: None,
            end_commit: None,
        }
    }

    fn inputs(branches: &[&str]) -> TimelineInputs {
        TimelineInputs {
            record: "paw-x-20261018T100000Z".to_string(),
            manifest: Manifest {
                version: MANIFEST_VERSION,
                session: "paw-x".to_string(),
                repo_path: PathBuf::from("/repo"),
                started_at: t(0),
                ended_at: None,
                agents: branches.iter().map(|b| agent(b)).collect(),
            },
            events: Vec::new(),
            commits: Vec::new(),
            transcripts: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn status(agent: &str, status: &str, message: &str, secs: i64) -> LogEntry {
        LogEntry {
            seq: 0,
            timestamp_unix_secs: u64::try_from(t(secs).timestamp()).unwrap(),
            message: BrokerMessage::Status {
                agent_id: agent.to_string(),
                payload: StatusPayload {
                    status: status.to_string(),
                    message: Some(message.to_string()).filter(|m| !m.is_empty()),
                    ..StatusPayload::default()
                },
            },
        }
    }

    fn commit(secs: i64, subject: &str) -> TimelineCommit {
        TimelineCommit {
            at: t(secs),
            short_sha: "abc1234".to_string(),
            subject: subject.to_string(),
        }
    }

    /// The `(agent, kind)` of every non-session entry.
    fn kinds(timeline: &Timeline) -> Vec<(Option<&str>, &str)> {
        timeline
            .entries
            .iter()
            .filter(|e| e.source != EntrySource::Session)
            .map(|e| (e.agent.as_deref(), e.kind.as_str()))
            .collect()
    }

    #[test]
    fn sparse_manifest_only_record_yields_session_and_agent_entries() {
        let timeline = build(inputs(&["feat/a", "feat/b"]), &AgentFilter::All);
        let entries: Vec<(Option<&str>, &str)> = timeline
            .entries
            .iter()
            .map(|e| (e.agent.as_deref(), e.kind.as_str()))
            .collect();
        assert_eq!(
            entries,
            [
                (None, "started"),
                (Some("feat-a"), "attached"),
                (Some("feat-b"), "attached")
            ]
        );
        assert_eq!(timeline.session, "paw-x");
    }

    #[test]
    fn sources_interleave_by_time() {
        let mut inputs = inputs(&["feat/a"]);
        inputs.commits = vec![("feat-a".into(), vec![commit(5, "add x")])];
        inputs.events = vec![status("feat-a", "working", "", 1)];
        inputs.transcripts = vec![(
            "feat-a".into(),
            vec![TranscriptTurn {
                at: t(3),
                kind: TurnKind::Prompt,
                text: "do x".into(),
            }],
        )];
        let timeline = build(inputs, &AgentFilter::All);
        assert_eq!(
            kinds(&timeline),
            [
                (Some("feat-a"), "status"),
                (Some("feat-a"), "prompt"),
                (Some("feat-a"), "commit")
            ]
        );
        assert_eq!(timeline.entries.last().unwrap().summary, "abc1234 add x");
    }

    #[test]
    fn ties_keep_source_order() {
        let mut inputs = inputs(&["feat/a"]);
        // The commit is listed first but the broker source wins the tie.
        inputs.commits = vec![("feat-a".into(), vec![commit(2, "c")])];
        inputs.events = vec![status("feat-a", "working", "", 2)];
        let timeline = build(inputs, &AgentFilter::All);
        assert_eq!(
            kinds(&timeline),
            [(Some("feat-a"), "status"), (Some("feat-a"), "commit")]
        );
    }

    #[test]
    fn identical_heartbeats_collapse() {
        let mut inputs = inputs(&["feat/a", "feat/b"]);
        inputs.events = (1..=5)
            .map(|i| status("feat-a", "working", "", i))
            // Another agent's entry inside the run does not end it.
            .chain([status("feat-b", "idle", "", 3)])
            .collect();
        let timeline = build(inputs, &AgentFilter::All);
        let statuses: Vec<(&str, &str, usize)> = timeline
            .entries
            .iter()
            .filter(|e| e.kind == "status")
            .map(|e| (e.agent.as_deref().unwrap(), e.summary.as_str(), e.repeat))
            .collect();
        assert_eq!(statuses, [("feat-a", "working", 5), ("feat-b", "idle", 1)]);
        assert_eq!(
            timeline.entries.iter().find(|e| e.repeat == 5).unwrap().at,
            t(1),
            "the run's first entry survives"
        );
    }

    #[test]
    fn a_different_entry_ends_the_run() {
        let mut inputs = inputs(&["feat/a"]);
        inputs.events = vec![
            status("feat-a", "working", "", 1),
            status("feat-a", "working", "", 3),
        ];
        inputs.commits = vec![("feat-a".into(), vec![commit(2, "c")])];
        let timeline = build(inputs, &AgentFilter::All);
        assert_eq!(
            kinds(&timeline),
            [
                (Some("feat-a"), "status"),
                (Some("feat-a"), "commit"),
                (Some("feat-a"), "status")
            ]
        );
        assert!(timeline.entries.iter().all(|e| e.repeat == 1));
    }

    #[test]
    fn a_different_message_is_not_the_same_heartbeat() {
        let mut inputs = inputs(&["feat/a"]);
        inputs.events = vec![
            status("feat-a", "working", "one", 1),
            status("feat-a", "working", "two", 2),
        ];
        let timeline = build(inputs, &AgentFilter::All);
        assert_eq!(kinds(&timeline).len(), 2);
    }

    #[test]
    fn timeline_filtered_to_one_agent() {
        let mut inputs = inputs(&["feat/a", "feat/b"]);
        inputs.events = vec![
            status("feat-a", "working", "", 1),
            status("feat-b", "working", "", 2),
        ];
        inputs.commits = vec![
            ("feat-a".into(), vec![commit(3, "a")]),
            ("feat-b".into(), vec![commit(4, "b")]),
        ];
        let timeline = build(inputs, &AgentFilter::Agent("feat-b".into()));
        assert!(
            timeline
                .entries
                .iter()
                .all(|e| e.agent.is_none() || e.agent.as_deref() == Some("feat-b")),
            "{:?}",
            timeline.entries
        );
        assert_eq!(
            kinds(&timeline),
            [(Some("feat-b"), "status"), (Some("feat-b"), "commit")]
        );
        assert!(timeline.entries.iter().any(|e| e.kind == "started"));
    }

    #[test]
    fn hostile_broker_text_cannot_reach_the_terminal() {
        let mut inputs = inputs(&["feat/a"]);
        inputs.events = vec![status(
            "feat-a",
            "working",
            "copy \x1b]52;c;ZXZpbA==\x07 this\r\n",
            1,
        )];
        inputs.commits = vec![("feat-a".into(), vec![commit(2, "\x1b[2Jwipe")])];
        inputs.notes = vec!["note \x1b[31m".into()];
        let timeline = build(inputs, &AgentFilter::All);
        for text in timeline
            .entries
            .iter()
            .map(|e| &e.summary)
            .chain(&timeline.notes)
        {
            assert!(!text.chars().any(char::is_control), "{text:?}");
        }
        assert!(
            timeline
                .entries
                .iter()
                .any(|e| e.summary == "working: copy  this  ")
        );
    }

    #[test]
    fn detach_and_end_become_entries() {
        let mut inputs = inputs(&["feat/a"]);
        inputs.manifest.agents[0].detached_at = Some(t(9));
        inputs.manifest.agents[0].end_commit = Some("0123456789abcdef".into());
        inputs.manifest.ended_at = Some(t(10));
        let timeline = build(inputs, &AgentFilter::All);
        let tail: Vec<&str> = timeline.entries[2..]
            .iter()
            .map(|e| e.summary.as_str())
            .collect();
        assert_eq!(tail, ["feat/a detached at 0123456", "session paw-x ended"]);
    }
}
