//! `broker-agent-helper`: the root-side verdict verbs print the broker
//! sequence number of what they published, and `sweep.sh delivery` reports
//! whether an agent has read it — against a live broker, with the bundled
//! helpers installed into a throwaway repository.

#[path = "helpers/packages.rs"]
mod packages;

#[path = "helpers/script_cmd.rs"]
mod script_cmd;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::SystemTime;

use git_paw::broker::{BrokerHandle, BrokerState, start_broker};
use git_paw::config::BrokerConfig;
use git_paw::session::{Session, SessionMode, SessionStatus, save_session_in};
use tempfile::TempDir;

const CREDENTIAL: &str = "5ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7";

fn shell_tools_available() -> bool {
    ["bash", "curl", "git", "python3"]
        .iter()
        .all(|tool| which::which(tool).is_ok())
}

/// Starts a loopback broker holding [`CREDENTIAL`] on a free port.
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
        let state = BrokerState::new(None).with_authority(Some(CREDENTIAL.to_string()));
        match start_broker(&config, state, Vec::new()) {
            Ok(handle) => return (handle, format!("http://127.0.0.1:{port}"), port),
            Err(_) if attempts < 10 => attempts += 1,
            Err(e) => panic!("failed to start test broker: {e}"),
        }
    }
}

/// A throwaway repository wired to the broker on `port`, with the bundled
/// helpers under `.git-paw/scripts/`. Returns its canonical root.
fn fixture_repo(dir: &Path, port: u16) -> PathBuf {
    let run = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    };
    run(&["init", "-q", "--initial-branch=main"]);
    run(&["config", "user.email", "fixture@example.invalid"]);
    run(&["config", "user.name", "fixture"]);

    let paw = dir.join(".git-paw");
    fs::create_dir_all(paw.join("scripts")).expect("create .git-paw/scripts");
    fs::write(
        paw.join("config.toml"),
        format!("[broker]\nenabled = true\nport = {port}\nbind = \"127.0.0.1\"\n"),
    )
    .expect("write config.toml");
    packages::install_package("coordination", &paw.join("scripts"));
    packages::install_package("orchestrator", &paw.join("scripts"));
    fs::write(dir.join("seed.txt"), "seed\n").expect("write seed");
    run(&["add", "seed.txt"]);
    run(&["commit", "-q", "-m", "seed"]);
    git_paw::git::validate_repo(dir).expect("validate repo")
}

/// Saves the repository's session, carrying `credential`, under `home`.
fn save_session(home: &Path, repo: &Path, port: u16, credential: Option<&str>) {
    let dir = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/sessions")
    } else {
        home.join(".local/share/git-paw/sessions")
    };
    let session = Session {
        session_name: git_paw::domain::SessionName::from_recorded("paw-sweep-delivery".to_string()),
        repo_path: repo.to_path_buf(),
        project_name: "sweep-delivery".to_string(),
        created_at: SystemTime::UNIX_EPOCH,
        status: SessionStatus::Active,
        worktrees: Vec::new(),
        broker_port: Some(port),
        broker_bind: Some("127.0.0.1".to_string()),
        broker_log_path: None,
        mode: SessionMode::Bare,
        dashboard_pane: None,
        layout: None,
        broker_authority: credential.map(str::to_string),
        grid: None,
        orchestrator_invocations: Vec::new(),
        ..git_paw::session::test_support::session()
    };
    save_session_in(&session, &dir).expect("save session");
}

/// Runs `sweep.sh args` at `repo` with `HOME` at `home` and the built binary
/// first on `PATH`.
fn sweep(repo: &Path, home: &Path, args: &[&str]) -> Output {
    let bin_dir = Path::new(env!("CARGO_BIN_EXE_git-paw"))
        .parent()
        .expect("binary dir")
        .to_path_buf();
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    script_cmd::bash()
        .arg(".git-paw/scripts/sweep.sh")
        .args(args)
        .current_dir(repo)
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env("PATH", path)
        .output()
        .expect("run sweep.sh")
}

/// POSTs an `agent.status` for `agent` so it has an inbox.
fn register(url: &str, agent: &str) {
    let body = format!(
        r#"{{"type":"agent.status","agent_id":"{agent}","payload":{{"status":"working","modified_files":[]}}}}"#
    );
    let out = Command::new("curl")
        .args(["-sS", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST"])
        .arg(format!("{url}/publish"))
        .args(["-H", "Content-Type: application/json", "-d", &body])
        .output()
        .expect("curl");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "202");
}

fn combined(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Polls `agent`'s inbox from `since`, as a worker's `broker.sh poll` does.
fn poll(url: &str, agent: &str, since: u64) {
    let out = Command::new("curl")
        .args(["-sS", "-o", "/dev/null", "-w", "%{http_code}"])
        .arg(format!("{url}/messages/{agent}?since={since}"))
        .output()
        .expect("curl");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "200");
}

/// The highest `seq` in the broker's log.
fn last_logged_seq(url: &str) -> u64 {
    let out = Command::new("curl")
        .args(["-sS", &format!("{url}/log?since=0")])
        .output()
        .expect("curl");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("log is JSON");
    json["last_seq"].as_u64().expect("last_seq")
}

/// A session with the broker up, the helpers installed and `feat-xx`
/// registered.
struct Fixture {
    _handle: BrokerHandle,
    url: String,
    _tmp: TempDir,
    home: TempDir,
    repo: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let (handle, url, port) = spawn_broker();
        let tmp = TempDir::new().expect("repo");
        let home = TempDir::new().expect("home");
        let repo = fixture_repo(tmp.path(), port);
        save_session(home.path(), &repo, port, Some(CREDENTIAL));
        register(&url, "feat-xx");
        Self {
            _handle: handle,
            url,
            _tmp: tmp,
            home,
            repo,
        }
    }

    fn sweep(&self, args: &[&str]) -> Output {
        sweep(&self.repo, self.home.path(), args)
    }

    /// Sends rebase feedback to `feat-xx` and returns the seq its success
    /// line printed, checking it is the seq the broker logged it under.
    fn send_feedback(&self) -> u64 {
        let out = self.sweep(&["feedback-gate", "feat-xx", "testing", "rebase onto main"]);
        assert!(out.status.success(), "{}", combined(&out));
        let stdout = String::from_utf8_lossy(&out.stdout);
        let seq = last_logged_seq(&self.url);
        assert!(
            stdout.contains(&format!("seq {seq}")),
            "expected `seq {seq}` in: {stdout}"
        );
        seq
    }
}

/// Scenario: feedback-gate prints the seq the broker logged the message under.
#[test]
fn feedback_gate_prints_the_seq() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let fx = Fixture::new();
    fx.send_feedback();
}

/// `verified` prints the seq of the verdict it published.
#[test]
fn verified_prints_the_seq() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let fx = Fixture::new();
    let out = fx.sweep(&["verified", "--sha", "abc123", "feat-xx", "all gates green"]);
    assert!(out.status.success(), "{}", combined(&out));
    let seq = last_logged_seq(&fx.url);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(&format!("seq {seq}")),
        "{}",
        combined(&out)
    );
}

/// `freeze` prints the seq of the `orchestrator.freeze` it published.
#[test]
fn freeze_prints_the_seq() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let fx = Fixture::new();
    // Inside a temp dir the fixture owns, so it is removed with it.
    let worktree = fx.home.path().join("wt-feat-xx");
    let status = Command::new("git")
        .args(["worktree", "add", "-q", "-b", "feat/xx"])
        .arg(&worktree)
        .current_dir(&fx.repo)
        .status()
        .expect("git worktree add");
    assert!(status.success(), "git worktree add failed");

    let out = fx.sweep(&["freeze", "feat-xx"]);
    assert!(out.status.success(), "{}", combined(&out));
    let seq = last_logged_seq(&fx.url);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(&format!("seq {seq}")),
        "{}",
        combined(&out)
    );
}

/// Against a broker that predates read cursors — its `/status` rows carry no
/// `read_through` — delivery answers `unknown` and exits 1 rather than
/// guessing.
#[test]
fn delivery_against_a_broker_without_read_cursors_is_unknown() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let fx = Fixture::new();
    // A loopback server answering `/status` with an older broker's body.
    let docroot = TempDir::new().expect("docroot");
    fs::write(
        docroot.path().join("status"),
        r#"{"git_paw":true,"version":"0.20.0","schema_version":1,"agents":[{"agent_id":"feat-xx","status":"working"}]}"#,
    )
    .expect("write status");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut server = Command::new("python3")
        .args([
            "-m",
            "http.server",
            &port.to_string(),
            "--bind",
            "127.0.0.1",
        ])
        .current_dir(docroot.path())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("start http.server");
    let old_url = format!("http://127.0.0.1:{port}");
    let ready = (0..50).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        Command::new("curl")
            .args(["-sf", &format!("{old_url}/status")])
            .output()
            .is_ok_and(|o| o.status.success())
    });
    assert!(ready, "old-broker stand-in did not start");

    let out = sweep_with_env(&fx, &["delivery", "feat-xx", "1"], &old_url);
    let _ = server.kill();
    let _ = server.wait();
    assert_eq!(out.status.code(), Some(1), "{}", combined(&out));
    assert!(
        String::from_utf8_lossy(&out.stdout).starts_with("unknown:"),
        "{}",
        combined(&out)
    );
}

/// [`Fixture::sweep`] with `GIT_PAW_BROKER_URL` pointing at `url`.
fn sweep_with_env(fx: &Fixture, args: &[&str], url: &str) -> Output {
    let bin_dir = Path::new(env!("CARGO_BIN_EXE_git-paw"))
        .parent()
        .expect("binary dir")
        .to_path_buf();
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    script_cmd::bash()
        .arg(".git-paw/scripts/sweep.sh")
        .args(args)
        .current_dir(&fx.repo)
        .env("HOME", fx.home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env("GIT_PAW_BROKER_URL", url)
        .env("PATH", path)
        .output()
        .expect("run sweep.sh")
}

/// A worker's publish prints nothing: the broker's `{"seq": N}` body is not
/// for the agent.
#[test]
fn a_worker_publish_prints_no_response_body() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let fx = Fixture::new();
    let out = script_cmd::bash()
        .arg(".git-paw/scripts/broker.sh")
        .args(["--agent", "feat-xx", "status", "working on it"])
        .current_dir(&fx.repo)
        .env("GIT_PAW_BROKER_URL", &fx.url)
        .output()
        .expect("run broker.sh");
    assert!(out.status.success(), "{}", combined(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "",
        "{}",
        combined(&out)
    );
}

/// `answer` and `conflict-ack` print the seq of each message they publish.
#[test]
fn answer_and_conflict_ack_print_their_seqs() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let fx = Fixture::new();
    register(&fx.url, "feat-yy");

    let out = fx.sweep(&["answer", "feat-xx", "use the shared helper"]);
    assert!(out.status.success(), "{}", combined(&out));
    let seq = last_logged_seq(&fx.url);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(&format!("seq {seq}")),
        "{}",
        combined(&out)
    );

    let out = fx.sweep(&["conflict-ack", "feat-xx", "feat-yy", "src/lib.rs"]);
    assert!(out.status.success(), "{}", combined(&out));
    let last = last_logged_seq(&fx.url);
    let stdout = String::from_utf8_lossy(&out.stdout);
    for seq in [last - 1, last] {
        assert!(stdout.contains(&format!("seq {seq}")), "{stdout}");
    }
}

/// Scenarios: Unread feedback is reported (exit 1); read feedback is
/// reported (exit 0).
#[test]
fn delivery_reports_unread_then_read() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let fx = Fixture::new();
    let seq = fx.send_feedback();
    poll(&fx.url, "feat-xx", seq - 1);

    let out = fx.sweep(&["delivery", "feat-xx", &seq.to_string()]);
    assert_eq!(out.status.code(), Some(1), "{}", combined(&out));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "unread");

    poll(&fx.url, "feat-xx", seq);

    let out = fx.sweep(&["delivery", "feat-xx", &seq.to_string()]);
    assert_eq!(out.status.code(), Some(0), "{}", combined(&out));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "read");
}

/// Without a seq, delivery lists each unread orchestrator message with its
/// seq and age (exit 1), and prints `read` once there are none (exit 0).
#[test]
fn delivery_without_a_seq_lists_the_unread_messages() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let fx = Fixture::new();
    let seq = fx.send_feedback();

    let out = fx.sweep(&["delivery", "feat-xx"]);
    assert_eq!(out.status.code(), Some(1), "{}", combined(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout
            .lines()
            .any(|l| l.starts_with(&format!("seq {seq} age "))),
        "{stdout}"
    );

    poll(&fx.url, "feat-xx", seq);
    let out = fx.sweep(&["delivery", "feat-xx"]);
    assert_eq!(out.status.code(), Some(0), "{}", combined(&out));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "read");
}

/// An agent `/status` does not list cannot be confirmed as having read
/// anything.
#[test]
fn delivery_for_an_unknown_agent_is_not_read() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let fx = Fixture::new();
    let out = fx.sweep(&["delivery", "feat-nobody", "1"]);
    assert_eq!(out.status.code(), Some(1), "{}", combined(&out));
    assert!(
        String::from_utf8_lossy(&out.stdout).starts_with("unknown:"),
        "{}",
        combined(&out)
    );
}

/// What a `sweep.sh` run under a stubbed `git paw __send` did.
struct StubbedRun {
    out: Output,
    /// Each text `__send` was handed, one per line; empty when it never ran.
    sent: String,
}

impl Fixture {
    /// Runs `sweep.sh args` with a `git` stub first on `PATH`: `git paw
    /// __send` records its stdin and answers `line` with exit status `exit`;
    /// with `no_authority`, `git paw __authority` fails as outside a session.
    /// Every other git call reaches the real git (and the built git-paw).
    fn sweep_stubbed(
        &self,
        args: &[&str],
        line: &str,
        exit: i32,
        no_authority: bool,
    ) -> StubbedRun {
        use std::os::unix::fs::PermissionsExt as _;
        let stub_dir = self.home.path().join("stub-bin");
        fs::create_dir_all(&stub_dir).expect("mk stub dir");
        let real_git = which::which("git").expect("git on PATH");
        let stub = stub_dir.join("git");
        fs::write(
            &stub,
            format!(
                "#!/usr/bin/env bash\n\
                 if [[ \"$1\" == paw && \"$2\" == __send ]]; then\n\
                 \x20 cat >> \"$STUB_SENT\"; echo >> \"$STUB_SENT\"\n\
                 \x20 echo \"$STUB_LINE\"; exit \"$STUB_EXIT\"\n\
                 fi\n\
                 if [[ \"$1\" == paw && \"$2\" == __authority && -n \"$STUB_NO_AUTHORITY\" ]]; then exit 1; fi\n\
                 exec {} \"$@\"\n",
                real_git.display()
            ),
        )
        .expect("write stub");
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).expect("chmod stub");
        let sent = self.home.path().join("sent");
        let _ = fs::remove_file(&sent);
        let bin_dir = Path::new(env!("CARGO_BIN_EXE_git-paw"))
            .parent()
            .expect("binary dir")
            .to_path_buf();
        let path = format!(
            "{}:{}:{}",
            stub_dir.display(),
            bin_dir.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let out = script_cmd::bash()
            .arg(".git-paw/scripts/sweep.sh")
            .args(args)
            .current_dir(&self.repo)
            .env("HOME", self.home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("PATH", path)
            .env("STUB_SENT", &sent)
            .env("STUB_LINE", line)
            .env("STUB_EXIT", exit.to_string())
            .env("STUB_NO_AUTHORITY", if no_authority { "1" } else { "" })
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run sweep.sh");
        StubbedRun {
            out,
            sent: fs::read_to_string(&sent).unwrap_or_default(),
        }
    }

    /// The `pane_delivered` seqs `/status` lists for `agent`.
    fn pane_delivered(&self, agent: &str) -> Vec<u64> {
        let out = Command::new("curl")
            .args(["-sS", &format!("{}/status", self.url)])
            .output()
            .expect("curl");
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("status is JSON");
        json["agents"]
            .as_array()
            .expect("agents")
            .iter()
            .find(|row| row["agent_id"] == agent)
            .and_then(|row| row["pane_delivered"].as_array())
            .map(|seqs| seqs.iter().filter_map(serde_json::Value::as_u64).collect())
            .unwrap_or_default()
    }
}

const TELL_FEEDBACK: [&str; 5] = [
    "feedback-gate",
    "--tell",
    "feat-xx",
    "testing",
    "rebase onto main",
];

/// Scenarios: Delivered feedback is recorded as pane-delivered; pane-delivered
/// feedback is reported as `delivered (pane)`, alone and in the list.
#[test]
fn feedback_gate_tell_records_delivered_feedback_as_pane_delivered() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let fx = Fixture::new();
    let run = fx.sweep_stubbed(&TELL_FEEDBACK, "delivered", 0, false);
    assert_eq!(run.out.status.code(), Some(0), "{}", combined(&run.out));
    let seq = last_logged_seq(&fx.url);
    let stdout = String::from_utf8_lossy(&run.out.stdout);
    assert!(stdout.contains(&format!("seq {seq}")), "{stdout}");
    assert!(stdout.lines().any(|l| l == "delivered"), "{stdout}");
    assert_eq!(run.sent.trim(), "[testing] rebase onto main");
    assert_eq!(fx.pane_delivered("feat-xx"), vec![seq]);

    let out = fx.sweep(&["delivery", "feat-xx", &seq.to_string()]);
    assert_eq!(out.status.code(), Some(0), "{}", combined(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "delivered (pane)"
    );

    let out = fx.sweep(&["delivery", "feat-xx"]);
    assert_eq!(out.status.code(), Some(0), "{}", combined(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("seq {seq} delivered (pane)")
    );
}

/// Scenario: Wedged typing records nothing — and neither do refused typing
/// nor a failing `__send`; each exits with the status `tell` gives.
#[test]
fn feedback_gate_tell_records_nothing_unless_delivered() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let fx = Fixture::new();
    for (line, exit, want) in [
        ("wedged", 2, 2),
        ("refused: a permission prompt is live", 3, 3),
        ("boom", 1, 4),
    ] {
        let run = fx.sweep_stubbed(&TELL_FEEDBACK, line, exit, false);
        assert_eq!(
            run.out.status.code(),
            Some(want),
            "{line}: {}",
            combined(&run.out)
        );
        assert!(!run.sent.is_empty(), "{line}: __send never ran");
        assert!(fx.pane_delivered("feat-xx").is_empty(), "{line}");
    }
    let out = fx.sweep(&["delivery", "feat-xx", &last_logged_seq(&fx.url).to_string()]);
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "unread");
}

/// Scenario: A failed publish types nothing.
#[test]
fn feedback_gate_tell_types_nothing_when_the_publish_fails() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let fx = Fixture::new();
    let run = fx.sweep_stubbed(&TELL_FEEDBACK, "delivered", 0, true);
    assert_ne!(run.out.status.code(), Some(0), "{}", combined(&run.out));
    assert!(run.sent.is_empty(), "__send ran: {}", run.sent);
}

/// Scenario: A plain tell records nothing.
#[test]
fn a_plain_tell_records_nothing() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let fx = Fixture::new();
    let seq = fx.send_feedback();
    let run = fx.sweep_stubbed(
        &["tell", "feat-xx", "poll your inbox"],
        "delivered",
        0,
        false,
    );
    assert_eq!(run.out.status.code(), Some(0), "{}", combined(&run.out));
    assert!(fx.pane_delivered("feat-xx").is_empty());
    let out = fx.sweep(&["delivery", "feat-xx", &seq.to_string()]);
    assert_eq!(out.status.code(), Some(1), "{}", combined(&out));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "unread");
}
