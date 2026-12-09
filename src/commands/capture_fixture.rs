//! `git paw __capture-fixture` — write one unreviewed conformance case
//! (`cli-support-matrix`, design D8).
//!
//! A maintainer runs it against a live agent to record what the agent's
//! screen shows, read the way the drive loop reads it (the terminal port's
//! `capture_tail`), or, with `--stdin`, a piece of CLI text such as a version
//! banner or help output. The case is written with `reviewed = false` and its
//! `expect` pre-filled from git-paw's own reading, so it fails the
//! conformance suite until a maintainer confirms the expectation and scrubs
//! the capture.
//!
//! The command never sends input to the agent, never overwrites a case, and
//! writes only inside the `--out` directory it is given.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::agent_cli::{CliProfile, LifecycleStep, parse_cli_version};
use crate::commands::output::Output;
use crate::commands::send::{SendTarget, load_session, surface_of};
use crate::error::PawError;
use crate::surface_reading::{READING_KEYS, read_surface};
use crate::terminal::TerminalBackend;

/// The manifest format written.
const FORMAT: u32 = 1;

/// The reminder printed after every capture.
pub const SCRUB_REMINDER: &str = "Review the case before committing it: confirm each `expect` value \
     states the CORRECT behaviour (not just what git-paw read), remove any secret, token, account \
     name or personal path from the case file, then set `reviewed = true`.";

/// What to capture.
#[derive(Debug, Clone)]
pub struct CaptureRequest {
    /// The agent whose CLI the case records.
    pub agent: String,
    /// The case name: kebab-case, unique in the manifest.
    pub case: String,
    /// The lifecycle step id the case is evidence for.
    pub step: String,
    /// The fixture directory (`<binary>/<version>/`) to write into.
    pub out: PathBuf,
    /// The CLI version for a new manifest; defaults to the directory name.
    pub cli_version: Option<String>,
}

/// What was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureReport {
    /// The case file written.
    pub file: PathBuf,
    /// The manifest written or extended.
    pub manifest: PathBuf,
}

/// Whether `name` is kebab-case: `^[a-z0-9]+(-[a-z0-9]+)*$`.
#[must_use]
pub fn is_kebab_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

/// Replaces `worktree` and then `home` with their placeholders, so a capture
/// carries no machine-specific path.
#[must_use]
pub fn insert_placeholders(text: &str, worktree: &Path, home: Option<&Path>) -> String {
    let mut out = text.to_string();
    let worktree = worktree.display().to_string();
    if !worktree.is_empty() {
        out = out.replace(&worktree, "{{WORKTREE_ROOT}}");
    }
    if let Some(home) = home.map(|h| h.display().to_string())
        && !home.is_empty()
        && home != "/"
    {
        out = out.replace(&home, "{{HOME}}");
    }
    out
}

/// A TOML basic string for `s`.
fn toml_string(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

/// Captures one case for `req` from the session in `target`, reading the
/// agent's screen through `backend` (or `stdin_text` for a text case), and
/// writes it into `req.out`.
///
/// # Errors
///
/// A bad case name or step, an unknown agent or one with no live surface,
/// an unreadable screen, an existing case of the same name or file, or a
/// write failure. Nothing is written on error.
// One linear validate → read → write sequence; splitting it hides the order.
#[allow(clippy::too_many_lines)]
pub fn capture<B: TerminalBackend>(
    target: &SendTarget<'_>,
    backend: &B,
    req: &CaptureRequest,
    stdin_text: Option<&str>,
    home: Option<&Path>,
    today: &str,
) -> Result<CaptureReport, PawError> {
    let fail = |msg: String| Err(PawError::SessionError(msg));
    if !is_kebab_name(&req.case) {
        return fail(format!(
            "case name '{}' must be kebab-case (lowercase letters, digits and single hyphens)",
            req.case
        ));
    }
    let Some(step) = LifecycleStep::from_id(&req.step) else {
        return fail(format!(
            "unknown step '{}' (expected one of: {})",
            req.step,
            LifecycleStep::ALL.map(LifecycleStep::id).join(", ")
        ));
    };
    let Some(agent) = target.roster.iter().find(|a| a.agent_id == req.agent) else {
        return fail(format!(
            "`{}` is not a coding agent in session {}",
            req.agent, target.session
        ));
    };
    let cli = CliProfile::resolve(&agent.cli, target.clis);

    let file_name = format!("{}.txt", req.case);
    let file = req.out.join(&file_name);
    let manifest = req.out.join("manifest.toml");
    // Writes land only in `--out`: a case file or manifest that is a link
    // could send them anywhere.
    if fs::symlink_metadata(&manifest).is_ok_and(|m| m.file_type().is_symlink()) {
        return fail(format!(
            "{} is a symbolic link; refusing to write through it",
            manifest.display()
        ));
    }
    let existing = fs::read_to_string(&manifest).ok();
    if fs::symlink_metadata(&file).is_ok()
        || existing.as_deref().is_some_and(|m| {
            m.lines()
                .any(|l| l.trim() == format!("name = {}", toml_string(&req.case)))
        })
    {
        return fail(format!(
            "case '{}' already exists in {}; choose another name",
            req.case,
            req.out.display()
        ));
    }

    let (kind, body, expect) = if let Some(text) = stdin_text {
        let body = insert_placeholders(text, &agent.worktree, home);
        let mut expect = Vec::new();
        if step == LifecycleStep::Detection {
            let version = parse_cli_version(&body).unwrap_or_else(|| "none".to_string());
            expect.push(("version".to_string(), version));
        }
        ("text", body, expect)
    } else {
        let Some(position) = surface_of(backend, target.session, agent) else {
            return fail(format!("no live surface for agent `{}`", req.agent));
        };
        let surface = backend.surface_at(target.session, position);
        let Some(screen) = backend.capture_tail(&surface) else {
            return fail(format!(
                "the screen of agent `{}` could not be read",
                req.agent
            ));
        };
        let body = insert_placeholders(&screen, &agent.worktree, home);
        let profile = cli.compiled_prompt_profile()?;
        let reading = read_surface(&body, &profile, cli.family());
        let expect = READING_KEYS
            .iter()
            .filter_map(|k| reading.value(k).map(|v| ((*k).to_string(), v)))
            .collect();
        ("screen", body, expect)
    };

    let mut entry = String::new();
    let _ = writeln!(entry, "\n[[case]]");
    let _ = writeln!(entry, "name = {}", toml_string(&req.case));
    let _ = writeln!(entry, "step = {}", toml_string(step.id()));
    let _ = writeln!(entry, "kind = {}", toml_string(kind));
    let _ = writeln!(entry, "file = {}", toml_string(&file_name));
    let _ = writeln!(entry, "reviewed = false");
    let fields: Vec<String> = expect
        .iter()
        .map(|(k, v)| format!("{k} = {}", toml_string(v)))
        .collect();
    let _ = writeln!(entry, "expect = {{ {} }}", fields.join(", "));

    let manifest_text = if let Some(text) = existing {
        format!("{}{entry}", text.trim_end_matches('\n').to_string() + "\n")
    } else {
        let version = req.cli_version.clone().unwrap_or_else(|| {
            req.out
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        });
        format!(
            "format = {FORMAT}\ncli = {}\nversion = {}\ncaptured_on = {}\n{entry}",
            toml_string(cli.id()),
            toml_string(&version),
            toml_string(today),
        )
    };

    fs::create_dir_all(&req.out)?;
    fs::write(&file, body)?;
    if let Err(e) = fs::write(&manifest, manifest_text) {
        let _ = fs::remove_file(&file);
        return Err(e.into());
    }
    Ok(CaptureReport { file, manifest })
}

/// `git paw __capture-fixture`: resolves the session from `cwd`, captures
/// through tmux, and prints what was written and the scrub reminder.
///
/// # Errors
///
/// As [`capture`], or when the session cannot be resolved.
pub fn capture_fixture(
    cwd: &Path,
    req: &CaptureRequest,
    stdin_text: Option<&str>,
    out: &mut dyn Output,
) -> Result<(), PawError> {
    // Validate the name before anything is looked up, so a traversing name
    // is rejected without touching the session or the filesystem.
    if !is_kebab_name(&req.case) {
        return Err(PawError::SessionError(format!(
            "case name '{}' must be kebab-case (lowercase letters, digits and single hyphens)",
            req.case
        )));
    }
    let context = match load_session(
        &crate::command_runner::RealCommandRunner,
        cwd,
        "git paw __capture-fixture",
    )? {
        Ok(context) => context,
        Err(reason) => return Err(PawError::SessionError(reason)),
    };
    let home = crate::dirs::home_dir();
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let report = capture(
        &context.target(),
        &crate::terminal::tmux::TmuxBackend::new(),
        req,
        stdin_text,
        home.as_deref(),
        &today,
    )?;
    out.line(&format!(
        "wrote {} (reviewed = false) and {}",
        report.file.display(),
        report.manifest.display()
    ));
    out.warn(SCRUB_REMINDER);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::send::RosterAgent;
    use crate::domain::SessionName;
    use crate::terminal::fake::{FakeBackend, Operation};
    use std::collections::HashMap;

    const SESSION: &str = "paw-x";

    struct Fixture {
        dir: tempfile::TempDir,
        worktree: PathBuf,
        roster: Vec<RosterAgent>,
        backend: FakeBackend,
    }

    fn fixture(screen: &str) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path().join("wt-feat-x");
        fs::create_dir_all(&worktree).unwrap();
        let backend = FakeBackend::new();
        let surface = backend.add_surface(SESSION, 2, Some(&worktree));
        let screen = screen.replace("<WT>", &worktree.display().to_string());
        backend.script_screens(&surface, &[Some(&screen)]);
        Fixture {
            roster: vec![RosterAgent {
                agent_id: "feat-x".to_string(),
                worktree: worktree.clone(),
                cli: "claude".to_string(),
            }],
            dir,
            worktree,
            backend,
        }
    }

    fn run(
        fx: &Fixture,
        case: &str,
        step: &str,
        stdin: Option<&str>,
    ) -> Result<CaptureReport, PawError> {
        let clis = HashMap::new();
        let session = SessionName::from_recorded(SESSION.to_string());
        let target = SendTarget {
            repo_root: fx.dir.path(),
            session: &session,
            roster: &fx.roster,
            clis: &clis,
        };
        let req = CaptureRequest {
            agent: "feat-x".to_string(),
            case: case.to_string(),
            step: step.to_string(),
            out: fx.dir.path().join("out/claude/9.9.9"),
            cli_version: None,
        };
        capture(
            &target,
            &fx.backend,
            &req,
            stdin,
            Some(Path::new("/Users/someone")),
            "2026-12-09",
        )
    }

    const PROMPT: &str =
        "Do you want to allow this write to <WT>/src/lib.rs?\n❯ 1. Yes\n  2. No\n  Esc to cancel";

    /// Spec scenario "A screen capture is written unreviewed with
    /// placeholders": the case file and manifest entry are written, the
    /// worktree path is replaced, and the surface received no input.
    #[test]
    fn a_screen_capture_is_written_unreviewed_with_placeholders() {
        let fx = fixture(PROMPT);
        let report = run(&fx, "bash-prompt", "approval", None).expect("captured");
        let body = fs::read_to_string(&report.file).unwrap();
        assert!(body.contains("{{WORKTREE_ROOT}}/src/lib.rs"), "{body}");
        assert!(!body.contains(&fx.worktree.display().to_string()), "{body}");
        let manifest = fs::read_to_string(&report.manifest).unwrap();
        assert!(manifest.contains("name = \"bash-prompt\""), "{manifest}");
        assert!(manifest.contains("reviewed = false"), "{manifest}");
        assert!(manifest.contains("cli = \"claude\"") && manifest.contains("version = \"9.9.9\""));
        assert!(
            manifest.contains("option_one = \"once\""),
            "expect pre-filled: {manifest}"
        );
        assert!(
            !fx.backend.operations().iter().any(Operation::is_keystroke),
            "no input may reach the agent: {:?}",
            fx.backend.operations()
        );
    }

    /// Spec scenario "An existing case is not overwritten".
    #[test]
    fn an_existing_case_is_not_overwritten() {
        let fx = fixture(PROMPT);
        let report = run(&fx, "bash-prompt", "approval", None).unwrap();
        let before_manifest = fs::read_to_string(&report.manifest).unwrap();
        let before_file = fs::read_to_string(&report.file).unwrap();
        let err = run(&fx, "bash-prompt", "approval", None).expect_err("refused");
        assert!(err.to_string().contains("already exists"), "{err}");
        assert_eq!(
            fs::read_to_string(&report.manifest).unwrap(),
            before_manifest
        );
        assert_eq!(fs::read_to_string(&report.file).unwrap(), before_file);
    }

    /// Spec scenario "A traversing case name is rejected".
    #[test]
    fn a_traversing_case_name_is_rejected() {
        let fx = fixture(PROMPT);
        for name in ["../escape", "Bash", "a--b", "-a", "a/b", ""] {
            let err = run(&fx, name, "approval", None).expect_err(name);
            assert!(err.to_string().contains("kebab-case"), "{name}: {err}");
        }
        assert!(!fx.dir.path().join("out").exists(), "nothing written");
        assert!(!fx.dir.path().join("escape.txt").exists());
    }

    /// A second case appends to the manifest; a text case reads stdin and
    /// pre-fills the detection version.
    #[test]
    fn a_text_case_reads_stdin_and_appends() {
        let fx = fixture(PROMPT);
        run(&fx, "bash-prompt", "approval", None).unwrap();
        let report = run(&fx, "banner", "detection", Some("9.9.9 (Claude Code)\n")).unwrap();
        let manifest = fs::read_to_string(&report.manifest).unwrap();
        assert_eq!(manifest.matches("[[case]]").count(), 2, "{manifest}");
        assert!(manifest.contains("kind = \"text\""));
        assert!(manifest.contains("version = \"9.9.9\""));
        assert_eq!(manifest.matches("format = 1").count(), 1);
    }

    #[test]
    fn an_unknown_step_or_agent_is_rejected() {
        let fx = fixture(PROMPT);
        assert!(run(&fx, "x", "launching", None).is_err());
        let mut fx = fx;
        fx.roster.clear();
        assert!(run(&fx, "x", "approval", None).is_err());
    }

    #[test]
    fn a_linked_manifest_is_refused() {
        let fx = fixture(PROMPT);
        let out = fx.dir.path().join("out/claude/9.9.9");
        fs::create_dir_all(&out).unwrap();
        let elsewhere = fx.dir.path().join("elsewhere.toml");
        fs::write(&elsewhere, "keep").unwrap();
        std::os::unix::fs::symlink(&elsewhere, out.join("manifest.toml")).unwrap();
        assert!(run(&fx, "bash-prompt", "approval", None).is_err());
        assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "keep");
        assert!(!out.join("bash-prompt.txt").exists());
    }

    #[test]
    fn placeholders_replace_worktree_before_home() {
        let out = insert_placeholders(
            "/Users/me/wt/a and /Users/me/.claude",
            Path::new("/Users/me/wt"),
            Some(Path::new("/Users/me")),
        );
        assert_eq!(out, "{{WORKTREE_ROOT}}/a and {{HOME}}/.claude");
    }
}
