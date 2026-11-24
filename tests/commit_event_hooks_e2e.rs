//! Commit-event hooks against real git and a real broker: a rebase publishes
//! one `rewritten` event instead of one `committed` per replayed commit, the
//! commit event lists exactly the commit's files and SHA, and an orchestrator
//! commit publishes nothing.

use std::path::Path;
use std::process::Command;

use git_paw::broker::messages::{ArtifactPayload, BrokerMessage};
use serial_test::serial;

mod helpers;
use helpers::*;

const AGENT: &str = "feat-hooks";

fn pick_broker_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("read local addr")
        .port()
}

fn spawn_test_broker() -> (git_paw::broker::BrokerHandle, String) {
    for _ in 0..10 {
        let config = git_paw::config::BrokerConfig {
            enabled: true,
            port: Some(pick_broker_port()),
            bind: "127.0.0.1".to_string(),
            ..Default::default()
        };
        if let Ok(handle) = git_paw::broker::start_broker(
            &config,
            git_paw::broker::BrokerState::new(None),
            Vec::new(),
        ) {
            return (handle, config.url());
        }
    }
    panic!("failed to start test broker");
}

/// Runs git in `dir` without an inherited actor marker, asserting success.
fn git(dir: &Path, args: &[&str]) -> String {
    git_with_env(dir, args, &[])
}

fn git_with_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .env_remove("GIT_PAW_ACTOR")
        .env("GIT_EDITOR", "true")
        .args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit_file(dir: &Path, name: &str, body: &str) {
    std::fs::write(dir.join(name), body).expect("write file");
    git(dir, &["add", name]);
    git(dir, &["commit", "-q", "-m", name]);
}

/// Every artifact the test agent has published so far. The hooks publish
/// with a blocking `curl`, so the log is complete once git returns.
fn artifacts(handle: &git_paw::broker::BrokerHandle) -> Vec<ArtifactPayload> {
    handle
        .state
        .read()
        .message_log
        .iter()
        .filter_map(|(_, _, msg)| match msg {
            BrokerMessage::Artifact { agent_id, payload } if agent_id == AGENT => {
                Some(payload.clone())
            }
            _ => None,
        })
        .collect()
}

fn with_status<'a>(all: &'a [ArtifactPayload], status: &str) -> Vec<&'a ArtifactPayload> {
    all.iter().filter(|a| a.status == status).collect()
}

/// A repo with the hooks installed for [`AGENT`], or `None` without curl.
fn hooked_repo() -> Option<(TestRepo, git_paw::broker::BrokerHandle)> {
    if which::which("curl").is_err() {
        eprintln!("skipping: curl not available on PATH");
        return None;
    }
    let tr = setup_test_repo();
    let (handle, url) = spawn_test_broker();
    git_paw::agents::install_git_hooks(tr.path(), &url, AGENT, "", true).expect("install hooks");
    Some((tr, handle))
}

#[test]
#[serial]
fn a_27_commit_rebase_publishes_one_rewritten_and_no_committed() {
    let Some((tr, handle)) = hooked_repo() else {
        return;
    };
    let dir = tr.path();
    git(dir, &["checkout", "-q", "-b", "feat/hooks"]);
    for i in 0..27 {
        commit_file(dir, &format!("f{i}.txt"), "x");
    }
    git(dir, &["checkout", "-q", "main"]);
    commit_file(dir, "base.txt", "base");
    git(dir, &["checkout", "-q", "feat/hooks"]);
    let before = artifacts(&handle).len();

    git(dir, &["rebase", "-q", "main"]);

    let after = artifacts(&handle);
    let during = &after[before..];
    assert!(
        with_status(during, "committed").is_empty(),
        "a rebase must publish no committed artifact, got {during:?}"
    );
    let rewritten = with_status(during, "rewritten");
    assert_eq!(
        rewritten.len(),
        1,
        "exactly one rewritten event: {during:?}"
    );
    let head = git(dir, &["rev-parse", "HEAD"]);
    assert_eq!(rewritten[0].sha.as_deref(), Some(head.as_str()));
    for i in 0..27 {
        let name = format!("f{i}.txt");
        assert!(
            rewritten[0].modified_files.contains(&name),
            "rewritten files must include {name}: {:?}",
            rewritten[0].modified_files
        );
    }
    assert!(
        !rewritten[0]
            .modified_files
            .contains(&"base.txt".to_string()),
        "the base's own commit was not rewritten"
    );
}

#[test]
#[serial]
fn an_amend_publishes_a_committed_artifact_and_no_rewritten() {
    let Some((tr, handle)) = hooked_repo() else {
        return;
    };
    let dir = tr.path();
    commit_file(dir, "a.txt", "1");
    let before = artifacts(&handle).len();

    std::fs::write(dir.join("a.txt"), "2").unwrap();
    git(dir, &["add", "a.txt"]);
    git(dir, &["commit", "-q", "--amend", "--no-edit"]);

    let after = artifacts(&handle);
    let during = &after[before..];
    assert_eq!(with_status(during, "committed").len(), 1, "{during:?}");
    assert!(with_status(during, "rewritten").is_empty(), "{during:?}");
}

#[test]
#[serial]
fn a_commit_lists_only_its_files_and_its_sha() {
    let Some((tr, handle)) = hooked_repo() else {
        return;
    };
    let dir = tr.path();
    commit_file(dir, "b.rs", "old");
    std::fs::write(dir.join("a.rs"), "staged").unwrap();
    std::fs::write(dir.join("b.rs"), "unstaged edit").unwrap();
    git(dir, &["add", "a.rs"]);
    git(dir, &["commit", "-q", "-m", "a"]);

    let last = artifacts(&handle).pop().expect("an artifact");
    assert_eq!(last.status, "committed");
    assert_eq!(last.modified_files, vec!["a.rs".to_string()]);
    assert_eq!(
        last.sha.as_deref(),
        Some(git(dir, &["rev-parse", "HEAD"]).as_str())
    );
}

#[test]
#[serial]
fn a_root_commit_lists_its_files() {
    let Some((tr, handle)) = hooked_repo() else {
        return;
    };
    let dir = tr.path();
    git(dir, &["checkout", "-q", "--orphan", "fresh"]);
    git(dir, &["rm", "-rq", "--cached", "."]);
    std::fs::remove_file(dir.join("README.md")).unwrap();
    std::fs::write(dir.join("README.md"), "# fresh").unwrap();
    git(dir, &["add", "README.md"]);
    git(dir, &["commit", "-q", "-m", "root"]);

    let last = artifacts(&handle).pop().expect("an artifact");
    assert!(
        last.modified_files.contains(&"README.md".to_string()),
        "{last:?}"
    );
}

#[test]
#[serial]
fn the_orchestrator_actor_publishes_nothing() {
    let Some((tr, handle)) = hooked_repo() else {
        return;
    };
    let dir = tr.path();
    let actor = [("GIT_PAW_ACTOR", "orchestrator")];
    git(dir, &["checkout", "-q", "-b", "feat/hooks"]);
    std::fs::write(dir.join("o.txt"), "o").unwrap();
    git(dir, &["add", "o.txt"]);
    git_with_env(dir, &["commit", "-q", "-m", "o"], &actor);
    git(dir, &["checkout", "-q", "main"]);
    commit_file(dir, "base.txt", "base");
    git(dir, &["checkout", "-q", "feat/hooks"]);
    let before = artifacts(&handle).len();

    git_with_env(dir, &["rebase", "-q", "main"], &actor);

    let published: Vec<_> = artifacts(&handle)
        .into_iter()
        .filter(|a| a.modified_files.contains(&"o.txt".to_string()))
        .collect();
    assert!(published.is_empty(), "{published:?}");
    assert_eq!(
        artifacts(&handle).len(),
        before,
        "the rebase published nothing"
    );
}

#[test]
#[serial]
fn an_existing_user_post_rewrite_hook_is_preserved() {
    let tr = setup_test_repo();
    let hook = tr.path().join(".git").join("hooks").join("post-rewrite");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho user-rewrite-hook\n").unwrap();

    git_paw::agents::install_git_hooks(tr.path(), "http://127.0.0.1:1", AGENT, "", true)
        .expect("install hooks");

    let body = std::fs::read_to_string(&hook).unwrap();
    assert!(body.contains("echo user-rewrite-hook"), "{body}");
    let start = body
        .find("# >>> git-paw managed hook >>>")
        .expect("start marker");
    let end = body
        .find("# <<< git-paw managed hook <<<")
        .expect("end marker");
    assert!(
        start < end && body[start..end].contains("rewritten"),
        "{body}"
    );

    git_paw::agents::remove_post_rewrite_hook(tr.path()).expect("remove block");
    let body = std::fs::read_to_string(&hook).unwrap();
    assert!(body.contains("echo user-rewrite-hook"), "{body}");
    assert!(!body.contains("git-paw managed hook"), "{body}");
}

#[test]
#[serial]
fn a_user_hook_under_set_u_still_publishes() {
    if which::which("curl").is_err() {
        eprintln!("skipping: curl not available on PATH");
        return;
    }
    let tr = setup_test_repo();
    let (handle, url) = spawn_test_broker();
    let hooks = tr.path().join(".git").join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(hooks.join("post-commit"), "#!/bin/sh\nset -u\n").unwrap();
    git_paw::agents::install_git_hooks(tr.path(), &url, AGENT, "", true).expect("install hooks");

    commit_file(tr.path(), "u.txt", "u");

    let last = artifacts(&handle)
        .pop()
        .expect("an artifact despite set -u");
    assert_eq!(last.modified_files, vec!["u.txt".to_string()]);
}

#[test]
#[serial]
fn a_merge_commit_lists_its_changes_against_the_first_parent() {
    let Some((tr, handle)) = hooked_repo() else {
        return;
    };
    let dir = tr.path();
    // A conflicted merge is concluded with `git commit`, which runs
    // post-commit (a clean `git merge` runs post-merge instead).
    git(dir, &["checkout", "-q", "-b", "side"]);
    commit_file(dir, "side.txt", "s");
    commit_file(dir, "shared.txt", "side");
    git(dir, &["checkout", "-q", "main"]);
    commit_file(dir, "shared.txt", "main");
    let merge = Command::new("git")
        .current_dir(dir)
        .args(["merge", "-q", "--no-edit", "side"])
        .output()
        .expect("run git merge");
    assert!(!merge.status.success(), "precondition: the merge conflicts");
    commit_file(dir, "shared.txt", "resolved");

    let last = artifacts(&handle).pop().expect("an artifact");
    let mut files = last.modified_files.clone();
    files.sort();
    assert_eq!(
        files,
        vec!["shared.txt".to_string(), "side.txt".to_string()]
    );
}

#[test]
#[serial]
fn the_push_guard_still_runs_under_a_user_hooks_set_u() {
    let tr = setup_test_repo();
    let remote = tr.path().parent().unwrap().join("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare"]);
    git(
        tr.path(),
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    let hooks = tr.path().join(".git").join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(hooks.join("pre-push"), "#!/bin/sh\nset -u\n").unwrap();
    git_paw::agents::install_git_hooks(tr.path(), "http://127.0.0.1:1", AGENT, "", true)
        .expect("install hooks");

    let out = Command::new("git")
        .current_dir(tr.path())
        .env_remove("GIT_DIR")
        .args(["push", "-q", "origin", "main"])
        .output()
        .expect("run git push");

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "an agent push is refused");
    assert!(stderr.contains("git-paw agents must not push"), "{stderr}");
}
