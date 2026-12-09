//! The per-CLI live smoke behind `git paw doctor --live --cli <NAME>`
//! (`preflight-diagnostics`, design D9).
//!
//! [`probe_live_cli`] does the I/O: it reads the CLI's version within a
//! bounded time, launches it in a throwaway repository under
//! `.git-paw/tmp/` on a terminal instance of its own, at `manual` with no
//! boot block and no prompt (so no model turn runs), runs the launch gate,
//! reads its foreground process through the liveness rule, then interrupts
//! it and sends end-of-input and watches it exit. Whatever it created is
//! removed on every path. [`check_live_cli`] turns the plain-data result into
//! Live-smoke checks.
//!
//! The CLI keeps the user's environment: an isolated home would show every
//! CLI as logged out. It may therefore write its own state (history, trust
//! records), which `--help` and the doctor guide disclose.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::agent_cli::{
    CliProfile, LaunchSession, SupportRow, derive_tier, parse_cli_version, roster_entry,
};
use crate::config::{ApprovalLevel, CustomCli};
use crate::doctor::{CheckResult, GROUP_LIVE_SMOKE, id_slug};
use crate::domain::SessionName;
use crate::terminal::{SessionPlan, SurfaceSpec, TerminalBackend};
use crate::tmux::{ReadinessOutcome, gate_pane_for_injection, is_live_agent_process};

/// How long the version banner may take.
pub const VERSION_DEADLINE: Duration = Duration::from_secs(5);
/// How many interrupt + end-of-input rounds are sent before giving up.
pub const EXIT_ROUNDS: usize = 3;
/// How long to wait for the CLI to exit after each round.
pub const EXIT_WAIT: Duration = Duration::from_millis(700);

/// What the launch gate concluded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveGate {
    /// A readiness marker showed.
    Ready,
    /// The budget ran out without a readiness marker.
    FellBack,
    /// A start-up dialog could not be resolved.
    DialogStuck,
    /// A blocking dialog showed: the CLI says it cannot serve. Carries the
    /// recognised line.
    Blocked(String),
}

/// Everything one per-CLI live smoke observed, as plain data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveCliProbe {
    /// The CLI name as given on the command line.
    pub cli: String,
    /// Whether its executable was found.
    pub installed: bool,
    /// The installed version, when the banner named one.
    pub version: Option<String>,
    /// Whether the CLI is read with a profile of its own rather than the
    /// embedded default it borrows.
    pub own_profile: bool,
    /// Why the launch did not happen, when it did not.
    pub launch_error: Option<String>,
    /// The gate's outcome, when the CLI launched.
    pub gate: Option<LiveGate>,
    /// The foreground process while the CLI ran, when read.
    pub running_process: Option<String>,
    /// Whether interrupt and end-of-input made it exit; `None` when not tried.
    pub exited: Option<bool>,
}

impl LiveCliProbe {
    fn new(cli: &str) -> Self {
        Self {
            cli: cli.to_string(),
            installed: false,
            version: None,
            own_profile: false,
            launch_error: None,
            gate: None,
            running_process: None,
            exited: None,
        }
    }
}

/// Runs `exe args`, returning the version its banner names, or `None` when
/// it does not answer within `deadline`, fails to start, or names none. A
/// CLI still running at the deadline is killed.
#[must_use]
pub fn probe_version(exe: &Path, args: &[&str], deadline: Duration) -> Option<String> {
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut out);
    }
    if out.trim().is_empty()
        && let Some(mut stderr) = child.stderr.take()
    {
        let _ = stderr.read_to_string(&mut out);
    }
    parse_cli_version(&out)
}

/// Whether `cli` is read with a profile of its own: Claude's family (the
/// embedded default is Claude Code's), or any profile that differs from the
/// embedded default.
#[must_use]
pub fn has_own_profile(cli: &CliProfile) -> bool {
    cli.has_own_prompt_profile()
}

/// Removes the throwaway tree and closes the session on drop, so every
/// return path cleans up.
struct Cleanup<'a, B: TerminalBackend> {
    backend: &'a B,
    session: Option<SessionName>,
    dir: PathBuf,
}

impl<B: TerminalBackend> Drop for Cleanup<'_, B> {
    fn drop(&mut self) {
        if let Some(session) = &self.session {
            let _ = self.backend.close_session(session);
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// How the probe waits; tests pass a no-op.
pub type Sleeper<'a> = &'a dyn Fn(Duration);

/// Runs the live smoke for `name` on `backend`, with its throwaway tree
/// under `sandbox` (a directory inside `.git-paw/tmp/`, removed afterwards).
/// `version` reads the installed version given the executable and the row's
/// version arguments.
pub fn probe_live_cli<B: TerminalBackend, S: std::hash::BuildHasher>(
    backend: &B,
    name: &str,
    clis: &HashMap<String, CustomCli, S>,
    sandbox: &Path,
    version: &dyn Fn(&Path, &[&str]) -> Option<String>,
    sleep: Sleeper<'_>,
) -> LiveCliProbe {
    let mut probe = LiveCliProbe::new(name);
    let cli = CliProfile::resolve(name, clis);
    probe.own_profile = has_own_profile(&cli);
    let Some(exe) = cli.executable() else {
        return probe;
    };
    probe.installed = true;
    let version_args = roster_entry(name).map_or(SupportRow::UNAUDITED.version_args, |e| {
        e.support.version_args
    });
    probe.version = version(&exe, version_args);

    let slug = id_slug(name);
    let dir = sandbox.join(format!("live-cli-{slug}"));
    let mut cleanup = Cleanup {
        backend,
        session: None,
        dir: dir.clone(),
    };
    let repo = dir.join("repo");
    if let Err(e) = make_repo(&repo) {
        probe.launch_error = Some(format!("could not create the throwaway repository: {e}"));
        return probe;
    }
    let session = SessionName::from_recorded(format!("paw-live-cli-{slug}"));
    let command = cli.launch_command(&ApprovalLevel::Manual, LaunchSession::None);
    let mut surface = SurfaceSpec {
        label: name.to_string(),
        owner: repo.clone(),
        ..Default::default()
    };
    surface.launch_command.clone_from(&command);
    let plan = SessionPlan {
        name: session.clone(),
        mode: crate::session::SessionMode::Bare,
        dashboard: None,
        surfaces: vec![surface],
        root: repo,
        env: Vec::new(),
        mouse: false,
        show_labels: false,
        grid: crate::surface::GridSettings::default(),
    };
    if let Err(e) = backend.open_session(&plan) {
        probe.launch_error = Some(e.to_string());
        return probe;
    }
    cleanup.session = Some(session.clone());

    probe.gate = Some(
        match gate_pane_for_injection(backend, &session, 0, name, &command, clis) {
            ReadinessOutcome::Ready => LiveGate::Ready,
            ReadinessOutcome::FellBack => LiveGate::FellBack,
            ReadinessOutcome::DialogStuck => LiveGate::DialogStuck,
            ReadinessOutcome::Blocked(line) => LiveGate::Blocked(line),
        },
    );
    let surface = backend.surface_at(&session, 0);
    probe.running_process = backend.foreground_process(&surface);

    // Interrupt, then end-of-input, a bounded number of times. Sent as
    // control characters through the text path: no new key reaches the
    // terminal port for this.
    let mut exited = false;
    for _ in 0..EXIT_ROUNDS {
        let _ = backend.send_text(&surface, "\u{3}");
        let _ = backend.send_text(&surface, "\u{4}");
        sleep(EXIT_WAIT);
        // A surface that can no longer be read closed with its process.
        if backend
            .foreground_process(&surface)
            .is_none_or(|p| !is_live_agent_process(&p))
        {
            exited = true;
            break;
        }
    }
    probe.exited = Some(exited);
    drop(cleanup);
    probe
}

/// Creates an empty git repository with one commit at `repo`.
fn make_repo(repo: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(repo)?;
    let git = |args: &[&str]| {
        Command::new("git")
            .current_dir(repo)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    };
    git(&["init", "-q"])?;
    std::fs::write(repo.join("README.md"), "git-paw live smoke\n")?;
    git(&["add", "README.md"])?;
    git(&[
        "-c",
        "user.name=git-paw",
        "-c",
        "user.email=git-paw@localhost",
        "commit",
        "-q",
        "-m",
        "live smoke",
    ])?;
    Ok(())
}

/// The Live-smoke checks for one probe, ids `live-smoke.cli-<cli>-<step>`.
/// `row` is the CLI's support-matrix row, when it has one.
#[must_use]
// One arm per lifecycle check, in report order.
#[allow(clippy::too_many_lines)]
pub fn check_live_cli(probe: &LiveCliProbe, row: Option<&SupportRow>) -> Vec<CheckResult> {
    let cli = &probe.cli;
    let id = |step: &str| format!("live-smoke.cli-{}-{step}", id_slug(cli));
    let name = |step: &str| format!("{cli} {step}");
    let mut checks = Vec::new();
    if !probe.installed {
        checks.push(
            CheckResult::fail(
                GROUP_LIVE_SMOKE,
                name("detection"),
                format!("`{cli}` is not installed: no executable found on PATH"),
                format!(
                    "install `{cli}`, or name it in a `[clis.{cli}]` entry with its `command`, \
                     then re-run `git paw doctor --live --cli {cli}`"
                ),
            )
            .with_id(id("detection")),
        );
        return checks;
    }
    let verified = match row.and_then(|r| r.verified_version.map(|v| (v, r))) {
        Some((v, r)) => format!(
            "matrix verified {v}{}",
            derive_tier(r).map_or(String::new(), |t| format!(", {t}"))
        ),
        None => "not yet verified in the support matrix".to_string(),
    };
    checks.push(
        match &probe.version {
            Some(v) => CheckResult::ok(
                GROUP_LIVE_SMOKE,
                name("detection"),
                format!("installed {v}; {verified}"),
            ),
            None => CheckResult::warn(
                GROUP_LIVE_SMOKE,
                name("detection"),
                format!("installed, but its version banner named no version; {verified}"),
                format!("run `{cli} --version` by hand to see what it prints"),
            ),
        }
        .with_id(id("detection")),
    );

    if let Some(err) = &probe.launch_error {
        checks.push(
            CheckResult::fail(
                GROUP_LIVE_SMOKE,
                name("launch"),
                format!("did not start: {err}"),
                "check the Environment group above (tmux) and that the CLI runs by hand",
            )
            .with_id(id("launch")),
        );
        return checks;
    }
    checks.push(
        CheckResult::ok(
            GROUP_LIVE_SMOKE,
            name("launch"),
            "started at manual in a throwaway repository, with no boot block or prompt",
        )
        .with_id(id("launch")),
    );

    checks.push(
        match (probe.gate.clone(), probe.own_profile) {
            (Some(LiveGate::Ready), _) => {
                CheckResult::ok(GROUP_LIVE_SMOKE, name("readiness"), "reached readiness")
            }
            (Some(LiveGate::Blocked(line)), _) => CheckResult::fail(
                GROUP_LIVE_SMOKE,
                name("readiness"),
                format!("the CLI reports it is unavailable: \"{line}\""),
                format!("resolve what `{cli}` reports (a usage limit or login), then re-run"),
            ),
            (Some(LiveGate::DialogStuck), _) => CheckResult::fail(
                GROUP_LIVE_SMOKE,
                name("readiness"),
                "a start-up dialog could not be resolved; a real launch would fail",
                format!("start `{cli}` by hand once, answer its dialog, then re-run"),
            ),
            (_, true) => CheckResult::warn(
                GROUP_LIVE_SMOKE,
                name("readiness"),
                "did not reach readiness under its own profile; this version's screen may \
                 have changed",
                "capture its idle screen with `git paw __capture-fixture` and compare it with \
                 the profile's readiness markers",
            ),
            (_, false) => CheckResult::ok(
                GROUP_LIVE_SMOKE,
                name("readiness"),
                "readiness not verified: this CLI has no prompt profile of its own",
            ),
        }
        .with_id(id("readiness")),
    );

    checks.push(
        match &probe.running_process {
            Some(p) if is_live_agent_process(p) => CheckResult::ok(
                GROUP_LIVE_SMOKE,
                name("liveness"),
                format!("read as alive while running (foreground process `{p}`)"),
            ),
            Some(p) => CheckResult::fail(
                GROUP_LIVE_SMOKE,
                name("liveness"),
                format!(
                    "read as not alive while running (foreground process `{p}` is a shell), \
                     so `git paw purge --stale` would treat a live session as stale"
                ),
                format!("launch `{cli}` directly, not through a shell wrapper"),
            ),
            None => CheckResult::warn(
                GROUP_LIVE_SMOKE,
                name("liveness"),
                "its foreground process could not be read",
                "re-run; if it persists, check the terminal multiplexer",
            ),
        }
        .with_id(id("liveness")),
    );

    checks.push(
        match probe.exited {
            Some(true) => CheckResult::ok(
                GROUP_LIVE_SMOKE,
                name("exit"),
                "exited on interrupt and end-of-input, and read as not alive",
            ),
            _ => CheckResult::warn(
                GROUP_LIVE_SMOKE,
                name("exit"),
                "did not exit on interrupt or end-of-input; it ended only when its surface \
                 was killed",
                format!("check how `{cli}` is meant to be quit"),
            ),
        }
        .with_id(id("exit")),
    );
    checks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::CheckStatus;
    use crate::terminal::SurfaceId;
    use crate::terminal::fake::FakeBackend;

    fn installed(cli: &str) -> LiveCliProbe {
        LiveCliProbe {
            installed: true,
            version: Some("1.5.0".to_string()),
            gate: Some(LiveGate::Ready),
            running_process: Some("node".to_string()),
            exited: Some(true),
            ..LiveCliProbe::new(cli)
        }
    }

    fn status(checks: &[CheckResult], suffix: &str) -> CheckStatus {
        checks
            .iter()
            .find(|c| c.id.ends_with(suffix))
            .unwrap_or_else(|| panic!("no {suffix} in {checks:?}"))
            .status
    }

    #[test]
    fn check_table() {
        // Missing CLI: one ✗ with a remedy.
        let c = check_live_cli(&LiveCliProbe::new("ghost"), None);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].id, "live-smoke.cli-ghost-detection");
        assert_eq!(c[0].status, CheckStatus::Fail);
        assert!(c[0].remedy.is_some());

        // Ready and exits: every check ✓, version named.
        let c = check_live_cli(&installed("stub"), None);
        assert!(c.iter().all(|c| c.status == CheckStatus::Ok), "{c:?}");
        assert!(c[0].detail.contains("1.5.0"));

        // Unresolved dialog: readiness ✗.
        let p = LiveCliProbe {
            gate: Some(LiveGate::DialogStuck),
            ..installed("stub")
        };
        assert_eq!(
            status(&check_live_cli(&p, None), "-readiness"),
            CheckStatus::Fail
        );

        // Generic family that never matched: informational ✓.
        let p = LiveCliProbe {
            gate: Some(LiveGate::FellBack),
            own_profile: false,
            ..installed("stub")
        };
        let c = check_live_cli(&p, None);
        assert_eq!(status(&c, "-readiness"), CheckStatus::Ok);
        assert!(
            c.iter()
                .any(|c| c.detail.contains("readiness not verified"))
        );

        // Own profile that never matched: ⚠ drift.
        let p = LiveCliProbe {
            gate: Some(LiveGate::FellBack),
            own_profile: true,
            ..installed("stub")
        };
        assert_eq!(
            status(&check_live_cli(&p, None), "-readiness"),
            CheckStatus::Warn
        );

        // A running CLI read as a shell: liveness ✗.
        let p = LiveCliProbe {
            running_process: Some("zsh".to_string()),
            ..installed("stub")
        };
        assert_eq!(
            status(&check_live_cli(&p, None), "-liveness"),
            CheckStatus::Fail
        );

        // Exit not observed: ⚠.
        let p = LiveCliProbe {
            exited: Some(false),
            ..installed("stub")
        };
        assert_eq!(
            status(&check_live_cli(&p, None), "-exit"),
            CheckStatus::Warn
        );

        // A launch that failed: ✗ and nothing after it.
        let p = LiveCliProbe {
            launch_error: Some("no server".to_string()),
            ..installed("stub")
        };
        let c = check_live_cli(&p, None);
        assert_eq!(status(&c, "-launch"), CheckStatus::Fail);
        assert_eq!(c.len(), 2);
    }

    /// A stub CLI (an executable script) resolved through a `[clis]` entry.
    fn stub(dir: &Path, readiness: Option<&str>) -> HashMap<String, CustomCli> {
        use std::os::unix::fs::PermissionsExt;
        let exe = dir.join("stub-cli");
        std::fs::write(&exe, "#!/bin/sh\necho 'stub 1.5.0'\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let entry = CustomCli {
            command: exe.display().to_string(),
            prompt_profile: readiness.map(|m| crate::config::CliPromptProfileOverride {
                readiness_markers: Some(vec![m.to_string()]),
                ..Default::default()
            }),
            ..Default::default()
        };
        HashMap::from([("stub".to_string(), entry)])
    }

    fn surface() -> SurfaceId {
        let backend = FakeBackend::new();
        backend.add_surface("paw-live-cli-stub", 0, None)
    }

    fn run(
        backend: &FakeBackend,
        clis: &HashMap<String, CustomCli>,
        sandbox: &Path,
    ) -> LiveCliProbe {
        probe_live_cli(
            backend,
            "stub",
            clis,
            sandbox,
            &|exe, args| probe_version(exe, args, VERSION_DEADLINE),
            &|_| {},
        )
    }

    /// Spec scenario "A CLI that reaches readiness passes", over the fake
    /// backend: ✓ throughout, and the session and directory are gone.
    #[test]
    fn a_cli_that_reaches_readiness_passes() {
        let tmp = tempfile::tempdir().unwrap();
        let clis = stub(tmp.path(), Some("STUB READY"));
        let backend = FakeBackend::new();
        let s = surface();
        backend.script_screens(&s, &[Some("STUB READY >")]);
        backend.script_foreground_readings(&s, &[Some("stub-cli"), Some("zsh")]);
        let sandbox = tmp.path().join(".git-paw/tmp");
        let probe = run(&backend, &clis, &sandbox);
        assert_eq!(probe.version.as_deref(), Some("1.5.0"));
        let checks = check_live_cli(&probe, None);
        assert!(
            checks.iter().all(|c| c.status == CheckStatus::Ok),
            "{checks:?}"
        );
        assert!(
            !sandbox.join("live-cli-stub").exists(),
            "throwaway tree removed"
        );
        assert!(
            backend
                .operations()
                .iter()
                .any(|op| matches!(op, crate::terminal::fake::Operation::CloseSession(s) if s == "paw-live-cli-stub")),
            "session closed"
        );
    }

    /// Spec scenario "A named CLI that is not installed fails".
    #[test]
    fn a_named_cli_that_is_not_installed_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new();
        let probe = probe_live_cli(
            &backend,
            "definitely-not-installed-cli",
            &HashMap::new(),
            tmp.path(),
            &|_, _| None,
            &|_| {},
        );
        assert!(!probe.installed);
        assert!(backend.operations().is_empty(), "nothing launched");
        assert_eq!(check_live_cli(&probe, None)[0].status, CheckStatus::Fail);
    }

    /// Spec scenario "An unresolvable start-up dialog fails".
    #[test]
    fn an_unresolvable_dialog_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let clis = stub(tmp.path(), Some("STUB READY"));
        let backend = FakeBackend::new();
        let s = surface();
        backend.script_screens(
            &s,
            &[Some("Do you trust the files in this folder?\n(no options)")],
        );
        let probe = run(&backend, &clis, tmp.path());
        assert_eq!(probe.gate, Some(LiveGate::DialogStuck));
        assert_eq!(
            status(&check_live_cli(&probe, None), "-readiness"),
            CheckStatus::Fail
        );
    }

    /// Spec scenario "A CLI without its own profile is informational".
    #[test]
    fn a_cli_without_its_own_profile_is_informational() {
        let tmp = tempfile::tempdir().unwrap();
        let clis = stub(tmp.path(), None);
        assert!(!has_own_profile(&CliProfile::resolve("stub", &clis)));
        let probe = LiveCliProbe {
            gate: Some(LiveGate::FellBack),
            ..installed("stub")
        };
        let c = check_live_cli(&probe, None);
        assert_eq!(status(&c, "-readiness"), CheckStatus::Ok);
    }

    #[test]
    fn the_version_probe_is_bounded() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("slow");
        std::fs::write(&exe, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let started = Instant::now();
        assert_eq!(probe_version(&exe, &[], Duration::from_millis(300)), None);
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
