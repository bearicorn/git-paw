//! `sweep.sh` reads the version-2 config keys first and falls back to the
//! version-1 `[supervisor]` keys, through the TOML parser and through its
//! regex fallback.
//!
//! Covers `core-configuration` *Bundled helpers read the version-2 keys with
//! a version-1 fallback*: "The new key is read first" and "A version-1 file
//! still configures the helper".

use std::fs;
use std::path::Path;
use std::process::Command;

use tempfile::TempDir;

#[path = "helpers/packages.rs"]
mod packages;

#[path = "helpers/script_cmd.rs"]
mod script_cmd;

/// A git repository with `config` as its `.git-paw/config.toml` and the
/// orchestrator package's scripts installed.
fn repo_with(config: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    let paw = dir.path().join(".git-paw");
    fs::create_dir_all(paw.join("scripts")).unwrap();
    fs::write(paw.join("config.toml"), config).unwrap();
    packages::install_package("orchestrator", &paw.join("scripts"));
    dir
}

/// A `PYTHONPATH` directory whose `tomllib` and `tomli` fail to import, so
/// the helper takes its regex fallback.
fn without_toml_parser() -> TempDir {
    let dir = TempDir::new().unwrap();
    for module in ["tomllib.py", "tomli.py"] {
        fs::write(dir.path().join(module), "raise ModuleNotFoundError\n").unwrap();
    }
    dir
}

/// The output of `sweep.sh help` (its usage, with the `Discovered
/// configuration` lines, goes to stderr).
fn discovered(repo: &Path, pythonpath: Option<&Path>) -> String {
    let mut cmd = script_cmd::bash();
    cmd.arg(".git-paw/scripts/sweep.sh")
        .arg("help")
        .current_dir(repo)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE");
    if let Some(path) = pythonpath {
        cmd.env("PYTHONPATH", path);
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn tools_available() -> bool {
    ["bash", "git", "python3"]
        .iter()
        .all(|t| which::which(t).is_ok())
}

#[test]
fn the_new_key_is_read_first_both_ways() {
    if !tools_available() {
        return;
    }
    let repo = repo_with(
        "version = 2\n[orchestrator.gates]\ntest_command = \"make test\"\n\
         [drive]\nblocked_on_orchestrator_window_seconds = 42\n",
    );
    let fallback = without_toml_parser();
    for pythonpath in [None, Some(fallback.path())] {
        let out = discovered(repo.path(), pythonpath);
        assert!(
            out.contains("test_command:   make test"),
            "{pythonpath:?}:\n{out}"
        );
        assert!(
            out.contains("blocked-on-orchestrator 42s"),
            "{pythonpath:?}:\n{out}"
        );
    }
}

#[test]
fn a_version1_file_still_configures_the_helper_both_ways() {
    if !tools_available() {
        return;
    }
    let repo = repo_with(
        "[supervisor]\ntest_command = \"just check\"\nblocked_on_supervisor_window_seconds = 600\n",
    );
    let fallback = without_toml_parser();
    for pythonpath in [None, Some(fallback.path())] {
        let out = discovered(repo.path(), pythonpath);
        assert!(
            out.contains("test_command:   just check"),
            "{pythonpath:?}:\n{out}"
        );
        assert!(
            out.contains("blocked-on-orchestrator 600s"),
            "{pythonpath:?}:\n{out}"
        );
    }
}

#[test]
fn an_unset_window_keeps_its_documented_default() {
    if !tools_available() {
        return;
    }
    let repo = repo_with("version = 2\n");
    let out = discovered(repo.path(), None);
    assert!(out.contains("no-progress 1500s"), "{out}");
    assert!(out.contains("context-bloat 250k"), "{out}");
    assert!(out.contains("blocked-on-orchestrator 900s"), "{out}");
}
