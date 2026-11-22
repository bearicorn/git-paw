//! `broker-runtime` "Helpers obtain the effective broker URL": the shared
//! helper preamble's `discover_broker_url` asks `git paw __broker-url` for an
//! unpinned repository and never computes the derived port itself, and a
//! pinned `[broker] port` wins without running the binary.

#[path = "helpers/packages.rs"]
mod packages;

#[path = "helpers/script_cmd.rs"]
mod script_cmd;

use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

fn init_repo(dir: &Path) {
    for args in [
        vec!["init", "-q", "-b", "main"],
        vec![
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    ] {
        let out = Command::new("git")
            .current_dir(dir)
            .args(&args)
            .output()
            .expect("run git");
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }
}

/// A directory with only the built `git-paw` binary, for `PATH`.
fn bin_dir() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_git-paw"))
        .parent()
        .expect("binary dir")
        .to_path_buf()
}

/// Runs `discover_broker_url` in `repo` with `path_prefix` ahead of the
/// system `PATH` and an empty `HOME` (no session).
fn discover(repo: &Path, scripts: &Path, home: &Path, path_prefix: Option<&Path>) -> String {
    let common = scripts.join("_paw_common.sh");
    std::fs::write(&common, packages::script("_paw_common.sh")).expect("write preamble");
    let path = match path_prefix {
        Some(prefix) => format!("{}:/usr/bin:/bin:/usr/local/bin", prefix.display()),
        None => "/usr/bin:/bin:/usr/local/bin".to_string(),
    };
    let out = script_cmd::bash()
        .arg("-c")
        .arg(format!(
            "PAW_SCRIPT_NAME=t; . '{}'; discover_broker_url",
            common.display()
        ))
        .current_dir(repo)
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env("PATH", path)
        .output()
        .expect("run bash");
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn an_unpinned_repository_asks_the_binary_and_a_pinned_port_wins() {
    let dir = TempDir::new().expect("tempdir");
    let repo = dir.path().join("repo");
    let scripts = dir.path().join("scripts");
    let home = dir.path().join("home");
    for d in [&repo, &scripts, &home] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    init_repo(&repo);
    std::fs::create_dir_all(repo.join(".git-paw")).expect("mk .git-paw");
    std::fs::write(
        repo.join(".git-paw/config.toml"),
        "[broker]\nenabled = true\n",
    )
    .expect("write config");

    let binary = Command::new(env!("CARGO_BIN_EXE_git-paw"))
        .arg("__broker-url")
        .current_dir(&repo)
        .env("HOME", &home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .expect("run __broker-url");
    let effective = String::from_utf8_lossy(&binary.stdout).trim().to_string();
    let main = repo.canonicalize().expect("canonical repo");
    let derived = git_paw::config::derived_port(&main);
    assert_eq!(effective, format!("http://127.0.0.1:{derived}"));
    assert_eq!(
        discover(&repo, &scripts, &home, Some(&bin_dir())),
        effective,
        "the helper must use the binary's effective URL"
    );

    std::fs::write(
        repo.join(".git-paw/config.toml"),
        "[broker]\nenabled = true\nport = 9200\n",
    )
    .expect("write pinned config");
    assert_eq!(
        discover(&repo, &scripts, &home, None),
        "http://127.0.0.1:9200",
        "a pinned port needs no binary"
    );
}

/// The binary's answer is held to the loopback rule `GIT_PAW_BROKER_URL`
/// must meet: the verdict verbs send the authority credential to it.
#[test]
fn a_non_loopback_answer_from_the_binary_is_ignored() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().expect("tempdir");
    let repo = dir.path().join("repo");
    let scripts = dir.path().join("scripts");
    let home = dir.path().join("home");
    let fake = dir.path().join("fake-bin");
    for d in [&repo, &scripts, &home, &fake] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    init_repo(&repo);
    let stub = fake.join("git-paw");
    std::fs::write(&stub, "#!/bin/sh\necho http://10.0.0.1:9200\n").expect("write stub");
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    assert_eq!(
        discover(&repo, &scripts, &home, Some(&fake)),
        "http://127.0.0.1:9119"
    );
}

/// A pinned address is held to the loopback rule too: an unspecified bind
/// maps to loopback, any other non-loopback bind is ignored.
#[test]
fn a_pinned_address_maps_an_unspecified_bind_and_refuses_a_remote_one() {
    let dir = TempDir::new().expect("tempdir");
    let repo = dir.path().join("repo");
    let scripts = dir.path().join("scripts");
    let home = dir.path().join("home");
    for d in [&repo, &scripts, &home] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    init_repo(&repo);
    std::fs::create_dir_all(repo.join(".git-paw")).expect("mk .git-paw");
    for (bind, expected) in [
        ("0.0.0.0", "http://127.0.0.1:9200"),
        ("::", "http://[::1]:9200"),
        ("192.168.1.5", "http://127.0.0.1:9119"),
    ] {
        std::fs::write(
            repo.join(".git-paw/config.toml"),
            format!("[broker]\nenabled = true\nport = 9200\nbind = \"{bind}\"\n"),
        )
        .expect("write config");
        assert_eq!(
            discover(&repo, &scripts, &home, None),
            expected,
            "bind {bind}"
        );
    }
}
