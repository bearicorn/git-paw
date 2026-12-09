//! `git paw finish` as a merge queue end to end (`git-branch-finish`): the
//! real binary against real repositories, with `HOME` isolated, `XDG_*`
//! removed, and a private tmux server per test ([`TmuxTestEnv`]) standing in
//! for the agents' live surfaces.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use git_paw::broker::client::BrokerClient;
use git_paw::broker::messages::{BrokerMessage, StatusPayload};
use git_paw::broker::{BrokerHandle, BrokerState, start_broker};
use git_paw::config::BrokerConfig;
use serde_json::Value;
use tempfile::TempDir;

mod helpers;
use helpers::{TestRepo, TmuxTestEnv, setup_test_repo};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// The session's broker credential in every receipt that records a broker.
const AUTHORITY: &str = "queue-cred";

/// A pane screen the `claude` profile reads as mid-response.
const MID_RESPONSE: &str = "Thinking (esc to interrupt)";

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(out.status.success(), "git {args:?}: {}", text(&out.stderr));
    text(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, file: &str, content: &str) -> String {
    fs::write(dir.join(file), content).expect("write");
    git(dir, &["add", file]);
    git(dir, &["commit", "-q", "-m", file]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A changelog long enough that edits to its first and last lines merge
/// cleanly.
fn changelog(first: &str, last: &str) -> String {
    let middle = (1..=12)
        .map(|n| format!("- entry {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{first}\n{middle}\n{last}\n")
}

/// One agent recorded in the session receipt.
struct Agent {
    branch: &'static str,
    path: PathBuf,
    cli: &'static str,
}

struct Fixture {
    repo: TestRepo,
    home: TempDir,
    tmux: TmuxTestEnv,
    session: String,
}

impl Fixture {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        Self {
            repo: setup_test_repo(),
            home: TempDir::new().expect("home"),
            tmux: TmuxTestEnv::new(),
            session: format!("paw-queue-{}-{n}", std::process::id()),
        }
    }

    fn root(&self) -> PathBuf {
        fs::canonicalize(self.repo.path()).expect("canonical root")
    }

    fn tip(&self, rev: &str) -> String {
        git(&self.root(), &["rev-parse", rev])
    }

    /// A worktree for a new `branch` cut from `from`, with one commit of
    /// `<slug>.txt` on it.
    fn agent_from(&self, branch: &'static str, from: &str) -> Agent {
        let slug = branch.replace('/', "-");
        let path = self
            .root()
            .parent()
            .expect("sandbox")
            .join(format!("wt-{slug}"));
        git(
            &self.root(),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                branch,
                &path.to_string_lossy(),
                from,
            ],
        );
        let path = fs::canonicalize(&path).expect("canonical worktree");
        commit(&path, &format!("{slug}.txt"), &format!("{branch}\n"));
        Agent {
            branch,
            path,
            // A CLI whose profile can tell a busy surface from an idle one.
            cli: "claude",
        }
    }

    fn agent(&self, branch: &'static str) -> Agent {
        self.agent_from(branch, "main")
    }

    fn sessions_dir(&self) -> PathBuf {
        let dir = if cfg!(target_os = "macos") {
            self.home
                .path()
                .join("Library/Application Support/git-paw/sessions")
        } else {
            self.home.path().join(".local/share/git-paw/sessions")
        };
        fs::create_dir_all(&dir).expect("sessions dir");
        dir
    }

    /// Writes the session receipt for `agents`, in this order.
    fn receipt(&self, agents: &[&Agent], broker_port: Option<u16>) {
        let worktrees: Vec<Value> = agents
            .iter()
            .map(|a| {
                serde_json::json!({
                    "branch": a.branch,
                    "worktree_path": a.path.to_string_lossy(),
                    "cli": a.cli,
                    "branch_created": true,
                    "base_branch": "main",
                })
            })
            .collect();
        let mut json = serde_json::json!({
            "session_name": self.session,
            "repo_path": self.root().to_string_lossy(),
            "project_name": "queue",
            "created_at": "2026-05-01T00:00:00Z",
            "status": "active",
            "mode": "bare",
            "layout": "grid",
            "worktrees": worktrees,
        });
        if let Some(port) = broker_port {
            json["broker_port"] = port.into();
            json["broker_bind"] = "127.0.0.1".into();
            json["broker_authority"] = AUTHORITY.into();
        }
        fs::write(
            self.sessions_dir().join(format!("{}.json", self.session)),
            serde_json::to_string_pretty(&json).expect("serialize"),
        )
        .expect("write receipt");
    }

    fn tmux(&self) -> Command {
        let mut cmd = Command::new("tmux");
        self.tmux.apply(&mut cmd);
        cmd
    }

    /// Starts the terminal session with one surface per agent, in its
    /// worktree; a surface given a screen prints it and stays there.
    fn live(&self, surfaces: &[(&Agent, Option<&str>)]) {
        for (i, (agent, screen)) in surfaces.iter().enumerate() {
            let mut cmd = self.tmux();
            if i == 0 {
                cmd.args([
                    "new-session",
                    "-d",
                    "-s",
                    &self.session,
                    "-x",
                    "200",
                    "-y",
                    "50",
                    "-c",
                ]);
            } else {
                cmd.args(["split-window", "-t", &self.session, "-c"]);
            }
            cmd.arg(&agent.path);
            if let Some(screen) = screen {
                cmd.arg(format!("printf '%s\\n' '{screen}'; sleep 600"));
            }
            assert!(cmd.status().expect("tmux").success(), "tmux surface");
            if i > 0 {
                let _ = self
                    .tmux()
                    .args(["select-layout", "-t", &self.session, "tiled"])
                    .status();
            }
        }
        for (_, screen) in surfaces {
            if let Some(screen) = screen {
                self.wait_for_screen(screen);
            }
        }
    }

    fn wait_for_screen(&self, screen: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let out = self
                .tmux()
                .args(["capture-pane", "-p", "-t", &self.session])
                .output()
                .expect("tmux");
            let all = self
                .tmux()
                .args(["list-panes", "-s", "-t", &self.session, "-F", "#{pane_id}"])
                .output()
                .expect("tmux");
            let shown = text(&out.stdout).contains(screen)
                || text(&all.stdout).lines().any(|pane| {
                    let cap = self
                        .tmux()
                        .args(["capture-pane", "-p", "-t", pane])
                        .output()
                        .expect("tmux");
                    text(&cap.stdout).contains(screen)
                });
            if shown {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("no surface shows {screen:?}");
    }

    fn config(&self, test_command: Option<&str>) {
        let dir = self.root().join(".git-paw");
        fs::create_dir_all(&dir).expect("mkdir");
        let body = test_command.map_or_else(String::new, |c| {
            format!("[orchestrator.gates]\ntest_command = \"{c}\"\n")
        });
        fs::write(dir.join("config.toml"), body).expect("write config");
    }

    fn finish(&self, args: &[&str]) -> Output {
        self.finish_cmd(args).output().expect("run git-paw")
    }

    fn finish_cmd(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(assert_cmd::cargo::cargo_bin("git-paw"));
        cmd.current_dir(self.root())
            .env("HOME", self.home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("GIT_PAW_BROKER_URL");
        self.tmux.apply(&mut cmd);
        cmd.arg("finish").args(args);
        cmd
    }

    /// Every ref and worktree, to prove a refused run changed nothing.
    fn snapshot(&self) -> (String, String) {
        (
            git(
                &self.root(),
                &["for-each-ref", "--format=%(refname) %(objectname)"],
            ),
            git(&self.root(), &["worktree", "list", "--porcelain"]),
        )
    }

    fn hooks_dir(&self) -> PathBuf {
        let common = git(&self.root(), &["rev-parse", "--git-common-dir"]);
        let dir = self.root().join(common).join("hooks");
        fs::create_dir_all(&dir).expect("hooks dir");
        dir
    }

    fn hook(&self, name: &str, body: &str) {
        let path = self.hooks_dir().join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write hook");
        let mut cmd = Command::new("chmod");
        assert!(cmd.arg("+x").arg(&path).status().expect("chmod").success());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.tmux().args(["kill-server"]).output();
    }
}

fn describe(out: &Output) -> String {
    format!(
        "exit {:?}\nstdout: {}\nstderr: {}",
        out.status.code(),
        text(&out.stdout),
        text(&out.stderr)
    )
}

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", describe(out)))
}

fn outcomes(doc: &Value) -> Vec<(String, String)> {
    doc["branches"]
        .as_array()
        .expect("branches")
        .iter()
        .map(|b| {
            (
                b["branch"].as_str().expect("branch").to_string(),
                b["outcome"].as_str().expect("outcome").to_string(),
            )
        })
        .collect()
}

fn spawn_broker() -> (BrokerHandle, String, u16) {
    let mut attempts = 0;
    loop {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .expect("bind ephemeral port")
            .local_addr()
            .expect("local addr")
            .port();
        let config = BrokerConfig {
            enabled: true,
            port: Some(port),
            bind: "127.0.0.1".to_string(),
            ..Default::default()
        };
        let state = BrokerState::new(None).with_authority(Some(AUTHORITY.to_string()));
        match start_broker(&config, state, Vec::new()) {
            Ok(handle) => return (handle, format!("http://127.0.0.1:{port}"), port),
            Err(_) if attempts < 10 => attempts += 1,
            Err(e) => panic!("failed to start test broker: {e}"),
        }
    }
}

/// Every `agent.feedback` in the broker log, as (target agent, errors).
fn feedback(url: &str) -> Vec<(String, Vec<String>)> {
    BrokerClient::new(url)
        .log_page(0, None)
        .expect("read broker log")
        .entries
        .into_iter()
        .filter_map(|e| match e.message {
            BrokerMessage::Feedback { agent_id, payload } => Some((agent_id, payload.errors)),
            _ => None,
        })
        .collect()
}

/// `feat/a` (changing `a.txt` and the changelog's first line), `feat/b`
/// (changing `b.txt`) and `feat/c` (changing the changelog's last line), all
/// cut from a `main` that holds the changelog.
fn wave(fx: &Fixture) -> (Agent, Agent, Agent) {
    commit(&fx.root(), "CHANGELOG.md", &changelog("# top", "end"));
    let a = fx.agent("feat/a");
    commit(&a.path, "CHANGELOG.md", &changelog("# top (a)", "end"));
    let b = fx.agent("feat/b");
    let c = fx.agent("feat/c");
    commit(&c.path, "CHANGELOG.md", &changelog("# top", "end (c)"));
    (a, b, c)
}

// --- 4.1 ---------------------------------------------------------------------

/// "Branches integrate in the given order".
#[test]
fn a_queue_integrates_branches_in_the_given_order() {
    let fx = Fixture::new();
    let a = fx.agent("feat/a");
    let b = fx.agent_from("feat/b", "feat/a");
    fx.receipt(&[&a, &b], None);
    let tip_b = fx.tip("feat/b");

    let out = fx.finish(&["feat/a", "feat/b"]);

    assert!(out.status.success(), "{}", describe(&out));
    assert_eq!(fx.tip("main"), tip_b);
    assert!(!a.path.exists() && !b.path.exists(), "both are torn down");
    let stdout = text(&out.stdout);
    let a_line = stdout.find("feat/a: integrated").expect("a line");
    let b_line = stdout.find("feat/b: integrated").expect("b line");
    assert!(a_line < b_line, "{stdout}");
}

/// "Verified selection": only verified agents, in session order.
#[test]
fn verified_selects_only_verified_agents_in_session_order() {
    let fx = Fixture::new();
    let (_broker, url, port) = spawn_broker();
    let a = fx.agent("feat/a");
    let b = fx.agent_from("feat/b", "feat/a");
    let c = fx.agent_from("feat/c", "feat/b");
    fx.receipt(&[&a, &b, &c], Some(port));
    let client = BrokerClient::new(url);
    let status = |id: &str, status: &str| BrokerMessage::Status {
        agent_id: id.to_string(),
        payload: StatusPayload {
            status: status.to_string(),
            modified_files: Vec::new(),
            message: None,
            cli: None,
            phase: None,
            detail: None,
            activity: None,
        },
    };
    // A `verified` status is a verdict: it carries the session credential.
    for id in ["feat-c", "feat-a"] {
        client
            .publish_with_authority(&status(id, "verified"), Some(AUTHORITY))
            .expect("verify");
    }
    client
        .publish(&status("feat-b", "working"))
        .expect("status");
    let tip_c = fx.tip("feat/c");

    let out = fx.finish(&["--verified", "--json"]);

    assert!(out.status.success(), "{}", describe(&out));
    let names: Vec<String> = outcomes(&json(&out)).into_iter().map(|(b, _)| b).collect();
    assert_eq!(names, vec!["feat/a", "feat/c"]);
    assert_eq!(fx.tip("main"), tip_c);
    assert!(b.path.exists(), "feat/b is not processed");
}

/// "Verified selection needs a broker".
#[test]
fn verified_without_a_broker_exits_non_zero_and_changes_nothing() {
    let fx = Fixture::new();
    let a = fx.agent("feat/a");
    fx.receipt(&[&a], None);
    let before = fx.snapshot();

    let out = fx.finish(&["--verified"]);

    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(text(&out.stderr).contains("broker"), "{}", describe(&out));
    assert!(out.stdout.is_empty());
    assert_eq!(fx.snapshot(), before);
}

// --- 4.2 ---------------------------------------------------------------------

/// "Disjoint branch is rebased and integrated".
#[test]
fn a_disjoint_branch_is_rebased_retested_and_integrated() {
    let fx = Fixture::new();
    fx.config(Some("test -f feat-b.txt"));
    let a = fx.agent("feat/a");
    let b = fx.agent("feat/b");
    fx.receipt(&[&a, &b], None);
    let tip_a = fx.tip("feat/a");

    let out = fx.finish(&["--rebase", "feat/a", "feat/b"]);

    assert!(out.status.success(), "{}", describe(&out));
    assert!(
        text(&out.stdout).contains("feat/b: integrated after rebase"),
        "{}",
        describe(&out)
    );
    let main = fx.tip("main");
    assert_eq!(git(&fx.root(), &["rev-parse", "main~1"]), tip_a);
    let parents = git(&fx.root(), &["rev-list", "--parents", "-n", "1", &main]);
    assert_eq!(parents.split_whitespace().count(), 2, "no merge commit");
    assert!(fx.root().join("feat-a.txt").exists() && fx.root().join("feat-b.txt").exists());
    assert!(!b.path.exists(), "feat/b is torn down");
}

// --- 4.3 ---------------------------------------------------------------------

/// "Busy agent is skipped".
#[test]
fn a_busy_agent_is_skipped_with_its_worktree_untouched() {
    let fx = Fixture::new();
    fx.config(Some("true"));
    let a = fx.agent("feat/a");
    let b = fx.agent("feat/b");
    fx.receipt(&[&a, &b], None);
    fx.live(&[(&b, Some(MID_RESPONSE))]);
    let tip_b = fx.tip("feat/b");

    let out = fx.finish(&["--rebase", "feat/a", "feat/b"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    assert!(
        text(&out.stdout).contains("feat/b: skipped: agent busy"),
        "{}",
        describe(&out)
    );
    assert_eq!(fx.tip("feat/b"), tip_b);
    assert_eq!(git(&b.path, &["status", "--porcelain"]), "");
}

// --- 4.4 ---------------------------------------------------------------------

fn assert_restored(fx: &Fixture, agent: &Agent, tip: &str) {
    assert_eq!(fx.tip(agent.branch), tip, "back at the pre-rebase tip");
    assert_eq!(
        git(&agent.path, &["branch", "--show-current"]),
        agent.branch
    );
    assert_eq!(git(&agent.path, &["status", "--porcelain"]), "");
    let git_dir = PathBuf::from(git(&agent.path, &["rev-parse", "--absolute-git-dir"]));
    assert!(
        !git_dir.join("rebase-merge").exists() && !git_dir.join("rebase-apply").exists(),
        "no rebase in progress"
    );
}

/// "Failing re-test restores the branch".
#[test]
fn a_failing_retest_restores_the_branch_and_leaves_the_target() {
    let fx = Fixture::new();
    fx.config(Some("echo boom; exit 1"));
    let a = fx.agent("feat/a");
    let b = fx.agent("feat/b");
    fx.receipt(&[&a, &b], None);
    let (tip_a, tip_b) = (fx.tip("feat/a"), fx.tip("feat/b"));

    let out = fx.finish(&["--rebase", "feat/a", "feat/b"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    assert_restored(&fx, &b, &tip_b);
    assert_eq!(fx.tip("main"), tip_a, "the target does not include feat/b");
    let line = text(&out.stdout)
        .lines()
        .find(|l| l.starts_with("feat/b:"))
        .map(str::to_string)
        .unwrap_or_default();
    assert!(
        line.contains("tests failed after rebase") && line.contains("boom"),
        "{line}"
    );
}

/// "Failed rebase restores the branch": a `pre-rebase` hook makes a rebase
/// predicted clean fail when it runs.
#[test]
fn a_failed_rebase_restores_the_branch() {
    let fx = Fixture::new();
    fx.config(Some("true"));
    let a = fx.agent("feat/a");
    let b = fx.agent("feat/b");
    fx.receipt(&[&a, &b], None);
    fx.hook("pre-rebase", "echo refused by hook >&2; exit 1");
    let (tip_a, tip_b) = (fx.tip("feat/a"), fx.tip("feat/b"));

    let out = fx.finish(&["--rebase", "feat/a", "feat/b"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    assert_restored(&fx, &b, &tip_b);
    assert_eq!(fx.tip("main"), tip_a);
    assert!(
        text(&out.stdout).contains("feat/b: skipped: rebase failed"),
        "{}",
        describe(&out)
    );
}

// --- 4.5 ---------------------------------------------------------------------

/// "One directive per skipped agent after the pass".
#[test]
fn each_skipped_live_agent_gets_one_directive_naming_the_final_tip() {
    let fx = Fixture::new();
    let (_broker, url, port) = spawn_broker();
    let a = fx.agent("feat/a");
    let b = fx.agent("feat/b");
    let c = fx.agent("feat/c");
    fx.receipt(&[&a, &b, &c], Some(port));
    fx.live(&[(&a, None), (&b, None), (&c, None)]);

    let out = fx.finish(&["--rebase", "feat/a", "feat/b", "feat/c"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    let tip = fx.tip("main");
    let sent = feedback(&url);
    for id in ["feat-b", "feat-c"] {
        let to: Vec<_> = sent.iter().filter(|(agent, _)| agent == id).collect();
        assert_eq!(to.len(), 1, "exactly one directive for {id}: {sent:?}");
        assert!(to[0].1[0].contains(&tip[..12]), "{:?}", to[0].1);
    }
    assert!(
        !sent.iter().any(|(agent, _)| agent == "feat-a"),
        "none for the integrated agent: {sent:?}"
    );
}

// --- 4.6 ---------------------------------------------------------------------

/// "An error stops the queue": a `post-merge` hook dirties the root checkout
/// of the target once the first branch lands.
#[test]
fn an_error_stops_the_queue_and_keeps_earlier_integrations() {
    let fx = Fixture::new();
    let a = fx.agent("feat/a");
    let b = fx.agent_from("feat/b", "feat/a");
    let c = fx.agent_from("feat/c", "feat/b");
    fx.receipt(&[&a, &b, &c], None);
    fx.hook("post-merge", "echo dirty >> README.md");
    let (tip_a, tip_b, tip_c) = (fx.tip("feat/a"), fx.tip("feat/b"), fx.tip("feat/c"));

    let out = fx.finish(&["feat/a", "feat/b", "feat/c"]);

    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        text(&out.stderr).contains(&fx.root().display().to_string()),
        "names the dirty checkout: {}",
        describe(&out)
    );
    assert!(text(&out.stdout).contains("feat/a: integrated"));
    assert_eq!(fx.tip("main"), tip_a, "feat/a stays integrated");
    assert_eq!((fx.tip("feat/b"), fx.tip("feat/c")), (tip_b, tip_c));
    assert!(b.path.exists() && c.path.exists(), "the rest is untouched");
}

// --- 4.7 ---------------------------------------------------------------------

/// "Queue document lists every branch and directive".
#[test]
fn the_queue_document_lists_every_branch_and_directive() {
    let fx = Fixture::new();
    let (_broker, _url, port) = spawn_broker();
    fx.config(Some("true"));
    let (a, b, c) = wave(&fx);
    fx.receipt(&[&a, &b, &c], Some(port));
    fx.live(&[(&a, None), (&b, None), (&c, None)]);

    let out = fx.finish(&["--rebase", "--json", "feat/a", "feat/b", "feat/c"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    let doc = json(&out);
    assert_eq!(
        outcomes(&doc),
        vec![
            ("feat/a".to_string(), "integrated".to_string()),
            ("feat/b".to_string(), "integrated_after_rebase".to_string()),
            ("feat/c".to_string(), "refused".to_string()),
        ]
    );
    assert!(
        doc["branches"][2]["reason"]
            .as_str()
            .is_some_and(|r| r.contains("CHANGELOG.md")),
        "{doc}"
    );
    let directives = doc["directives"].as_array().expect("directives");
    assert_eq!(directives.len(), 1, "{doc}");
    assert_eq!(directives[0]["branch"], "feat/c");
    assert!(doc["error"].is_null(), "{doc}");
}

/// "A queue stopped mid-way still reports what it did".
#[test]
fn a_queue_stopped_mid_way_prints_its_document_with_the_error() {
    let fx = Fixture::new();
    let a = fx.agent("feat/a");
    let b = fx.agent_from("feat/b", "feat/a");
    fx.receipt(&[&a, &b], None);
    fx.hook("post-merge", "echo dirty >> README.md");

    let out = fx.finish(&["--json", "feat/a", "feat/b"]);

    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let doc = json(&out);
    assert_eq!(
        outcomes(&doc),
        vec![("feat/a".to_string(), "integrated".to_string())]
    );
    assert!(
        doc["error"].as_str().is_some_and(|e| !e.is_empty()),
        "{doc}"
    );
}

// --- review: restore and skip paths ------------------------------------------

/// A failure after a successful rebase and re-test — here the test command
/// dirties the target's checkout, so the fast-forward is refused as an error —
/// still returns the branch to its pre-rebase tip.
#[test]
fn an_integration_error_after_the_retest_restores_the_branch() {
    let fx = Fixture::new();
    let readme = fx.root().join("README.md");
    fx.config(Some(&format!("echo dirty >> '{}'", readme.display())));
    let a = fx.agent("feat/a");
    let b = fx.agent("feat/b");
    fx.receipt(&[&a, &b], None);
    let (tip_a, tip_b) = (fx.tip("feat/a"), fx.tip("feat/b"));

    let out = fx.finish(&["--rebase", "feat/a", "feat/b"]);

    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert_restored(&fx, &b, &tip_b);
    assert_eq!(fx.tip("main"), tip_a);
}

/// The target moving while the rebased branch is re-tested refuses the
/// fast-forward of a now-stale tip: the branch is restored and skipped.
#[test]
fn a_target_that_moves_during_the_retest_restores_and_skips_the_branch() {
    let fx = Fixture::new();
    fx.config(Some(&format!(
        "git -C '{}' commit -q --allow-empty -m moved",
        fx.root().display()
    )));
    let a = fx.agent("feat/a");
    let b = fx.agent("feat/b");
    fx.receipt(&[&a, &b], None);
    let tip_b = fx.tip("feat/b");

    let out = fx.finish(&["--rebase", "feat/a", "feat/b"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    assert!(
        text(&out.stdout).contains("feat/b: skipped: the target moved during the re-test"),
        "{}",
        describe(&out)
    );
    assert_restored(&fx, &b, &tip_b);
}

/// Uncommitted edits to a tracked file git-paw manages (under `.git-paw/`)
/// pass the precondition filter but never reach a rebase or a reset.
#[test]
fn uncommitted_tracked_managed_files_block_the_rebase_and_survive() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root().join(".git-paw")).expect("mkdir");
    fs::write(fx.root().join(".git-paw/notes.md"), "notes\n").expect("write");
    git(&fx.root(), &["add", "-f", ".git-paw/notes.md"]);
    git(&fx.root(), &["commit", "-q", "-m", "notes"]);
    fx.config(Some("true"));
    let a = fx.agent("feat/a");
    let b = fx.agent("feat/b");
    fx.receipt(&[&a, &b], None);
    fs::write(b.path.join(".git-paw/notes.md"), "unsaved\n").expect("edit");
    let tip_b = fx.tip("feat/b");

    let out = fx.finish(&["--rebase", "feat/a", "feat/b"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    assert!(
        text(&out.stdout).contains("feat/b: skipped: its worktree has uncommitted changes"),
        "{}",
        describe(&out)
    );
    assert_eq!(fx.tip("feat/b"), tip_b);
    assert_eq!(
        fs::read_to_string(b.path.join(".git-paw/notes.md")).expect("read"),
        "unsaved\n"
    );
}

/// In a queue, a dirty worktree skips its branch untouched and the queue
/// carries on, instead of stopping every branch behind it.
#[test]
fn a_dirty_worktree_in_a_queue_is_skipped_and_the_queue_continues() {
    let fx = Fixture::new();
    let a = fx.agent("feat/a");
    let b = fx.agent_from("feat/b", "feat/a");
    let c = fx.agent_from("feat/c", "feat/b");
    fx.receipt(&[&a, &b, &c], None);
    fs::write(b.path.join("feat-b.txt"), "unsaved\n").expect("edit");
    let tip_c = fx.tip("feat/c");

    let out = fx.finish(&["feat/a", "feat/b", "feat/c"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("feat/b: skipped: its worktree has uncommitted changes"),
        "{stdout}"
    );
    assert!(stdout.contains("feat/c: integrated"), "{stdout}");
    assert_eq!(fx.tip("main"), tip_c);
    assert_eq!(
        fs::read_to_string(b.path.join("feat-b.txt")).expect("read"),
        "unsaved\n"
    );
}

/// "With no reachable broker the queue SHALL print the directives instead".
#[test]
fn without_a_broker_the_directives_are_printed_and_reported() {
    let fx = Fixture::new();
    let a = fx.agent("feat/a");
    let b = fx.agent("feat/b");
    fx.receipt(&[&a, &b], None);
    fx.live(&[(&a, None), (&b, None)]);

    let out = fx.finish(&["--rebase", "--json", "feat/a", "feat/b"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    assert!(
        text(&out.stderr).contains("Rebase directive for 'feat/b'"),
        "{}",
        describe(&out)
    );
    let doc = json(&out);
    let directives = doc["directives"].as_array().expect("directives");
    assert_eq!(directives.len(), 1, "{doc}");
    assert_eq!(directives[0]["branch"], "feat/b");
}

/// A single-branch finish sends no rebase directive on a refusal.
#[test]
fn a_single_branch_refusal_sends_no_directive() {
    let fx = Fixture::new();
    let (_broker, url, port) = spawn_broker();
    let a = fx.agent("feat/a");
    commit(&fx.root(), "main.txt", "main\n");
    fx.receipt(&[&a], Some(port));
    fx.live(&[(&a, None)]);

    let out = fx.finish(&["feat/a"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    assert!(feedback(&url).is_empty(), "{:?}", feedback(&url));
}

/// A branch moved by the test command itself is past the rebased tip, so it
/// is never reset: the queue stops, records it as not restored, and sends it
/// no rebase directive.
#[test]
fn a_branch_moved_during_the_retest_is_reported_unrestored_without_a_directive() {
    let fx = Fixture::new();
    let (_broker, url, port) = spawn_broker();
    fx.config(Some("git commit -q --allow-empty -m moved"));
    let a = fx.agent("feat/a");
    let b = fx.agent("feat/b");
    fx.receipt(&[&a, &b], Some(port));
    fx.live(&[(&a, None), (&b, None)]);
    let tip_a = fx.tip("feat/a");

    let out = fx.finish(&["--rebase", "feat/a", "feat/b"]);

    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        text(&out.stdout).contains("feat/b: skipped: rebased but not restored"),
        "{}",
        describe(&out)
    );
    assert_eq!(fx.tip("main"), tip_a, "the target does not move");
    assert!(
        !feedback(&url).iter().any(|(agent, _)| agent == "feat-b"),
        "{:?}",
        feedback(&url)
    );
}

/// Ctrl-C while the rebased branch is re-tested kills the test command,
/// restores the branch and exits 130.
#[test]
fn an_interrupt_during_the_retest_kills_the_test_and_restores_the_branch() {
    let fx = Fixture::new();
    let marker = TempDir::new().expect("marker dir");
    let pid_file = marker.path().join("test.pid");
    fx.config(Some(&format!(
        "echo $$ > '{}'; sleep 60",
        pid_file.display()
    )));
    let a = fx.agent("feat/a");
    let b = fx.agent("feat/b");
    fx.receipt(&[&a, &b], None);
    let (tip_a, tip_b) = (fx.tip("feat/a"), fx.tip("feat/b"));

    let child = fx
        .finish_cmd(&["--rebase", "feat/a", "feat/b"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn git-paw");
    let deadline = Instant::now() + Duration::from_secs(30);
    let test_pid = loop {
        if let Some(pid) = fs::read_to_string(&pid_file)
            .ok()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "the test command never started");
        std::thread::sleep(Duration::from_millis(100));
    };
    let sent = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill");
    assert!(sent.success());
    let out = child.wait_with_output().expect("wait");

    assert_eq!(out.status.code(), Some(130), "{}", describe(&out));
    assert!(
        text(&out.stderr).contains("interrupted: restored 'feat/b'"),
        "{}",
        describe(&out)
    );
    assert_restored(&fx, &b, &tip_b);
    assert_eq!(fx.tip("main"), tip_a);
    let alive = Command::new("kill")
        .args(["-0", &test_pid])
        .stderr(std::process::Stdio::null())
        .status()
        .expect("kill -0");
    assert!(!alive.success(), "the test command was killed");
}

// --- shared paths and checkbox-only task files --------------------------------

/// "Overlapping paths are skipped even when merge-tree is clean".
#[test]
fn overlapping_paths_are_skipped_even_when_merge_tree_is_clean() {
    let fx = Fixture::new();
    fx.config(Some("true"));
    let (a, b, c) = wave(&fx);
    fx.receipt(&[&a, &b, &c], None);
    let tip_c = fx.tip("feat/c");

    let out = fx.finish(&["--rebase", "feat/a", "feat/c"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    assert!(
        text(&out.stdout)
            .contains("feat/c: skipped: overlapping paths changed on both sides: CHANGELOG.md"),
        "{}",
        describe(&out)
    );
    assert_eq!(fx.tip("feat/c"), tip_c, "not rebased");
}

const TASKS_PATH: &str = "specs/002-feature/tasks.md";
const TASKS: &str = "# Tasks\n\n- [ ] T019 first\n- [ ] T020 second\n";

/// A shared task file on `main`, then `feat/a` ticking T019 and `feat/b`
/// writing `b_tasks` to it, each also committing its own source file.
fn ticking_pair(fx: &Fixture, b_tasks: &str) -> (Agent, Agent) {
    fs::create_dir_all(fx.root().join("specs/002-feature")).expect("mkdir");
    commit(&fx.root(), TASKS_PATH, TASKS);
    let a = fx.agent("feat/a");
    commit(
        &a.path,
        TASKS_PATH,
        "# Tasks\n\n- [x] T019 first\n- [ ] T020 second\n",
    );
    let b = fx.agent("feat/b");
    commit(&b.path, TASKS_PATH, b_tasks);
    fx.receipt(&[&a, &b], None);
    (a, b)
}

/// "Ticks on adjacent lines of a shared tasks.md do not block the rebase"
/// and "The rebased task file carries both sides' ticks".
#[test]
fn adjacent_ticks_in_a_shared_tasks_md_are_rebased_as_their_union() {
    let fx = Fixture::new();
    fx.config(Some("test -f feat-b.txt"));
    let (_a, _b) = ticking_pair(&fx, "# Tasks\n\n- [ ] T019 first\n- [x] T020 second\n");

    let out = fx.finish(&["--rebase", "feat/a", "feat/b"]);

    assert!(out.status.success(), "{}", describe(&out));
    assert!(
        text(&out.stdout).contains("feat/b: integrated after rebase"),
        "{}",
        describe(&out)
    );
    assert_eq!(
        git(&fx.root(), &["show", &format!("main:{TASKS_PATH}")]),
        "# Tasks\n\n- [x] T019 first\n- [x] T020 second"
    );
    assert!(fx.root().join("feat-a.txt").exists() && fx.root().join("feat-b.txt").exists());
}

/// "A task file with a change other than ticks still skips".
#[test]
fn a_tasks_md_ticked_and_reworded_is_skipped_as_overlapping() {
    let fx = Fixture::new();
    fx.config(Some("true"));
    let (_a, _b) = ticking_pair(
        &fx,
        "# Tasks\n\n- [ ] T019 first\n- [x] T020 second, reworded\n",
    );
    let tip_b = fx.tip("feat/b");

    let out = fx.finish(&["--rebase", "feat/a", "feat/b"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    let line = text(&out.stdout)
        .lines()
        .find(|l| l.starts_with("feat/b:"))
        .map(str::to_string)
        .unwrap_or_default();
    assert!(
        line.contains("overlapping paths") && line.contains(TASKS_PATH),
        "{line}"
    );
    assert_eq!(fx.tip("feat/b"), tip_b, "not rebased");
}

/// "Unticking is not a checkbox-only change".
#[test]
fn a_tasks_md_unticked_on_the_branch_is_skipped_as_overlapping() {
    let fx = Fixture::new();
    fx.config(Some("true"));
    fs::create_dir_all(fx.root().join("specs/002-feature")).expect("mkdir");
    commit(
        &fx.root(),
        TASKS_PATH,
        "# Tasks\n\n- [x] T019 first\n- [ ] T020 second\n",
    );
    let a = fx.agent("feat/a");
    commit(
        &a.path,
        TASKS_PATH,
        "# Tasks\n\n- [x] T019 first\n- [x] T020 second\n",
    );
    let b = fx.agent("feat/b");
    commit(
        &b.path,
        TASKS_PATH,
        "# Tasks\n\n- [ ] T019 first\n- [ ] T020 second\n",
    );
    fx.receipt(&[&a, &b], None);
    let tip_b = fx.tip("feat/b");

    let out = fx.finish(&["--rebase", "feat/a", "feat/b"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    assert!(
        text(&out.stdout).contains(&format!(
            "feat/b: skipped: overlapping paths changed on both sides: {TASKS_PATH}"
        )),
        "{}",
        describe(&out)
    );
    assert_eq!(fx.tip("feat/b"), tip_b, "not rebased");
}

/// "A failing re-test after a union restores the branch".
#[test]
fn a_failing_retest_after_a_tick_union_restores_the_branch() {
    let fx = Fixture::new();
    fx.config(Some("echo boom; exit 1"));
    let (_a, b) = ticking_pair(&fx, "# Tasks\n\n- [ ] T019 first\n- [x] T020 second\n");
    let (tip_a, tip_b) = (fx.tip("feat/a"), fx.tip("feat/b"));

    let out = fx.finish(&["--rebase", "feat/a", "feat/b"]);

    assert_eq!(out.status.code(), Some(3), "{}", describe(&out));
    assert_restored(&fx, &b, &tip_b);
    assert_eq!(fx.tip("main"), tip_a, "the target does not include feat/b");
    assert!(
        text(&out.stdout).contains("feat/b: skipped: tests failed after rebase"),
        "{}",
        describe(&out)
    );
}
