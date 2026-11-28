//! Integration tests for `[worktree.shared_deps]` (`worktree-shared-dep-cache`).
//!
//! Covers the spec requirements:
//!
//! - *Declared repo-local caches are shared into each worktree by symlink* — a
//!   declared, gitignored cache is linked before `on_create`, a missing
//!   main-tree directory is created empty, and an absent table changes nothing.
//! - *Shared-cache entries never reach tracked files or build output* — build
//!   output, tracked content, escaping paths and existing paths are skipped with
//!   a warning and nothing is replaced.
//! - *Worktree teardown never deletes a shared cache* — `git paw remove` and
//!   `git paw purge --force` leave the main tree's cache byte-identical.
//! - *Shared caches are declared explicitly* — only `links` entries are shared.
//!
//! Every test runs against a real repository and real worktrees, so the git
//! probes and the symlinks are the ones a consumer would get.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::time::Duration;

use assert_cmd::Command;
use serial_test::serial;
use tempfile::TempDir;

use git_paw::config::{WorktreeConfig, WorktreeHooksConfig, WorktreeSharedDepsConfig};
use git_paw::git;
use git_paw::worktree_provision::provision_worktree;

mod helpers;

struct Sandbox {
    _dir: TempDir,
    repo: PathBuf,
}

fn run_git(dir: &Path, args: &[&str]) {
    let output = StdCommand::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run git command");
    assert!(
        output.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A repo at `<sandbox>/repo` ignoring `cache/`, with a tracked `vendor/`.
fn sandbox_repo() -> Sandbox {
    let dir = TempDir::new().expect("create temp dir");
    // Canonical, so link targets compare equal on macOS (`/var` -> `/private/var`).
    let repo = fs::canonicalize(dir.path()).unwrap().join("repo");
    fs::create_dir_all(repo.join("vendor")).expect("create repo dirs");

    run_git(&repo, &["init", "-q", "-b", "main"]);
    run_git(&repo, &["config", "user.email", "test@test.com"]);
    run_git(&repo, &["config", "user.name", "Test"]);
    fs::write(
        repo.join(".gitignore"),
        "cache/\nnode_modules/\ntarget/\nshared/\n.dironly/\n.wheels\n",
    )
    .unwrap();
    fs::write(repo.join("vendor/lib.txt"), "tracked").unwrap();
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-q", "-m", "initial"]);
    // Ignored only after the commit, so `vendor/` passes the ignore check and
    // the tracked-file rule is what refuses it.
    fs::write(repo.join(".git/info/exclude"), "vendor/\n").unwrap();

    Sandbox { _dir: dir, repo }
}

fn create_worktree(repo: &Path, branch: &str) -> PathBuf {
    git::create_worktree(
        repo,
        branch,
        false,
        git_paw::config::WorktreePlacement::Sibling,
    )
    .expect("create worktree")
    .path
}

fn shared(links: &[&str]) -> WorktreeConfig {
    WorktreeConfig {
        shared_deps: Some(WorktreeSharedDepsConfig {
            links: links.iter().map(|l| (*l).to_string()).collect(),
        }),
        ..WorktreeConfig::default()
    }
}

fn populate_cache(repo: &Path, files: usize) -> PathBuf {
    let cache = repo.join("cache/pkgs");
    fs::create_dir_all(&cache).unwrap();
    for i in 0..files {
        fs::write(cache.join(format!("pkg-{i}.tar")), format!("archive {i}")).unwrap();
    }
    cache
}

/// Every file under `dir` with its bytes, sorted — a byte-level snapshot.
fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).unwrap().flatten() {
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                stack.push(path);
            } else {
                out.push((path.clone(), fs::read(&path).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// Every path in the worktree, `.git` excluded, sorted.
fn listing(worktree: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![worktree.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).unwrap().flatten() {
            let path = entry.path();
            if path.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            if entry.file_type().unwrap().is_dir() {
                stack.push(path.clone());
            }
            out.push(path.strip_prefix(worktree).unwrap().to_path_buf());
        }
    }
    out.sort();
    out
}

// --- Scenario: Declared cache is linked ---

#[test]
fn a_declared_gitignored_cache_is_linked_before_on_create() {
    let sb = sandbox_repo();
    let cache = populate_cache(&sb.repo, 3);
    let worktree = create_worktree(&sb.repo, "feat/linked");
    let mut config = shared(&["cache/pkgs"]);
    config.hooks = Some(WorktreeHooksConfig {
        on_create: Some("readlink cache/pkgs > seen-by-hook.txt".to_string()),
        on_remove: None,
    });

    let result = provision_worktree(&sb.repo, &worktree, "feat/linked", &config, 0).unwrap();

    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    let link = worktree.join("cache/pkgs");
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::canonicalize(&link).unwrap(), cache);
    assert_eq!(
        fs::read_to_string(worktree.join("seen-by-hook.txt"))
            .unwrap()
            .trim(),
        cache.to_string_lossy(),
        "the link must exist before on_create runs"
    );
}

// --- Scenario: Missing main-tree cache is created empty ---

#[test]
fn a_missing_main_tree_cache_is_created_empty_and_linked() {
    let sb = sandbox_repo();
    let worktree = create_worktree(&sb.repo, "feat/empty");

    let result = provision_worktree(
        &sb.repo,
        &worktree,
        "feat/empty",
        &shared(&["cache/pkgs"]),
        0,
    )
    .unwrap();

    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    let main = sb.repo.join("cache/pkgs");
    assert!(main.is_dir());
    assert_eq!(fs::read_dir(&main).unwrap().count(), 0);
    assert_eq!(fs::canonicalize(worktree.join("cache/pkgs")).unwrap(), main);
}

// --- Scenario: Absent table changes nothing ---

#[test]
fn an_absent_table_creates_no_link_and_leaves_the_worktree_unchanged() {
    let sb = sandbox_repo();
    populate_cache(&sb.repo, 2);
    let worktree = create_worktree(&sb.repo, "feat/plain");
    let before = listing(&worktree);

    let result = provision_worktree(
        &sb.repo,
        &worktree,
        "feat/plain",
        &WorktreeConfig::default(),
        0,
    )
    .unwrap();

    assert!(result.warnings.is_empty());
    assert_eq!(listing(&worktree), before);
}

// --- Scenarios: Only declared links are shared / No links, no entries ---

#[test]
fn only_declared_links_are_shared_and_no_links_shares_nothing() {
    let sb = sandbox_repo();
    populate_cache(&sb.repo, 1);
    fs::create_dir_all(sb.repo.join("cache/other")).unwrap();

    let worktree = create_worktree(&sb.repo, "feat/declared");
    provision_worktree(
        &sb.repo,
        &worktree,
        "feat/declared",
        &shared(&["cache/pkgs"]),
        0,
    )
    .unwrap();
    assert!(worktree.join("cache/pkgs").is_symlink());
    assert!(fs::symlink_metadata(worktree.join("cache/other")).is_err());

    let bare = create_worktree(&sb.repo, "feat/no-links");
    let before = listing(&bare);
    let result = provision_worktree(&sb.repo, &bare, "feat/no-links", &shared(&[]), 0).unwrap();
    assert!(result.warnings.is_empty());
    assert_eq!(
        listing(&bare),
        before,
        "a table with no links links nothing"
    );
}

// --- Scenarios: Build output / tracked content / escaping path / existing path ---

#[test]
fn unsafe_entries_are_skipped_with_a_warning_and_nothing_is_replaced() {
    let sb = sandbox_repo();
    fs::create_dir_all(sb.repo.join("node_modules/pkg")).unwrap();
    fs::create_dir_all(sb.repo.join("target/debug")).unwrap();
    let shared_outside = sb.repo.parent().unwrap().join("shared");
    fs::create_dir_all(&shared_outside).unwrap();
    populate_cache(&sb.repo, 1);
    let worktree = create_worktree(&sb.repo, "feat/refusals");
    // An earlier step already made the entry a directory in the worktree.
    fs::create_dir_all(worktree.join("cache/pkgs")).unwrap();
    fs::write(worktree.join("cache/pkgs/local.txt"), "mine").unwrap();
    let vendor_before = snapshot(&worktree.join("vendor"));

    let entries = [
        ("node_modules", "build or install output"),
        ("target/debug", "build or install output"),
        ("vendor", "tracked files"),
        ("../shared", "inside the repository"),
        ("cache/pkgs", "already exists"),
    ];
    let config = shared(&entries.map(|(e, _)| e));
    let result = provision_worktree(&sb.repo, &worktree, "feat/refusals", &config, 0).unwrap();

    assert_eq!(
        result.warnings.len(),
        entries.len(),
        "{:?}",
        result.warnings
    );
    for ((entry, reason), warning) in entries.iter().zip(&result.warnings) {
        assert!(
            warning.contains(&format!("'{entry}'")) && warning.contains(reason),
            "{entry}: expected {reason:?} in {warning:?}"
        );
    }
    for path in ["node_modules", "target", "../shared"] {
        assert!(
            fs::symlink_metadata(worktree.join(path)).is_err() || !worktree.join(path).is_symlink(),
            "{path} must not be linked"
        );
    }
    assert!(!worktree.join("vendor").is_symlink());
    assert_eq!(snapshot(&worktree.join("vendor")), vendor_before);
    assert!(!worktree.join("cache/pkgs").is_symlink());
    assert_eq!(
        fs::read_to_string(worktree.join("cache/pkgs/local.txt")).unwrap(),
        "mine"
    );
}

// --- Scenario: Removing a worktree keeps the cache ---

fn write_idle_cli(bin_dir: &Path, name: &str) {
    use std::os::unix::fs::PermissionsExt;
    let script = bin_dir.join(name);
    fs::write(&script, "#!/bin/sh\nexec sleep 60\n").expect("write stub cli");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod stub cli");
}

fn tmux_available() -> bool {
    StdCommand::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Starts a one-agent session sharing `cache/pkgs` (10 files), tears it down
/// with `teardown` args, and asserts the worktree is gone and the main tree's
/// cache is byte-identical. Skips when tmux is unavailable.
fn start_then_teardown_keeps_the_cache(teardown: &[&str]) {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let tr = helpers::setup_test_repo();
    let repo = tr.path();
    fs::write(repo.join(".git/info/exclude"), "cache/\n").unwrap();
    let cache = populate_cache(repo, 10);
    let before = snapshot(&cache);
    let markers = TempDir::new().expect("marker tempdir");
    let marker = markers.path().join("link-at-on-remove.txt");

    let tmux_env = helpers::tmux_test_env();
    let _proc_env = tmux_env.apply_to_process();
    let bin_dir = TempDir::new().expect("bin tempdir");
    let home = TempDir::new().expect("home tempdir");
    write_idle_cli(bin_dir.path(), "idleprobe");
    let path_var = format!(
        "{}:{}",
        bin_dir.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    fs::create_dir_all(repo.join(".git-paw")).unwrap();
    fs::write(
        repo.join(".git-paw/config.toml"),
        format!(
            "default_cli = \"idleprobe\"\n\
             [clis.idleprobe]\n\
             command = \"idleprobe\"\n\
             [worktree.hooks]\n\
             on_remove = \"if test -L cache/pkgs; then echo present; else echo gone; fi > {}\"\n\
             [worktree.shared_deps]\n\
             links = [\"cache/pkgs\"]\n",
            marker.display()
        ),
    )
    .unwrap();

    let run = |args: &[&str]| {
        let mut cmd = Command::cargo_bin("git-paw").expect("binary exists");
        tmux_env.apply_assert(&mut cmd);
        let out = cmd
            .current_dir(repo)
            .env("PATH", &path_var)
            .env("HOME", home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .args(args)
            .timeout(Duration::from_secs(30))
            .output()
            .expect("run git-paw");
        assert!(
            out.status.success(),
            "git-paw {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };

    // `teardown-b` keeps the session open for `remove teardown-a`.
    run(&[
        "start",
        "--branches",
        "teardown-a,teardown-b",
        "--cli",
        "idleprobe",
    ]);
    let worktree = repo
        .parent()
        .expect("repo parent")
        .join(git::worktree_dir_name(
            &git::project_name(repo),
            "teardown-a",
        ));
    assert!(
        worktree.join("cache/pkgs").is_symlink(),
        "start must link the declared cache"
    );

    run(teardown);

    assert!(!worktree.exists(), "the worktree must be removed");
    assert_eq!(
        fs::read_to_string(&marker).unwrap().trim(),
        "gone",
        "the link must be removed before the on_remove hook runs"
    );
    assert_eq!(snapshot(&cache).len(), 10);
    assert_eq!(
        snapshot(&cache),
        before,
        "the shared cache must be unchanged"
    );
}

#[test]
#[serial]
fn git_paw_remove_keeps_the_shared_cache() {
    start_then_teardown_keeps_the_cache(&["remove", "teardown-a"]);
}

#[test]
#[serial]
fn git_paw_purge_force_keeps_the_shared_cache() {
    start_then_teardown_keeps_the_cache(&["purge", "--force"]);
}

// --- Review round 1: links stay invisible to git, stay inside the main tree,
// and target the main worktree ---

fn git_status(dir: &Path) -> String {
    let out = StdCommand::new("git")
        .current_dir(dir)
        .args(["status", "--porcelain"])
        .output()
        .expect("git status");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn a_directory_only_ignore_pattern_is_refused_and_a_plain_one_is_linked_invisibly() {
    let sb = sandbox_repo();
    fs::create_dir_all(sb.repo.join(".dironly")).unwrap();
    fs::create_dir_all(sb.repo.join(".wheels")).unwrap();
    let worktree = create_worktree(&sb.repo, "feat/patterns");

    let result = provision_worktree(
        &sb.repo,
        &worktree,
        "feat/patterns",
        &shared(&[".dironly", ".wheels"]),
        0,
    )
    .unwrap();

    assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
    assert!(
        result.warnings[0].contains("'.dironly'")
            && result.warnings[0].contains("drop the trailing slash"),
        "{:?}",
        result.warnings[0]
    );
    assert!(fs::symlink_metadata(worktree.join(".dironly")).is_err());
    assert!(worktree.join(".wheels").is_symlink());
    assert_eq!(
        git_status(&worktree),
        "",
        "a shared-cache link must never show up to git"
    );
}

#[test]
fn a_main_tree_cache_reached_through_a_symlink_is_refused() {
    let sb = sandbox_repo();
    let outside = sb.repo.parent().unwrap().join("home-dir");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(sb.repo.join("cache")).unwrap();
    std::os::unix::fs::symlink(&outside, sb.repo.join("cache/pkgs")).unwrap();
    let worktree = create_worktree(&sb.repo, "feat/escape");

    let result = provision_worktree(
        &sb.repo,
        &worktree,
        "feat/escape",
        &shared(&["cache/pkgs"]),
        0,
    )
    .unwrap();

    assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
    assert!(
        result.warnings[0].contains("symlink in the main working tree"),
        "{:?}",
        result.warnings[0]
    );
    assert!(fs::symlink_metadata(worktree.join("cache/pkgs")).is_err());
}

#[test]
fn links_target_the_main_worktree_when_run_from_a_linked_worktree() {
    let sb = sandbox_repo();
    let cache = populate_cache(&sb.repo, 1);
    let first = create_worktree(&sb.repo, "feat/first");
    let second = create_worktree(&sb.repo, "feat/second");

    // `repo_root` is a linked worktree, as when git-paw runs from inside one.
    let result =
        provision_worktree(&first, &second, "feat/second", &shared(&["cache/pkgs"]), 0).unwrap();

    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    assert_eq!(fs::canonicalize(second.join("cache/pkgs")).unwrap(), cache);
    assert!(fs::symlink_metadata(first.join("cache/pkgs")).is_err());
}
