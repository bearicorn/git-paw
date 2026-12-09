//! Launch-readiness gate for agent CLI panes (design D1, G1).
//!
//! Classifies a captured pane as ready / bare-shell / indeterminate and polls
//! (with a bounded relaunch budget) before boot-block injection.

use std::collections::HashMap;
use std::time::Duration;

use crate::agent_cli::{BlockingMarker, CliProfile, DialogMarker, NoticeMarker};
use crate::command_runner::CommandRunner;
use crate::config::{CliPromptProfile, CustomCli};
use crate::terminal::{Key, TerminalBackend};

// ---------------------------------------------------------------------------
// Launch-readiness gate (design D1, G1)
// ---------------------------------------------------------------------------

/// Splits a digit option (`1. …`, `2) …`) into its digit and its text.
fn digit_option(line: &str) -> Option<(u8, &str)> {
    let mut chars = line.chars();
    let digit = chars.next().filter(char::is_ascii_digit)?;
    matches!(chars.next(), Some('.' | ')')).then_some(())?;
    let digit = digit.to_digit(10).and_then(|d| u8::try_from(d).ok())?;
    Some((digit, chars.as_str()))
}

/// Scans `captured` for a numbered option line (`1. …`, `2) …`, optionally
/// prefixed with TUI decoration or one of `profile`'s `menu_cursor_glyphs`)
/// whose text contains `affirmative` (case-insensitive), returning its
/// leading digit. A cursor glyph is skipped only before a digit option.
///
/// Used to answer a recognised dialog by selecting the option whose WORDING
/// is affirmative, rather than a hardcoded digit or position — the
/// bypass-permissions dialog defaults its highlighted option to `No, exit`,
/// so answering by position risks accepting the wrong choice.
fn find_option_digit(captured: &str, affirmative: &str, profile: &CliPromptProfile) -> Option<u8> {
    captured.lines().find_map(|raw| {
        let line = raw.trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, '│' | '●' | '•' | '*' | '·')
        });
        let (digit, text) = digit_option(line).or_else(|| {
            profile
                .menu_cursor_glyphs
                .iter()
                .find_map(|glyph| line.strip_prefix(glyph.as_str()))
                .and_then(|rest| digit_option(rest.trim_start()))
        })?;
        text.to_ascii_lowercase()
            .contains(affirmative)
            .then_some(digit)
    })
}

/// Default per-attempt readiness timeout (ms). Matches the prior fixed
/// pre-injection sleep so the conservative fall-back path (an unrecognised CLI
/// that never matches a marker) is never slower than the old behaviour; a
/// recognised CLI returns as soon as its marker appears, typically sooner.
/// Overridable via `GIT_PAW_READINESS_TIMEOUT_MS` so tests exercise the
/// fall-back path quickly.
const READINESS_TIMEOUT_MS: u64 = 2000;
/// Interval between readiness polls (ms).
const READINESS_POLL_INTERVAL_MS: u64 = 150;
/// Number of CLI relaunch attempts after a bare-shell timeout before falling
/// back to injection.
const READINESS_RELAUNCH_ATTEMPTS: usize = 1;

/// Classification of a captured pane's content for the launch-readiness gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneReadiness {
    /// A CLI-readiness marker was observed; the boot block is safe to inject.
    Ready,
    /// The pane is still a bare shell prompt (the CLI never started) — the
    /// G1 condition; relaunch is warranted.
    BareShell,
    /// A recognised first-run acceptance/trust dialog is showing (GP-03b).
    /// Carries the 1-based option digit that selects its affirmative choice,
    /// or `None` when the digit could not be determined from the capture —
    /// the gate fails the launch loudly rather than guessing.
    Dialog(Option<u8>),
    /// A provider-declared start-up notice is showing; carries its dismiss
    /// key.
    Notice(Key),
    /// A provider-declared blocking dialog is showing: the CLI says it
    /// cannot serve.
    Blocking,
    /// Neither ready nor an obvious bare shell (e.g. a blank/clearing screen
    /// or an unrecognised CLI). Wait, then conservatively fall back.
    Indeterminate,
}

/// Outcome of gating a pane before boot-block injection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadinessOutcome {
    /// A CLI-readiness marker was observed; inject the boot block.
    Ready,
    /// The readiness budget elapsed without a positive classification (an
    /// unrecognised CLI, or a relaunched-but-never-ready pane). The caller
    /// injects anyway — behaviour matches the prior fixed-sleep launch.
    FellBack,
    /// A first-run acceptance/trust dialog was recognised but the gate could
    /// not resolve it — either its affirmative option's digit could not be
    /// determined, or it was answered but the pane never reached
    /// [`PaneReadiness::Ready`] within the launch budget (GP-03b). The
    /// caller SHALL NOT relaunch into the dialog and SHALL NOT inject the
    /// boot block on top of it — the launch fails loudly instead.
    DialogStuck,
    /// A provider-declared blocking dialog is showing; carries the
    /// recognised line. Nothing was sent; the launch fails saying the CLI
    /// reports it is unavailable.
    Blocked(String),
}

/// Per-attempt timeout, poll interval, and relaunch budget for the gate.
#[derive(Debug, Clone, Copy)]
pub struct ReadinessBudget {
    /// Interval between `capture-pane` polls.
    pub poll_interval: Duration,
    /// How long to poll for readiness within a single attempt before declaring
    /// the attempt timed out.
    pub timeout: Duration,
    /// Number of CLI relaunch attempts after a bare-shell timeout.
    pub relaunch_attempts: usize,
}

impl Default for ReadinessBudget {
    fn default() -> Self {
        let timeout_ms = std::env::var("GIT_PAW_READINESS_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(READINESS_TIMEOUT_MS);
        Self {
            poll_interval: Duration::from_millis(READINESS_POLL_INTERVAL_MS),
            timeout: Duration::from_millis(timeout_ms),
            relaunch_attempts: READINESS_RELAUNCH_ATTEMPTS,
        }
    }
}

/// Returns whether `captured` (the last non-empty line) looks like a returned
/// shell prompt — ending in a common prompt sigil. Used to distinguish the
/// G1 bare-shell condition from a CLI whose UI simply has not rendered yet.
#[must_use]
pub fn looks_like_bare_shell(captured: &str) -> bool {
    match captured.lines().rev().find(|l| !l.trim().is_empty()) {
        Some(line) => {
            let trimmed = line.trim_end();
            trimmed.ends_with('$')
                || trimmed.ends_with('%')
                || trimmed.ends_with('#')
                || trimmed.ends_with('❯')
                || trimmed.ends_with('➜')
        }
        None => false,
    }
}

/// Classify a captured pane's content for the readiness gate.
///
/// `dialogs` are compiled provider data ([`CliProfile::dialog_markers`]),
/// never read from a profile, so no configuration can make the gate answer
/// one.
#[must_use]
pub fn classify_pane_readiness(
    captured: &str,
    profile: &CliPromptProfile,
    dialogs: &[DialogMarker],
) -> PaneReadiness {
    if profile
        .readiness_markers
        .iter()
        .any(|m| captured.contains(m.as_str()))
    {
        return PaneReadiness::Ready;
    }
    if let Some(marker) = dialogs.iter().find(|d| captured.contains(d.heading)) {
        return PaneReadiness::Dialog(find_option_digit(captured, marker.affirmative, profile));
    }
    if looks_like_bare_shell(captured) {
        PaneReadiness::BareShell
    } else {
        PaneReadiness::Indeterminate
    }
}

/// [`classify_pane_readiness`] with the provider's start-up notices and
/// blocking dialogs, which are checked first: a dialog drawn over the idle
/// screen can leave its readiness markers visible.
#[must_use]
pub fn classify_pane_startup(
    captured: &str,
    profile: &CliPromptProfile,
    dialogs: &[DialogMarker],
    notices: &[NoticeMarker],
    blocking: &[BlockingMarker],
) -> PaneReadiness {
    if blocking.iter().any(|b| captured.contains(b.heading)) {
        return PaneReadiness::Blocking;
    }
    if let Some(notice) = notices.iter().find(|n| captured.contains(n.heading)) {
        return PaneReadiness::Notice(notice.dismiss);
    }
    classify_pane_readiness(captured, profile, dialogs)
}

/// The trimmed line of `captured` that carries a blocking dialog's heading.
#[must_use]
pub fn blocking_line(captured: &str, blocking: &[BlockingMarker]) -> Option<String> {
    captured.lines().find_map(|line| {
        blocking
            .iter()
            .any(|b| line.contains(b.heading))
            .then(|| line.trim().to_string())
    })
}

/// A provider's compiled start-up data beyond its acceptance dialogs.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct StartupData<'a> {
    /// Notices to dismiss.
    pub notices: &'a [NoticeMarker],
    /// Dialogs never answered.
    pub blocking: &'a [BlockingMarker],
}

/// Core readiness loop, generic over the capture, relaunch, sleep, and
/// dialog-answer primitives so it is unit-testable without a live tmux server
/// or wall-clock waits (design D1; dialog handling GP-03b).
///
/// Polls `capture` on `budget.poll_interval` until a [`PaneReadiness::Ready`]
/// classification is seen or `budget.timeout` elapses. On a bare-shell timeout
/// it invokes `relaunch` and re-polls, up to `budget.relaunch_attempts`. An
/// indeterminate or persistently-bare pane returns [`ReadinessOutcome::FellBack`].
///
/// A recognised first-run acceptance/trust dialog is answered via `answer`
/// (called with the affirmative option's digit) AT MOST ONCE per attempt,
/// then re-polled for [`PaneReadiness::Ready`] within the same timeout — it
/// is NEVER treated as a bare shell and relaunched (which would just re-open
/// the dialog). A dialog whose digit could not be determined, or one that was
/// answered but never reached `Ready` before the budget elapsed, returns
/// [`ReadinessOutcome::DialogStuck`] immediately rather than falling back to
/// injection.
#[cfg(test)]
pub(crate) fn gate_pane_generic<C, R, S, A>(
    budget: ReadinessBudget,
    profile: &CliPromptProfile,
    dialogs: &[DialogMarker],
    capture: C,
    relaunch: R,
    sleep: S,
    answer: A,
) -> ReadinessOutcome
where
    C: FnMut() -> Option<String>,
    R: FnMut(),
    S: FnMut(Duration),
    A: FnMut(u8),
{
    gate_pane_startup(
        budget,
        profile,
        dialogs,
        StartupData::default(),
        capture,
        relaunch,
        sleep,
        answer,
        |_| {},
    )
}

/// [`gate_pane_generic`] with the provider's start-up notices and blocking
/// dialogs. A recognised notice's dismiss key goes through `dismiss` at most
/// once per attempt, only after a read that recognised it; no text is sent
/// while it shows. A notice still showing when the budget ends, like an
/// answered dialog that never cleared, is [`ReadinessOutcome::DialogStuck`].
/// A blocking dialog is never answered: the gate returns
/// [`ReadinessOutcome::Blocked`] with its line at once.
#[allow(clippy::too_many_arguments)]
pub(crate) fn gate_pane_startup<C, R, S, A, D>(
    budget: ReadinessBudget,
    profile: &CliPromptProfile,
    dialogs: &[DialogMarker],
    startup: StartupData<'_>,
    mut capture: C,
    mut relaunch: R,
    mut sleep: S,
    mut answer: A,
    mut dismiss: D,
) -> ReadinessOutcome
where
    C: FnMut() -> Option<String>,
    R: FnMut(),
    S: FnMut(Duration),
    A: FnMut(u8),
    D: FnMut(Key),
{
    let classify = |captured: &str| {
        classify_pane_startup(
            captured,
            profile,
            dialogs,
            startup.notices,
            startup.blocking,
        )
    };
    for attempt in 0..=budget.relaunch_attempts {
        let mut waited = Duration::ZERO;
        let mut answered = false;
        let mut dismissed = false;
        let mut notice_showing;
        loop {
            let captured = capture().unwrap_or_default();
            notice_showing = false;
            match classify(&captured) {
                PaneReadiness::Ready => return ReadinessOutcome::Ready,
                PaneReadiness::Blocking => {
                    return ReadinessOutcome::Blocked(
                        blocking_line(&captured, startup.blocking).unwrap_or_default(),
                    );
                }
                PaneReadiness::Notice(key) => {
                    notice_showing = true;
                    if !dismissed {
                        dismiss(key);
                        dismissed = true;
                    }
                }
                PaneReadiness::Dialog(None) => return ReadinessOutcome::DialogStuck,
                PaneReadiness::Dialog(Some(digit)) if !answered => {
                    answer(digit);
                    answered = true;
                }
                _ => {}
            }
            if waited >= budget.timeout {
                break;
            }
            sleep(budget.poll_interval);
            waited = waited.saturating_add(budget.poll_interval);
        }
        if answered || dismissed || notice_showing {
            // Answered or dismissed but never reached Ready: never relaunch
            // into a dialog already progressed past — fail loudly instead.
            return ReadinessOutcome::DialogStuck;
        }
        // Attempt timed out. Relaunch only when the pane is positively a bare
        // shell AND a relaunch attempt remains; otherwise fall back.
        let final_state = classify(&capture().unwrap_or_default());
        if final_state == PaneReadiness::BareShell && attempt < budget.relaunch_attempts {
            relaunch();
        } else {
            break;
        }
    }
    ReadinessOutcome::FellBack
}

/// A pane's CLI, as the two names the launch path keeps apart.
///
/// `cli_id` is the identity — the `[clis.<name>]` key, or a built-in /
/// pass-through name — and keys every per-CLI lookup. `cli_command` is what
/// the pane actually runs ([`crate::config::launch_command`]). They coincide
/// for a CLI with no `[clis]` entry and diverge for a variant whose
/// `command` differs from its key.
pub(crate) struct PaneCli<'a, S> {
    /// The CLI identity, which resolves the prompt profile.
    pub cli_id: &'a str,
    /// The command a bare-shell relaunch types into the pane.
    pub cli_command: &'a str,
    /// The merged `[clis]` table the profile is resolved against.
    pub clis: &'a HashMap<String, CustomCli, S>,
}

/// A pane's CLI identity, launch command and `[clis]` table.
#[cfg(test)]
pub(crate) fn pane_cli<'a, S>(
    cli_id: &'a str,
    cli_command: &'a str,
    clis: &'a HashMap<String, CustomCli, S>,
) -> PaneCli<'a, S> {
    PaneCli {
        cli_id,
        cli_command,
        clis,
    }
}

/// Gate an agent pane before boot-block injection (design D1, G1; dialog
/// handling GP-03b).
///
/// Polls `tmux capture-pane` for a CLI-readiness marker. If the pane is still a
/// bare shell when the per-attempt timeout elapses, relaunches `cli_command`
/// into the pane (clearing the input line with `C-u` first, as the launch path
/// does) and re-polls, up to the relaunch budget. An unrecognised CLI whose UI
/// matches no marker falls back to [`ReadinessOutcome::FellBack`] so the caller
/// injects anyway — never worse than the prior fixed-sleep launch.
///
/// A recognised first-run acceptance/trust dialog is answered by selecting
/// its affirmative option (see [`crate::agent_cli::DEFAULT_DIALOG_MARKERS`]);
/// see [`ReadinessOutcome::DialogStuck`] for what the caller must do when it
/// cannot be resolved.
///
/// The readiness markers and dialogs used are resolved for `cli_id` — the
/// CLI's *identity* (the `[clis.<name>]` key or a built-in / pass-through
/// name) — via [`CliProfile::resolve`] against `clis` (`cli-prompt-profiles`
/// capability): a CLI with a configured `[clis.<name>].prompt_profile`
/// override is gated on its own readiness markers rather than Claude's.
///
/// `cli_id` and `cli_command` are separate because an entry's
/// `[clis.<name>].command` may differ from its key
/// ([`crate::config::launch_command`]): the profile must be looked up under
/// the key, while the relaunch must type the command the pane can actually
/// run. Resolving the profile from the launch string would silently fall back
/// to Claude's markers for any variant whose command differs from its key.
#[must_use]
pub fn gate_pane_for_injection<S: std::hash::BuildHasher>(
    backend: &dyn TerminalBackend,
    session_name: &crate::domain::SessionName,
    pane_index: usize,
    cli_id: &str,
    cli_command: &str,
    clis: &HashMap<String, CustomCli, S>,
) -> ReadinessOutcome {
    gate_pane_reporting_relaunch(backend, session_name, pane_index, cli_id, cli_command, clis).0
}

/// [`gate_pane_for_injection`], also reporting whether the gate found the
/// CLI exited and relaunched `cli_command` into the bare shell.
///
/// Recovery hands a resumed pane the *fresh* command here, so a relaunch
/// means the resume failed and the pane now runs that fresh command.
#[must_use]
pub fn gate_pane_reporting_relaunch<S: std::hash::BuildHasher>(
    backend: &dyn TerminalBackend,
    session_name: &crate::domain::SessionName,
    pane_index: usize,
    cli_id: &str,
    cli_command: &str,
    clis: &HashMap<String, CustomCli, S>,
) -> (ReadinessOutcome, bool) {
    // Every read and keystroke goes through the terminal port, so this module
    // depends on no supervisor code and the gate runs on any backend.
    let surface = backend.surface_at(session_name, pane_index);
    let relaunched = std::cell::Cell::new(false);
    let outcome = gate_pane_with_dismiss(
        ReadinessBudget::default(),
        &PaneCli {
            cli_id,
            cli_command,
            clis,
        },
        || backend.capture_tail(&surface),
        |command| {
            relaunched.set(true);
            let _ = backend.relaunch_surface(&surface, command);
        },
        std::thread::sleep,
        |digit| {
            let _ = backend.answer_dialog(&surface, digit);
        },
        |key| {
            let _ = backend.send_key(&surface, key);
        },
    );
    (outcome, relaunched.get())
}

/// The identity-vs-command wiring behind [`gate_pane_for_injection`], with
/// the tmux I/O injected.
///
/// It owns the one decision that distinguishes the two strings: the prompt
/// profile is resolved from `cli_id`, and `relaunch` is handed `cli_command`.
/// Split out so a test can assert that wiring without a live pane — driving
/// [`gate_pane_generic`] directly cannot, because the caller would have to
/// pick the profile and the relaunch argument itself and would merely be
/// re-asserting its own fixture.
#[cfg(test)]
pub(crate) fn gate_pane_with<C, R, Sl, A, S>(
    budget: ReadinessBudget,
    cli: &PaneCli<'_, S>,
    capture: C,
    relaunch: R,
    sleep: Sl,
    answer: A,
) -> ReadinessOutcome
where
    C: FnMut() -> Option<String>,
    R: FnMut(&str),
    Sl: FnMut(Duration),
    A: FnMut(u8),
    S: std::hash::BuildHasher,
{
    gate_pane_with_dismiss(budget, cli, capture, relaunch, sleep, answer, |_| {})
}

/// [`gate_pane_with`] that also dismisses the resolved family's start-up
/// notices through `dismiss`.
pub(crate) fn gate_pane_with_dismiss<C, R, Sl, A, D, S>(
    budget: ReadinessBudget,
    cli: &PaneCli<'_, S>,
    capture: C,
    mut relaunch: R,
    sleep: Sl,
    answer: A,
    dismiss: D,
) -> ReadinessOutcome
where
    C: FnMut() -> Option<String>,
    R: FnMut(&str),
    Sl: FnMut(Duration),
    A: FnMut(u8),
    D: FnMut(Key),
    S: std::hash::BuildHasher,
{
    let resolved = CliProfile::resolve(cli.cli_id, cli.clis);
    gate_pane_startup(
        budget,
        &resolved.prompt_profile(),
        resolved.dialog_markers(),
        StartupData {
            notices: resolved.notice_markers(),
            blocking: resolved.blocking_markers(),
        },
        capture,
        || relaunch(cli.cli_command),
        sleep,
        answer,
        dismiss,
    )
}

/// Answers a recognised first-run acceptance/trust dialog by selecting option
/// `digit` (GP-03b): sends the digit key followed by `Enter`. Best-effort —
/// tmux errors are swallowed, matching [`relaunch_cli_into_pane`]'s posture; a
/// pane that fails to respond still surfaces as
/// [`ReadinessOutcome::DialogStuck`] once the launch budget elapses.
///
/// `target` is the pane's tmux target, as the terminal backend encodes it.
pub(crate) fn answer_dialog_in_pane(runner: &dyn CommandRunner, target: &str, digit: u8) {
    let key = digit.to_string();
    let _ = runner.run_inheriting_stdio("tmux", &["send-keys", "-t", target, &key, "Enter"]);
}

/// Relaunch `cli_command` into a pane that never reached readiness: clear the
/// input line with `C-u` (matching the launch path) then send the command and
/// `Enter`. Best-effort — tmux errors are swallowed so the fall-back injection
/// still proceeds.
///
/// Runs through the [`CommandRunner`] seam so the two-step send-keys argv is
/// assertable without a live pane. Both invocations inherit git-paw's stdio, as
/// the previous inline `Command::new("tmux")…status()` calls did, so a tmux
/// diagnostic still reaches the user's stderr even though the status is ignored.
///
/// `target` is the pane's tmux target, as the terminal backend encodes it.
pub(crate) fn relaunch_cli_into_pane(runner: &dyn CommandRunner, target: &str, cli_command: &str) {
    let _ = runner.run_inheriting_stdio("tmux", &["send-keys", "-t", target, "C-u"]);
    let _ = runner.run_inheriting_stdio("tmux", &["send-keys", "-t", target, cli_command, "Enter"]);
}
