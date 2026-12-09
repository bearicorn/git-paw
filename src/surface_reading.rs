//! One pure observation of an agent's screen (`cli-support-matrix`, design
//! D6).
//!
//! [`read_surface`] runs every existing screen detector over one capture and
//! returns what each one decided, as a [`SurfaceReading`]. It adds no
//! detection of its own: conformance fixtures replay through it, and
//! `git paw __capture-fixture` pre-fills a case's expectations from it, so the
//! two always read a screen the way the launch gate and the drive loop do.

use crate::agent_cli::{BlockingMarker, CliFamily, DialogMarker, ModeMarkers, NoticeMarker};
use crate::commands::launch::{LaunchMode, classify_launch_mode};
use crate::config::CompiledPromptProfile;
use crate::supervisor::approval_gate::live_prompt_in_tail;
use crate::supervisor::drive::{
    cli_unavailable_line, dedup_shape, pane_has_buffered_input, pane_is_mid_response,
};
use crate::supervisor::permission_prompt::{has_approval_marker, is_option_line, option_text};
use crate::terminal::Key;
use crate::tmux::{PaneReadiness, classify_pane_startup};

/// How option `1` of an on-screen prompt reads to `sweep.sh approve`'s guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionOne {
    /// Option `1` answers once; the guard would press it.
    Once,
    /// Option `1` is a durable grant; the guard refuses it.
    Durable,
    /// No option `1` on screen.
    Missing,
}

impl OptionOne {
    /// The reading's word, as a fixture's `expect` states it.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Durable => "durable",
            Self::Missing => "missing",
        }
    }
}

/// A start-up dialog the screen shows, as the launch gate would treat it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogReading {
    /// An acceptance or trust dialog the gate answers with this option
    /// digit, or `None` when the digit cannot be read (the launch fails).
    Answer(Option<u8>),
    /// A start-up notice the gate dismisses once with this key.
    Notice(Key),
    /// A blocking dialog the gate never answers.
    Blocking,
}

impl DialogReading {
    /// The reading as a fixture's `expect` states it: `answer-<digit>`,
    /// `answer-unknown`, `dismiss-<key>` or `blocking`.
    #[must_use]
    pub fn word(self) -> String {
        match self {
            Self::Answer(Some(d)) => format!("answer-{d}"),
            Self::Answer(None) => "answer-unknown".to_string(),
            Self::Notice(key) => format!("dismiss-{}", key_word(key)),
            Self::Blocking => "blocking".to_string(),
        }
    }
}

/// A key's name in a fixture reading.
fn key_word(key: Key) -> &'static str {
    match key {
        Key::Enter => "enter",
        Key::ClearLine => "clear-line",
        Key::Escape => "escape",
    }
}

/// What every screen detector decides about one capture.
// Each bool is an independent detector's yes/no, not a state to fold.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceReading {
    /// The launch gate's classification.
    pub readiness: PaneReadiness,
    /// The start-up dialog showing, if any.
    pub dialog: Option<DialogReading>,
    /// Whether an approval marker is on screen.
    pub approval_marker: bool,
    /// Whether a permission prompt is live at the tail.
    pub live_prompt: bool,
    /// The command or file target the prompt escalates, or `None`.
    pub escalation: Option<String>,
    /// How option `1` reads to the approve guard.
    pub option_one: OptionOne,
    /// The permission mode the status line names, or `None` when the family
    /// declares no mode phrases or the screen shows none.
    pub mode: Option<&'static str>,
    /// Whether the CLI is mid-response.
    pub mid_response: bool,
    /// Whether an idle input box holds unsubmitted text.
    pub buffered_input: bool,
    /// The pane-marker stuck shape `sweep.sh stuck-eval` would read:
    /// `stream-timeout`, `paste-buffer` or `permission`.
    pub stuck: Option<&'static str>,
    /// The line saying the CLI stopped serving, or `None`.
    pub cli_unavailable: Option<String>,
}

/// Every key a fixture's `expect` may name, in reading order.
pub const READING_KEYS: &[&str] = &[
    "readiness",
    "dialog",
    "approval_marker",
    "live_prompt",
    "escalation",
    "option_one",
    "mode",
    "mid_response",
    "buffered_input",
    "stuck",
    "cli_unavailable",
];

impl SurfaceReading {
    /// The reading under `key` as a fixture's `expect` states it; an absent
    /// reading is `"none"`. `None` for a key not in [`READING_KEYS`].
    #[must_use]
    pub fn value(&self, key: &str) -> Option<String> {
        let opt = |v: Option<String>| v.unwrap_or_else(|| "none".to_string());
        Some(match key {
            "readiness" => readiness_word(self.readiness).to_string(),
            "dialog" => opt(self.dialog.map(DialogReading::word)),
            "approval_marker" => self.approval_marker.to_string(),
            "live_prompt" => self.live_prompt.to_string(),
            "escalation" => opt(self.escalation.clone()),
            "option_one" => self.option_one.word().to_string(),
            "mode" => opt(self.mode.map(str::to_string)),
            "mid_response" => self.mid_response.to_string(),
            "buffered_input" => self.buffered_input.to_string(),
            "stuck" => opt(self.stuck.map(str::to_string)),
            "cli_unavailable" => opt(self.cli_unavailable.clone()),
            _ => return None,
        })
    }
}

/// The launch gate's classification as a fixture names it.
#[must_use]
pub fn readiness_word(readiness: PaneReadiness) -> &'static str {
    match readiness {
        PaneReadiness::Ready => "ready",
        PaneReadiness::BareShell => "bare-shell",
        PaneReadiness::Dialog(_) => "dialog",
        PaneReadiness::Notice(_) => "notice",
        PaneReadiness::Blocking => "blocking",
        PaneReadiness::Indeterminate => "indeterminate",
    }
}

/// Reads `tail`, a capture of a pane running a CLI of `family`, with
/// `profile`, that CLI's resolved prompt-shape profile. Dialogs and mode
/// phrases are the family's compiled data.
#[must_use]
pub fn read_surface(
    tail: &str,
    profile: &CompiledPromptProfile,
    family: CliFamily,
) -> SurfaceReading {
    let provider = family.provider();
    read_surface_with(
        tail,
        profile,
        &StartupScreens {
            dialogs: provider.dialog_markers(),
            notices: provider.notice_markers(),
            blocking: provider.blocking_markers(),
        },
        provider.mode_markers(),
    )
}

/// A family's compiled start-up dialogs, notices and blocking dialogs.
#[derive(Debug, Clone, Copy, Default)]
pub struct StartupScreens<'a> {
    /// Acceptance and trust dialogs the gate answers.
    pub dialogs: &'a [DialogMarker],
    /// Notices the gate dismisses.
    pub notices: &'a [NoticeMarker],
    /// Dialogs the gate never answers.
    pub blocking: &'a [BlockingMarker],
}

/// [`read_surface`] with explicit dialogs and mode phrases.
#[must_use]
pub fn read_surface_with(
    tail: &str,
    profile: &CompiledPromptProfile,
    startup: &StartupScreens<'_>,
    mode_markers: Option<&ModeMarkers>,
) -> SurfaceReading {
    let escalation = Some(dedup_shape(tail, profile)).filter(|s| !s.is_empty());
    SurfaceReading {
        readiness: classify_pane_startup(
            tail,
            profile,
            startup.dialogs,
            startup.notices,
            startup.blocking,
        ),
        dialog: dialog_reading(tail, profile, startup),
        approval_marker: has_approval_marker(tail, profile),
        live_prompt: live_prompt_in_tail(tail, profile),
        escalation,
        option_one: option_one(tail, profile),
        mode: mode_markers.and_then(|m| match classify_launch_mode(tail, m) {
            LaunchMode::Auto => Some("auto"),
            LaunchMode::Other(mode) => Some(mode),
            LaunchMode::Unknown => None,
        }),
        mid_response: pane_is_mid_response(tail, profile),
        buffered_input: pane_has_buffered_input(tail, profile),
        stuck: stuck_shape(tail, profile),
        cli_unavailable: cli_unavailable_line(tail, &profile.cli_unavailable_markers)
            .map(|m| m.line),
    }
}

/// The dialog the gate would recognise, whether or not readiness markers are
/// also visible. Reuses the gate's own classifier on a profile-free reading,
/// so the option digit is chosen exactly as the gate chooses it.
fn dialog_reading(
    tail: &str,
    profile: &CompiledPromptProfile,
    startup: &StartupScreens<'_>,
) -> Option<DialogReading> {
    let mut no_readiness = (**profile).clone();
    no_readiness.readiness_markers.clear();
    match classify_pane_startup(
        tail,
        &no_readiness,
        startup.dialogs,
        startup.notices,
        startup.blocking,
    ) {
        PaneReadiness::Dialog(digit) => Some(DialogReading::Answer(digit)),
        PaneReadiness::Notice(key) => Some(DialogReading::Notice(key)),
        PaneReadiness::Blocking => Some(DialogReading::Blocking),
        _ => None,
    }
}

/// How `sweep.sh approve`'s guard reads option `1`: the LAST option-one line
/// on screen, durable when it carries the profile's broad-grant marker (either
/// apostrophe form) or the guard's compiled `ask again` fallback.
#[must_use]
pub fn option_one(tail: &str, profile: &CompiledPromptProfile) -> OptionOne {
    let Some(line) = tail.lines().rev().find(|line| {
        let text = option_text(line, profile);
        is_option_line(text, profile)
            && text.starts_with('1')
            && !text[1..].starts_with(|c: char| c.is_ascii_digit())
    }) else {
        return OptionOne::Missing;
    };
    let lower = line.to_lowercase().replace('\u{2019}', "'");
    let marker = profile
        .broad_grant_marker
        .to_lowercase()
        .replace('\u{2019}', "'");
    if (!marker.is_empty() && lower.contains(&marker)) || lower.contains("ask again") {
        OptionOne::Durable
    } else {
        OptionOne::Once
    }
}

/// The pane-marker stuck shape, in `sweep.sh stuck-eval`'s order: a stream
/// error marker, then a paste-buffer placeholder, then an approval marker.
fn stuck_shape(tail: &str, profile: &CompiledPromptProfile) -> Option<&'static str> {
    if profile
        .stream_error_markers
        .iter()
        .any(|m| !m.trim().is_empty() && tail.contains(m.as_str()))
    {
        Some("stream-timeout")
    } else if profile.paste_buffer_regex().is_match(tail) {
        Some("paste-buffer")
    } else if has_approval_marker_ci(tail, profile) {
        Some("permission")
    } else {
        None
    }
}

/// Approval markers matched case-insensitively, as the stuck evaluator does.
fn has_approval_marker_ci(tail: &str, profile: &CompiledPromptProfile) -> bool {
    let lower = tail.to_lowercase();
    profile
        .approval_markers
        .iter()
        .any(|m| !m.trim().is_empty() && lower.contains(&m.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_compiled_prompt_profile;
    use crate::tmux::classify_pane_readiness;

    fn read(tail: &str) -> SurfaceReading {
        read_surface(tail, default_compiled_prompt_profile(), CliFamily::Claude)
    }

    const TWO_OPTION: &str =
        "Bash command\n  git status\nDo you want to proceed?\n❯ 1. Yes\n  2. No\n  Esc to cancel";
    const THREE_OPTION: &str = "Bash command\n  git status\nDo you want to proceed?\n❯ 1. Yes\n  2. Yes, and don't ask again for git status in this project\n  3. No, and tell Claude what to do differently (esc)\n  Esc to cancel";
    const DURABLE_ONE: &str = "Bash command\n  git status\nDo you want to proceed?\n❯ 1. Yes, and don't ask again for git status in this project\n  2. No, and tell Claude what to do differently (esc)\n  Esc to cancel";
    const CLEARED: &str = "$ git status\nnothing to commit, working tree clean\n$ ";

    /// Each reading equals the detector it is composed from, on the
    /// literals those detectors' own tests use.
    #[test]
    fn readings_agree_with_each_detector() {
        let profile = default_compiled_prompt_profile();
        let dialogs = CliFamily::Claude.provider().dialog_markers();
        let tails = [
            TWO_OPTION,
            THREE_OPTION,
            DURABLE_ONE,
            CLEARED,
            "╭───╮\n│ > \n╰───╯\n  ? for shortcuts",
            "Welcome to Claude Code\n✻ Thinking… (esc to interrupt)",
            "Do you trust the files in this folder?\n❯ 1. Yes, proceed\n  2. No, exit",
            "You've hit your session limit · resets 3pm",
            "  ⏺ Bash(cargo test)\n  ⎿ stream error: connection reset",
            "────────\n> [Pasted text #1 +12 lines]\n────────",
            "  ⏵⏵ auto mode on (shift+tab to cycle)",
            "  ⏸ plan mode on (shift+tab to cycle)",
            "",
        ];
        for tail in tails {
            let r = read(tail);
            assert_eq!(
                r.readiness,
                classify_pane_readiness(tail, profile, dialogs),
                "{tail:?}"
            );
            assert_eq!(
                r.approval_marker,
                has_approval_marker(tail, profile),
                "{tail:?}"
            );
            assert_eq!(
                r.live_prompt,
                live_prompt_in_tail(tail, profile),
                "{tail:?}"
            );
            assert_eq!(
                r.escalation.clone().unwrap_or_default(),
                dedup_shape(tail, profile),
                "{tail:?}"
            );
            assert_eq!(
                r.mid_response,
                pane_is_mid_response(tail, profile),
                "{tail:?}"
            );
            assert_eq!(
                r.buffered_input,
                pane_has_buffered_input(tail, profile),
                "{tail:?}"
            );
            assert_eq!(
                r.cli_unavailable,
                cli_unavailable_line(tail, &profile.cli_unavailable_markers).map(|m| m.line),
                "{tail:?}"
            );
        }
    }

    #[test]
    fn specific_readings_of_known_screens() {
        let r = read(TWO_OPTION);
        assert!(r.live_prompt);
        assert_eq!(r.escalation.as_deref(), Some("git status"));
        assert_eq!(r.stuck, Some("permission"));

        let r = read("Do you trust the files in this folder?\n❯ 1. Yes, proceed\n  2. No, exit");
        assert_eq!(r.dialog, Some(DialogReading::Answer(Some(1))));
        assert_eq!(r.value("dialog").as_deref(), Some("answer-1"));

        let r = read("You've hit your session limit · resets 3pm");
        assert_eq!(
            r.cli_unavailable.as_deref(),
            Some("You've hit your session limit · resets 3pm")
        );

        assert_eq!(read("  ⏵⏵ auto mode on").mode, Some("auto"));
        assert_eq!(read("  ⏸ plan mode on").mode, Some("plan"));
        assert_eq!(read("nothing").mode, None);
        assert_eq!(
            read("  ⎿ stream error: connection reset").stuck,
            Some("stream-timeout")
        );
        assert_eq!(
            read("> [Pasted text #1 +12 lines]").stuck,
            Some("paste-buffer")
        );
        assert_eq!(read(CLEARED).value("escalation").as_deref(), Some("none"));
    }

    /// Option-1 readings match `tests/sweep_sh_approve_options.rs`: the guard
    /// presses on the two- and three-option prompts, refuses a durable option
    /// 1, and finds nothing on a cleared screen.
    #[test]
    fn option_one_matches_the_approve_guard_tests() {
        assert_eq!(read(TWO_OPTION).option_one, OptionOne::Once);
        assert_eq!(read(THREE_OPTION).option_one, OptionOne::Once);
        assert_eq!(read(DURABLE_ONE).option_one, OptionOne::Durable);
        assert_eq!(read(CLEARED).option_one, OptionOne::Missing);
        let curly = DURABLE_ONE.replace("don't", "don\u{2019}t");
        assert_eq!(read(&curly).option_one, OptionOne::Durable);
    }

    #[test]
    fn every_reading_key_has_a_value() {
        let r = read("");
        for key in READING_KEYS {
            assert!(r.value(key).is_some(), "{key}");
        }
        assert_eq!(r.value("unknown"), None);
    }
}
