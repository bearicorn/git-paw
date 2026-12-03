//! `git paw replay`: a session record's timeline, its listing, and its raw
//! terminal captures.
//!
//! [`timeline`] is the pure core; [`record`], [`commits`] and [`transcript`]
//! read its inputs; [`select`] picks the record and the agent; this module
//! holds the listing model and the text renderers the binary prints.

pub mod commits;
pub mod player;
pub mod record;
pub mod select;
pub mod timeline;
pub mod transcript;

use chrono::{DateTime, TimeZone, Utc};

pub use timeline::{Timeline, sanitize_terminal_text, strip_ansi};

/// One session record in `git paw replay --list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordListing {
    /// The record's directory name.
    pub name: String,
    /// The session the record belongs to.
    pub session: String,
    /// When the run started.
    pub started_at: DateTime<Utc>,
    /// Whether the record predates per-run records (no manifest).
    pub legacy: bool,
    /// Which sources the record holds.
    pub sources: RecordSources,
    /// Its agents: the manifest's, or a legacy record's capture files'.
    pub agents: Vec<ListedAgent>,
}

/// The sources a session record holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordSources {
    /// A `manifest.json`.
    pub manifest: bool,
    /// A broker event record.
    pub events: bool,
    /// At least one terminal capture.
    pub terminal_capture: bool,
}

/// One agent of a [`RecordListing`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedAgent {
    /// The agent id.
    pub agent_id: String,
    /// The branch.
    pub branch: String,
    /// The CLI; unknown for a legacy record.
    pub cli: Option<String>,
}

/// The text form of `timeline`: a header naming the record, then one line per
/// entry with its time in `tz`, its agent (or `session`), its kind and its
/// summary. Columns are padded to the widest value.
#[must_use]
pub fn render_timeline<Tz: TimeZone>(timeline: &Timeline, tz: &Tz) -> Vec<String>
where
    Tz::Offset: std::fmt::Display,
{
    let agent = |e: &timeline::TimelineEntry| e.agent.clone().unwrap_or_else(|| "session".into());
    let agent_w = timeline
        .entries
        .iter()
        .map(|e| agent(e).chars().count())
        .max()
        .unwrap_or(0);
    let kind_w = timeline
        .entries
        .iter()
        .map(|e| e.kind.chars().count())
        .max()
        .unwrap_or(0);
    let mut lines = vec![format!(
        "Session record {} (session {}), started {}",
        timeline.record,
        timeline.session,
        timeline
            .started_at
            .with_timezone(tz)
            .format("%Y-%m-%d %H:%M:%S %:z"),
    )];
    lines.extend(timeline.entries.iter().map(|e| {
        let repeat = if e.repeat > 1 {
            format!(" (x{})", e.repeat)
        } else {
            String::new()
        };
        format!(
            "{}  {:<agent_w$}  {:<kind_w$}  {}{repeat}",
            e.at.with_timezone(tz).format("%H:%M:%S"),
            agent(e),
            e.kind,
            e.summary,
        )
        .trim_end()
        .to_owned()
    }));
    lines
}

/// The text form of `git paw replay --list`: each record newest first, with
/// its start time in `tz`, its sources and its agents.
#[must_use]
pub fn render_listing<Tz: TimeZone>(records: &[RecordListing], tz: &Tz) -> Vec<String>
where
    Tz::Offset: std::fmt::Display,
{
    if records.is_empty() {
        return vec![
            "No session records found. Enable [logging] and start a session to record one."
                .to_string(),
        ];
    }
    let mut lines = Vec::new();
    for record in records {
        let legacy = if record.legacy { "  (legacy)" } else { "" };
        lines.push(format!(
            "{}  started {}{legacy}",
            record.name,
            record
                .started_at
                .with_timezone(tz)
                .format("%Y-%m-%d %H:%M:%S %:z"),
        ));
        let sources: Vec<&str> = [
            (record.sources.manifest, "manifest"),
            (record.sources.events, "broker events"),
            (record.sources.terminal_capture, "terminal capture"),
        ]
        .into_iter()
        .filter_map(|(present, name)| present.then_some(name))
        .collect();
        let sources = if sources.is_empty() {
            "none".to_string()
        } else {
            sources.join(", ")
        };
        lines.push(format!("  sources: {sources}"));
        for agent in &record.agents {
            let cli = agent
                .cli
                .as_deref()
                .map(|c| format!("  {c}"))
                .unwrap_or_default();
            lines.push(format!("  {}  {}{cli}", agent.agent_id, agent.branch));
        }
    }
    lines.iter().map(|l| sanitize_terminal_text(l)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;
    use timeline::{EntrySource, TimelineEntry};

    fn at(h: u32, m: u32, s: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 18, h, m, s).unwrap()
    }

    #[test]
    fn timeline_text_has_a_header_and_aligned_local_times() {
        let entry = |agent: Option<&str>, kind: &str, summary: &str, repeat| TimelineEntry {
            at: at(8, 0, 1),
            agent: agent.map(str::to_owned),
            source: EntrySource::Broker,
            kind: kind.into(),
            summary: summary.into(),
            repeat,
        };
        let timeline = Timeline {
            record: "paw-x-20261018T080000Z".into(),
            session: "paw-x".into(),
            started_at: at(8, 0, 0),
            entries: vec![
                entry(None, "started", "session paw-x started", 1),
                entry(Some("feat-a"), "status", "working", 5),
            ],
            notes: vec!["not printed here".into()],
        };
        let plus2 = FixedOffset::east_opt(2 * 3600).unwrap();
        assert_eq!(
            render_timeline(&timeline, &plus2),
            [
                "Session record paw-x-20261018T080000Z (session paw-x), started 2026-10-18 10:00:00 +02:00",
                "10:00:01  session  started  session paw-x started",
                "10:00:01  feat-a   status   working (x5)",
            ]
        );
    }

    fn listing(name: &str, legacy: bool) -> RecordListing {
        RecordListing {
            name: name.into(),
            session: "paw-x".into(),
            started_at: at(8, 0, 0),
            legacy,
            sources: RecordSources {
                manifest: !legacy,
                events: !legacy,
                terminal_capture: true,
            },
            agents: vec![ListedAgent {
                agent_id: "feat-a".into(),
                branch: "feat/a".into(),
                cli: (!legacy).then(|| "claude".into()),
            }],
        }
    }

    #[test]
    fn sessions_available() {
        let lines = render_listing(
            &[
                listing("paw-x-20261018T080000Z", false),
                listing("paw-other", true),
            ],
            &Utc,
        );
        assert_eq!(
            lines,
            [
                "paw-x-20261018T080000Z  started 2026-10-18 08:00:00 +00:00",
                "  sources: manifest, broker events, terminal capture",
                "  feat-a  feat/a  claude",
                "paw-other  started 2026-10-18 08:00:00 +00:00  (legacy)",
                "  sources: terminal capture",
                "  feat-a  feat/a",
            ]
        );
    }

    #[test]
    fn no_sessions_available() {
        let lines = render_listing(&[], &Utc);
        assert!(lines[0].contains("No session records"), "{lines:?}");
    }
}
