//! Agent CLI transcripts, read in place through one source per transcript
//! format (a Strategy), with [`NoTranscript`] for every CLI that has none.
//!
//! git-paw never copies a transcript: the timeline reads it from the CLI's
//! own directory, and a transcript the CLI has deleted is simply absent.

use std::io::BufRead;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde_json::Value;

use super::timeline::{TranscriptTurn, TurnKind};
use crate::agent_cli::usage::claude_config_dirs;
use crate::agent_cli::{CliFamily, CliProfile};
use crate::logging::manifest::ManifestAgent;

/// Where a transcript source may look, passed explicitly so that tests never
/// depend on the process environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranscriptEnv {
    /// The parent directory of the CLI's configured `settings_path`.
    pub settings_dir: Option<PathBuf>,
    /// The directory `CLAUDE_CONFIG_DIR` names.
    pub claude_config_dir: Option<PathBuf>,
    /// The home directory.
    pub home: Option<PathBuf>,
}

/// The result of looking for an agent's transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Located {
    /// The transcript file.
    Found(PathBuf),
    /// No transcript, and the note saying why.
    Unavailable(String),
}

/// A transcript read by a source's parser.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedTranscript {
    /// The turns, in file order.
    pub turns: Vec<TranscriptTurn>,
    /// How many lines could not be parsed.
    pub skipped: usize,
}

/// One transcript format: where a CLI keeps an agent's transcript, and how to
/// turn it into timeline turns.
pub trait TranscriptSource {
    /// Finds `agent`'s transcript.
    fn locate(&self, agent: &ManifestAgent, env: &TranscriptEnv) -> Located;

    /// Parses a transcript. Never fails: unreadable lines are counted.
    fn parse(&self, reader: &mut dyn BufRead) -> ParsedTranscript;
}

/// The source of every CLI without a transcript format: no entries, one note.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoTranscript;

impl TranscriptSource for NoTranscript {
    fn locate(&self, agent: &ManifestAgent, _env: &TranscriptEnv) -> Located {
        Located::Unavailable(format!(
            "{}: CLI '{}' has no transcript source",
            agent.branch, agent.cli
        ))
    }

    fn parse(&self, _reader: &mut dyn BufRead) -> ParsedTranscript {
        ParsedTranscript::default()
    }
}

/// Claude Code's transcript format (verified against Claude Code 2.1.334,
/// `tests/fixtures/claude_transcript/README.md`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ClaudeTranscript;

/// The transcript source of the CLI `profile` resolves to.
#[must_use]
pub fn source_for(profile: &CliProfile) -> &'static dyn TranscriptSource {
    match profile.family() {
        CliFamily::Claude => &ClaudeTranscript,
        _ => &NoTranscript,
    }
}

/// Whether `id` has the canonical UUID shape (8-4-4-4-12 hex digits), the
/// only shape ever used to build a transcript path.
#[must_use]
pub fn is_canonical_uuid(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// Whether `path` is a real directory, not a symbolic link to one.
fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir())
}

impl TranscriptSource for ClaudeTranscript {
    fn locate(&self, agent: &ManifestAgent, env: &TranscriptEnv) -> Located {
        let Some(id) = agent.cli_session_id.as_deref() else {
            return Located::Unavailable(format!(
                "{}: no transcript id was recorded",
                agent.branch
            ));
        };
        if !is_canonical_uuid(id) {
            return Located::Unavailable(format!(
                "{}: no usable transcript id (the recorded id is not a UUID)",
                agent.branch
            ));
        }
        let file = format!("{id}.jsonl");
        let dirs = claude_config_dirs(
            env.settings_dir.as_deref(),
            env.claude_config_dir.clone(),
            env.home.clone(),
        );
        for dir in dirs {
            let projects = dir.join("projects");
            if !is_real_dir(&projects) {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&projects) else {
                continue;
            };
            let mut projects: Vec<PathBuf> = entries
                .flatten()
                // `DirEntry::file_type` does not follow symbolic links.
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .collect();
            projects.sort();
            if let Some(found) = projects
                .into_iter()
                .map(|p| p.join(&file))
                .find(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file()))
            {
                return Located::Found(found);
            }
        }
        Located::Unavailable(format!(
            "{}: transcript {file} not found (the CLI may have deleted it)",
            agent.branch
        ))
    }

    fn parse(&self, reader: &mut dyn BufRead) -> ParsedTranscript {
        let mut parsed = ParsedTranscript::default();
        for line in reader.lines() {
            let Ok(line) = line else {
                parsed.skipped += 1;
                continue;
            };
            if line.trim().is_empty() {
                continue;
            }
            match claude_turns(&line) {
                Some(turns) => parsed.turns.extend(turns),
                None => parsed.skipped += 1,
            }
        }
        parsed
    }
}

/// The turns of one Claude transcript line: empty for a record that holds no
/// conversation turn, `None` for a line that does not parse.
fn claude_turns(line: &str) -> Option<Vec<TranscriptTurn>> {
    let record: Value = serde_json::from_str(line).ok()?;
    let record = record.as_object()?;
    let user = match record.get("type").and_then(Value::as_str) {
        Some("user") => true,
        Some("assistant") => false,
        _ => return Some(Vec::new()),
    };
    let at = record
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())?
        .with_timezone(&Utc);
    let text_kind = if user {
        TurnKind::Prompt
    } else {
        TurnKind::Message
    };
    let turn = |kind, text: String| TranscriptTurn { at, kind, text };

    let content = record.get("message")?.get("content")?;
    if let Some(text) = content.as_str() {
        return Some(
            first_line(text)
                .map(|t| turn(text_kind, t))
                .into_iter()
                .collect(),
        );
    }
    let mut turns = Vec::new();
    for block in content.as_array()? {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(text) = block
                    .get("text")
                    .and_then(Value::as_str)
                    .and_then(first_line)
                {
                    turns.push(turn(text_kind, text));
                }
            }
            Some("tool_use") => {
                let name = block.get("name").and_then(Value::as_str).unwrap_or("tool");
                let text = match block.get("input").and_then(primary_target) {
                    Some(target) => format!("{name}: {target}"),
                    None => name.to_owned(),
                };
                turns.push(turn(TurnKind::Tool, text));
            }
            // Tool results and thinking are never rendered.
            _ => {}
        }
    }
    Some(turns)
}

/// The first non-blank line of `text`, trimmed.
fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_owned)
}

/// A tool call's primary target: the first of `command`, `file_path`, `path`,
/// `pattern` or `url` its input holds, first line only.
fn primary_target(input: &Value) -> Option<String> {
    ["command", "file_path", "path", "pattern", "url"]
        .iter()
        .find_map(|key| input.get(key).and_then(Value::as_str).and_then(first_line))
}

/// Reads `agent`'s transcript turns through `source`, with the notes saying
/// why there are none or some lines were skipped.
#[must_use]
pub fn read_transcript(
    source: &dyn TranscriptSource,
    agent: &ManifestAgent,
    env: &TranscriptEnv,
) -> (Vec<TranscriptTurn>, Vec<String>) {
    let path = match source.locate(agent, env) {
        Located::Found(path) => path,
        Located::Unavailable(note) => return (Vec::new(), vec![note]),
    };
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(e) => {
            return (
                Vec::new(),
                vec![format!("{}: cannot read transcript: {e}", agent.branch)],
            );
        }
    };
    let parsed = source.parse(&mut std::io::BufReader::new(file));
    let notes = (parsed.skipped > 0)
        .then(|| {
            let lines = if parsed.skipped == 1 { "line" } else { "lines" };
            format!(
                "{}: skipped {} unreadable transcript {lines}",
                agent.branch, parsed.skipped
            )
        })
        .into_iter()
        .collect();
    (parsed.turns, notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use tempfile::TempDir;

    const ID: &str = "0b6c1f0e-8d2a-4c55-9a51-3f0e7d2b9c11";
    const FIXTURE: &str = include_str!("../../tests/fixtures/claude_transcript/session.jsonl");

    fn agent(cli: &str, id: Option<&str>) -> ManifestAgent {
        ManifestAgent {
            agent_id: "feat-a".into(),
            branch: "feat/a".into(),
            cli: cli.into(),
            cli_session_id: id.map(str::to_owned),
            worktree_path: PathBuf::from("/wt"),
            start_commit: String::new(),
            attached_at: DateTime::<Utc>::default(),
            detached_at: None,
            end_commit: None,
        }
    }

    /// A home directory whose `~/.claude/projects/<dir>/` holds the fixture.
    fn home_with_fixture() -> (TempDir, TranscriptEnv) {
        let home = TempDir::new().unwrap();
        let project = home.path().join(".claude/projects/-wt-a");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(format!("{ID}.jsonl")), FIXTURE).unwrap();
        let env = TranscriptEnv {
            home: Some(home.path().to_path_buf()),
            ..TranscriptEnv::default()
        };
        (home, env)
    }

    fn texts(turns: &[TranscriptTurn]) -> Vec<(TurnKind, &str)> {
        turns.iter().map(|t| (t.kind, t.text.as_str())).collect()
    }

    #[test]
    fn transcript_rendered() {
        let (_home, env) = home_with_fixture();
        let (turns, notes) = read_transcript(&ClaudeTranscript, &agent("claude", Some(ID)), &env);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(
            texts(&turns),
            [
                (TurnKind::Prompt, "Add a login form"),
                (TurnKind::Message, "I'll add the form first."),
                (TurnKind::Tool, "Bash: cargo test login"),
                (TurnKind::Tool, "Edit: src/login.rs"),
                (TurnKind::Tool, "TodoWrite"),
            ]
        );
        assert_eq!(turns[0].at.to_rfc3339(), "2026-10-18T10:00:03.112+00:00");
    }

    #[test]
    fn tool_results_are_not_rendered() {
        let parsed = ClaudeTranscript.parse(&mut FIXTURE.as_bytes());
        assert!(
            parsed
                .turns
                .iter()
                .all(|t| !t.text.contains("SECRET_TOKEN"))
        );
    }

    #[test]
    fn unparseable_transcript_lines_are_counted() {
        let input = format!("{FIXTURE}{{\"type\":\"user\",\"times\n");
        let parsed = ClaudeTranscript.parse(&mut input.as_bytes());
        assert_eq!((parsed.turns.len(), parsed.skipped), (5, 1));
    }

    #[test]
    fn non_uuid_session_id_is_never_used_as_a_path() {
        let (home, env) = home_with_fixture();
        // A traversal id naming a real file outside `projects/`.
        std::fs::write(home.path().join("evil.jsonl"), FIXTURE).unwrap();
        for id in [
            "../../evil",
            "../../../etc/passwd",
            "0B6C1F0E-8D2A-4C55-9A51-3F0E7D2B9C1",
        ] {
            let (turns, notes) =
                read_transcript(&ClaudeTranscript, &agent("claude", Some(id)), &env);
            assert!(turns.is_empty());
            assert!(notes[0].contains("no usable transcript id"), "{notes:?}");
        }
    }

    #[test]
    fn transcript_no_longer_present() {
        let (home, env) = home_with_fixture();
        std::fs::remove_dir_all(home.path().join(".claude/projects/-wt-a")).unwrap();
        let (turns, notes) = read_transcript(&ClaudeTranscript, &agent("claude", Some(ID)), &env);
        assert!(turns.is_empty());
        assert!(notes[0].contains("not found"), "{notes:?}");
    }

    #[test]
    fn cli_without_a_transcript_source() {
        let profile = CliProfile::resolve_in("codex", &HashMap::new(), None);
        let source = source_for(&profile);
        let (turns, notes) =
            read_transcript(source, &agent("codex", Some(ID)), &TranscriptEnv::default());
        assert!(turns.is_empty());
        assert_eq!(notes, ["feat/a: CLI 'codex' has no transcript source"]);
    }

    #[test]
    fn a_claude_family_variant_resolves_the_claude_source() {
        let clis = HashMap::from([(
            "claude-oss".to_string(),
            crate::config::CustomCli {
                command: "claude".into(),
                family: Some("claude".into()),
                ..crate::config::CustomCli::default()
            },
        )]);
        let (_home, env) = home_with_fixture();
        let source = source_for(&CliProfile::resolve_in("claude-oss", &clis, None));
        let (turns, _) = read_transcript(source, &agent("claude-oss", Some(ID)), &env);
        assert_eq!(turns.len(), 5);
    }

    #[test]
    fn earlier_candidate_dirs_win_and_links_are_not_followed() {
        let (home, mut env) = home_with_fixture();
        let settings = TempDir::new().unwrap();
        // A symbolic link to the real project under the settings dir is skipped.
        let projects = settings.path().join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        std::os::unix::fs::symlink(
            home.path().join(".claude/projects/-wt-a"),
            projects.join("linked"),
        )
        .unwrap();
        env.settings_dir = Some(settings.path().to_path_buf());
        match ClaudeTranscript.locate(&agent("claude", Some(ID)), &env) {
            Located::Found(path) => assert!(path.starts_with(home.path()), "{path:?}"),
            Located::Unavailable(note) => panic!("{note}"),
        }
        // A real project under the settings dir wins over the home one.
        let real = projects.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join(format!("{ID}.jsonl")), FIXTURE).unwrap();
        assert_eq!(
            ClaudeTranscript.locate(&agent("claude", Some(ID)), &env),
            Located::Found(real.join(format!("{ID}.jsonl")))
        );
    }

    #[test]
    fn uuid_shape() {
        assert!(is_canonical_uuid(ID));
        assert!(!is_canonical_uuid("0b6c1f0e8d2a4c559a513f0e7d2b9c11"));
        assert!(!is_canonical_uuid("0b6c1f0e-8d2a-4c55-9a51-3f0e7d2b9c1g"));
    }
}
