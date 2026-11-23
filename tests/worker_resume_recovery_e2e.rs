//! End-to-end tests for recovering workers (`session-state`: "Recovery
//! decides from the CLI's answer, then the marker" and the requirements after
//! it).
//!
//! Each test drives the real binary against a real repository and an
//! isolated tmux socket, with `HOME` pointed at a temp dir and the XDG
//! variables cleared, so the session store is the test's own. The agent CLI
//! is a stand-in script with `session_id_args` and `resume_args`: it logs its
//! arguments, exits on `--resume` with an id it does not know (as Claude Code
//! does with "No conversation found"), shows a readiness marker otherwise, and
//! records every line typed into it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::time::Duration;

use assert_cmd::Command;
use serial_test::serial;
use tempfile::TempDir;

mod helpers;
use helpers::*;

/// The bundled resume message's opening, a stable anchor.
const RESUME_ANCHOR: &str = "git-paw restarted this session";

/// Long enough for a resume the stand-in refuses to exit to a shell prompt
/// before the gate's attempt times out.
const READINESS_MS: &str = "3000";

fn tmux_available() -> bool {
    which::which("tmux").is_ok()
}

fn git(dir: &Path, args: &[&str]) {
    let out = StdCommand::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

fn sessions_dir_for(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/sessions")
    } else {
        home.join(".local/share/git-paw/sessions")
    }
}

const AGENT_SCRIPT: &str = r#"#!/bin/sh
name=$(basename "$PWD")
printf '%s\n' "$*" >> "$HOME/launches-$name"
case " $* " in
  *" --resume "*)
    id=$(printf '%s\n' "$*" | sed 's/.*--resume \([^ ]*\).*/\1/')
    if ! grep -qx "$id" "$HOME/known-ids" 2>/dev/null; then
      echo "No conversation found with session ID: $id"
      exit 1
    fi
    ;;
esac
if [ -e "$HOME/dialog-$name" ]; then
  echo "Bypass Permissions mode"
else
  echo "? for shortcuts"
fi
# Not a shell, so a liveness probe sees a running agent CLI.
exec awk -v f="$HOME/input-$name" '{ print >> f; fflush(f) }'
"#;

/// One worker in a seeded session.
struct Agent<'a> {
    branch: &'a str,
    worktree: &'a Path,
    id: Option<&'a str>,
    started: Option<bool>,
    held_prompt: Option<&'a str>,
}

/// The repository, its isolated `HOME` and tmux socket, and the stand-in
/// agent CLI registered as `agent`.
struct Fixture {
    repo: TestRepo,
    home: TempDir,
    tmux: TmuxTestEnv,
}

impl Fixture {
    fn new(extra_config: &str) -> Self {
        let repo = setup_test_repo();
        let home = TempDir::new().expect("home tempdir");
        let script = home.path().join("agent.sh");
        fs::write(&script, AGENT_SCRIPT).expect("write agent script");
        let mut perms = fs::metadata(&script).expect("stat script").permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        fs::set_permissions(&script, perms).expect("chmod script");

        let paw_dir = repo.path().join(".git-paw");
        fs::create_dir_all(&paw_dir).expect("create .git-paw");
        fs::write(
            paw_dir.join("config.toml"),
            format!(
                "default_cli = \"agent\"\n\n[broker]\nenabled = false\n\n{extra_config}\n\
                 [clis.agent]\ncommand = \"{}\"\n\
                 session_id_args = \"--session-id {{{{SESSION_ID}}}}\"\n\
                 resume_args = \"--resume {{{{SESSION_ID}}}}\"\n",
                script.display()
            ),
        )
        .expect("write config");
        Self {
            repo,
            home,
            tmux: tmux_test_env(),
        }
    }

    fn repo(&self) -> &Path {
        self.repo.path()
    }

    fn worktree(&self, branch: &str) -> PathBuf {
        let repo = self.repo();
        let path = repo
            .parent()
            .expect("repo has a parent")
            .join(branch.replace('/', "-"));
        git(
            repo,
            &["worktree", "add", "-b", branch, path.to_str().unwrap()],
        );
        canonical(&path)
    }

    /// Marks `ids` as conversations the stand-in CLI can resume.
    fn know(&self, ids: &[&str]) {
        fs::write(self.home.path().join("known-ids"), ids.join("\n") + "\n")
            .expect("write known ids");
    }

    /// Makes the stand-in CLI in `worktree` show a dialog the gate cannot
    /// answer.
    fn dialog_in(&self, worktree: &Path) {
        fs::write(
            self.home.path().join(format!("dialog-{}", name(worktree))),
            "",
        )
        .expect("write dialog flag");
    }

    fn seed_session(&self, status: &str, agents: &[Agent<'_>]) {
        self.seed_session_in_mode(status, "bare", agents);
    }

    fn seed_session_in_mode(&self, status: &str, mode: &str, agents: &[Agent<'_>]) {
        let worktrees: Vec<serde_json::Value> = agents
            .iter()
            .map(|a| {
                let mut entry = serde_json::json!({
                    "branch": a.branch,
                    "worktree_path": a.worktree.to_string_lossy(),
                    "cli": "agent",
                    "branch_created": true,
                });
                if let Some(id) = a.id {
                    entry["cli_session_id"] = serde_json::json!(id);
                }
                if let Some(started) = a.started {
                    entry["conversation_started"] = serde_json::json!(started);
                }
                if let Some(prompt) = a.held_prompt {
                    entry["pending_boot_prompt"] = serde_json::json!(prompt);
                }
                entry
            })
            .collect();
        let session = serde_json::json!({
            "session_name": "paw-repo",
            "repo_path": canonical(self.repo()).to_string_lossy(),
            "project_name": "repo",
            "created_at": "2026-01-01T00:00:00Z",
            "status": status,
            "mode": mode,
            "worktrees": worktrees,
        });
        let dir = sessions_dir_for(self.home.path());
        fs::create_dir_all(&dir).expect("create sessions dir");
        fs::write(
            dir.join("paw-repo.json"),
            serde_json::to_string_pretty(&session).expect("serialize session"),
        )
        .expect("write session");
    }

    /// The saved entry for `branch`.
    fn saved_entry(&self, branch: &str) -> serde_json::Value {
        let raw = fs::read_to_string(sessions_dir_for(self.home.path()).join("paw-repo.json"))
            .expect("read session");
        let session: serde_json::Value = serde_json::from_str(&raw).expect("parse session");
        session["worktrees"]
            .as_array()
            .expect("worktrees")
            .iter()
            .find(|w| w["branch"] == branch)
            .cloned()
            .unwrap_or_else(|| panic!("no entry for {branch}: {raw}"))
    }

    /// Runs `git paw <args>` non-interactively, asserting it succeeded, and
    /// returns its stderr.
    fn run(&self, args: &[&str]) -> String {
        let mut cmd = Command::cargo_bin("git-paw").expect("binary exists");
        self.tmux.apply_assert(&mut cmd);
        let out = cmd
            .current_dir(self.repo())
            .env("HOME", self.home.path())
            .env("SHELL", "/bin/sh")
            .env("GIT_PAW_READINESS_TIMEOUT_MS", READINESS_MS)
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .args(args)
            .timeout(Duration::from_secs(90))
            .output()
            .expect("run git paw");
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(
            out.status.success(),
            "git paw {} failed\nstdout:\n{}\nstderr:\n{stderr}",
            args.join(" "),
            String::from_utf8_lossy(&out.stdout)
        );
        stderr
    }

    /// The arguments each launch of the stand-in in `worktree` received.
    fn launches(&self, worktree: &Path) -> Vec<String> {
        read_lines(
            &self
                .home
                .path()
                .join(format!("launches-{}", name(worktree))),
        )
    }

    /// Every line typed into the stand-in in `worktree`.
    fn input(&self, worktree: &Path) -> String {
        fs::read_to_string(self.home.path().join(format!("input-{}", name(worktree))))
            .unwrap_or_default()
    }

    /// Waits until the stand-in in `worktree` received input containing
    /// `needle`, and returns all of it.
    fn wait_for_input(&self, worktree: &Path, needle: &str) -> String {
        let reached = wait_until(Duration::from_secs(10), || {
            self.input(worktree).contains(needle)
        });
        let input = self.input(worktree);
        assert!(
            reached,
            "{needle:?} never typed into {}; got:\n{input}",
            worktree.display()
        );
        input
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let mut kill = StdCommand::new("tmux");
        self.tmux.apply(&mut kill);
        let _ = kill.arg("kill-server").output();
    }
}

fn name(worktree: &Path) -> String {
    worktree
        .file_name()
        .expect("worktree has a name")
        .to_string_lossy()
        .into_owned()
}

fn read_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// The id after `--session-id` in `args`.
fn assigned_id(args: &str) -> Option<&str> {
    let mut words = args.split_whitespace();
    words.find(|w| *w == "--session-id")?;
    words.next()
}

/// `session-state`, "Unknown family uses the marker", "New id replaces the
/// old one" and "Fresh worker gets its launch prompt": a worker stopped
/// before its first prompt relaunches fresh under a new recorded id and gets
/// its launch prompt, not the resume message.
#[test]
#[serial]
fn a_worker_stopped_before_its_first_prompt_relaunches_fresh_with_a_new_id() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let f = Fixture::new("");
    let wt = f.worktree("feat/a");
    f.seed_session_in_mode(
        "stopped",
        "coordinated",
        &[Agent {
            branch: "feat/a",
            worktree: &wt,
            id: Some("abc"),
            started: Some(false),
            held_prompt: None,
        }],
    );

    f.run(&["start"]);

    let input = f.wait_for_input(&wt, "Your worktree root is");
    assert!(!input.contains(RESUME_ANCHOR), "{input}");
    let launches = f.launches(&wt);
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert!(!launches[0].contains("--resume"), "{launches:?}");
    let new_id = assigned_id(&launches[0]).expect("launched with --session-id");
    assert_ne!(new_id, "abc");
    let saved = f.saved_entry("feat/a");
    assert_eq!(saved["cli_session_id"], new_id);
    assert_eq!(saved["conversation_started"], true);
}

/// `session-state`, "\"No conversation found\" is recovered from": a resume
/// the CLI refuses is relaunched once fresh, the new id is recorded, stderr
/// names the branch, and the worker gets its launch prompt.
#[test]
#[serial]
fn a_refused_resume_falls_back_to_a_fresh_launch_once() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let f = Fixture::new("");
    let wt = f.worktree("feat/a");
    f.seed_session_in_mode(
        "stopped",
        "coordinated",
        &[Agent {
            branch: "feat/a",
            worktree: &wt,
            id: Some("abc"),
            started: None,
            held_prompt: None,
        }],
    );

    let stderr = f.run(&["start"]);

    let launches = f.launches(&wt);
    assert_eq!(launches.len(), 2, "{launches:?}");
    assert!(launches[0].contains("--resume abc"), "{launches:?}");
    let new_id = assigned_id(&launches[1]).expect("relaunched with --session-id");
    assert_ne!(new_id, "abc");
    assert!(
        stderr
            .lines()
            .any(|l| l.contains("feat/a") && l.contains("fresh")),
        "{stderr}"
    );
    assert_eq!(f.saved_entry("feat/a")["cli_session_id"], new_id);
    let input = f.wait_for_input(&wt, "Your worktree root is");
    assert!(!input.contains(RESUME_ANCHOR), "{input}");
}

/// `session-state`, "Attended recovery nudges resumed workers": each resumed
/// worker receives the resume message exactly once.
#[test]
#[serial]
fn each_resumed_worker_gets_the_resume_message_once() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let f = Fixture::new("");
    let a = f.worktree("feat/a");
    let b = f.worktree("feat/b");
    f.know(&["id-a", "id-b"]);
    f.seed_session(
        "stopped",
        &[
            Agent {
                branch: "feat/a",
                worktree: &a,
                id: Some("id-a"),
                started: Some(true),
                held_prompt: None,
            },
            Agent {
                branch: "feat/b",
                worktree: &b,
                id: Some("id-b"),
                started: None,
                held_prompt: None,
            },
        ],
    );

    f.run(&["start"]);

    for (wt, id) in [(&a, "id-a"), (&b, "id-b")] {
        let input = f.wait_for_input(wt, RESUME_ANCHOR);
        assert_eq!(input.matches(RESUME_ANCHOR).count(), 1, "{input}");
        assert_eq!(f.launches(wt), vec![format!("--resume {id}")]);
    }
}

/// `session-state`, "Custom message and opt-out".
#[test]
#[serial]
fn the_resume_message_can_be_reworded_or_turned_off() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    for (config, expected) in [
        (
            "[workers]\nresume_message = \"carry on\"\n",
            Some("carry on"),
        ),
        ("[workers]\nresume_nudge = false\n", None),
    ] {
        let f = Fixture::new(config);
        let wt = f.worktree("feat/a");
        f.know(&["abc"]);
        f.seed_session(
            "stopped",
            &[Agent {
                branch: "feat/a",
                worktree: &wt,
                id: Some("abc"),
                started: Some(true),
                held_prompt: None,
            }],
        );

        f.run(&["start"]);

        match expected {
            Some(message) => {
                let input = f.wait_for_input(&wt, message);
                assert!(!input.contains(RESUME_ANCHOR), "{input}");
            }
            None => {
                // The recovery has returned, so every message it sends is out.
                assert!(
                    !wait_until(Duration::from_secs(2), || !f.input(&wt).is_empty()),
                    "nothing should be typed: {}",
                    f.input(&wt)
                );
            }
        }
    }
}

/// `session-state`, "A held prompt is submitted on recovery".
#[test]
#[serial]
fn a_held_prompt_is_submitted_on_recovery_and_cleared() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let f = Fixture::new("");
    let wt = f.worktree("feat/a");
    f.seed_session(
        "stopped",
        &[Agent {
            branch: "feat/a",
            worktree: &wt,
            id: Some("abc"),
            started: Some(false),
            held_prompt: Some("HELD-PROMPT for feat/a"),
        }],
    );

    f.run(&["start"]);

    let input = f.wait_for_input(&wt, "HELD-PROMPT for feat/a");
    assert!(!input.contains("Your worktree root is"), "{input}");
    let saved = f.saved_entry("feat/a");
    assert!(saved.get("pending_boot_prompt").is_none(), "{saved}");
    assert_eq!(saved["conversation_started"], true);
}

/// `session-state`, "A blocked pane is warned about, not typed into": the
/// start succeeds, stderr names the branch, and a launch prompt that was not
/// delivered stays held.
#[test]
#[serial]
fn a_blocked_pane_is_warned_about_and_its_prompt_stays_held() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let f = Fixture::new("");
    let wt = f.worktree("feat/a");
    f.dialog_in(&wt);
    f.seed_session_in_mode(
        "stopped",
        "coordinated",
        &[Agent {
            branch: "feat/a",
            worktree: &wt,
            id: Some("abc"),
            started: Some(false),
            held_prompt: None,
        }],
    );

    let stderr = f.run(&["start"]);

    assert!(
        stderr
            .lines()
            .any(|l| l.contains("feat/a") && l.contains("blocked")),
        "{stderr}"
    );
    assert!(f.input(&wt).is_empty(), "{}", f.input(&wt));
    let held = f.saved_entry("feat/a")["pending_boot_prompt"].clone();
    assert!(
        held.as_str()
            .is_some_and(|p| p.contains("Your worktree root is")),
        "{held}"
    );
}

/// `session-state`, "Paused restart sends no nudge": restarting a paused
/// session whose panes are live types no resume message.
#[test]
#[serial]
fn a_paused_restart_sends_no_resume_message() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let f = Fixture::new("");
    let wt = f.worktree("feat/a");
    f.know(&["abc"]);
    f.seed_session(
        "stopped",
        &[Agent {
            branch: "feat/a",
            worktree: &wt,
            id: Some("abc"),
            started: Some(true),
            held_prompt: None,
        }],
    );
    f.run(&["start"]);
    f.wait_for_input(&wt, RESUME_ANCHOR);

    f.run(&["pause"]);
    f.run(&["start"]);

    assert!(
        !wait_until(Duration::from_secs(2), || {
            f.input(&wt).matches(RESUME_ANCHOR).count() > 1
        }),
        "a paused restart typed the resume message again: {}",
        f.input(&wt)
    );
    assert_eq!(f.launches(&wt).len(), 1, "{:?}", f.launches(&wt));
}

/// `session-state`, "Unattended recovery nudges resumed workers": recovering
/// a stopped session for the drive loop sends the resume message before the
/// loop drives it.
#[test]
#[serial]
fn an_unattended_recovery_nudges_resumed_workers_before_the_loop_runs() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let f = Fixture::new("");
    let wt = f.worktree("feat/a");
    f.know(&["abc"]);
    f.seed_session_in_mode(
        "stopped",
        "coordinated",
        &[Agent {
            branch: "feat/a",
            worktree: &wt,
            id: Some("abc"),
            started: Some(true),
            held_prompt: None,
        }],
    );
    let stdout_path = f.home.path().join("stdout.log");
    let stdout = fs::File::create(&stdout_path).expect("create stdout log");

    let mut cmd = StdCommand::new(assert_cmd::cargo::cargo_bin("git-paw"));
    f.tmux.apply(&mut cmd);
    cmd.current_dir(f.repo())
        .args(["start", "--unattended"])
        .env("HOME", f.home.path())
        .env("SHELL", "/bin/sh")
        .env("GIT_PAW_READINESS_TIMEOUT_MS", READINESS_MS)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(stdout))
        .stderr(std::process::Stdio::from(
            fs::File::create(f.home.path().join("stderr.log")).expect("create stderr log"),
        ));
    let _child = spawn_paw_child(&mut cmd);

    assert!(
        wait_until(Duration::from_secs(30), || {
            fs::read_to_string(&stdout_path).is_ok_and(|s| s.contains("unattended"))
        }),
        "the drive loop never started: {}\nstderr:\n{}",
        fs::read_to_string(&stdout_path).unwrap_or_default(),
        fs::read_to_string(f.home.path().join("stderr.log")).unwrap_or_default()
    );
    // The loop starts only after recovery returned, and recovery returns
    // only after it typed the message.
    let input = f.input(&wt);
    assert_eq!(input.matches(RESUME_ANCHOR).count(), 1, "{input}");
}
