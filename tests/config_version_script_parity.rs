//! Script parity for versioned configs: the bundled helpers keep resolving the
//! keys they read from a `config.toml` that declares `version = 1`, both
//! through Python's `tomllib` and through their regex fallback.

#[path = "helpers/script_cmd.rs"]
mod script_cmd;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

const CONFIG: &str = "version = 1\n\
                      docs_base_url = \"https://docs.example.invalid\"\n\
                      \n\
                      [broker]\n\
                      enabled = true\n\
                      port = 9200\n";

fn preamble() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/agent-skills/_shared/scripts/_paw_common.sh")
}

/// A git repository whose `.git-paw/config.toml` is [`CONFIG`].
fn versioned_repo() -> TempDir {
    let repo = TempDir::new().expect("temp dir");
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(repo.path())
        .status()
        .expect("git init");
    assert!(status.success(), "git init failed");
    fs::create_dir_all(repo.path().join(".git-paw")).expect("config dir");
    fs::write(repo.path().join(".git-paw/config.toml"), CONFIG).expect("write config");
    repo
}

/// A `python3` shim that hides `tomllib` and `tomli`, forcing the helpers'
/// regex fallback. Returns the directory to prepend to `PATH`.
fn fallback_python(dir: &Path) -> PathBuf {
    let real = String::from_utf8(
        Command::new("sh")
            .args(["-c", "command -v python3"])
            .output()
            .expect("locate python3")
            .stdout,
    )
    .expect("utf-8 path");
    let real = real.trim();
    assert!(!real.is_empty(), "python3 must be on PATH");

    let block = dir.join("block");
    fs::create_dir_all(&block).expect("block dir");
    for module in ["tomllib", "tomli"] {
        fs::write(
            block.join(format!("{module}.py")),
            format!("raise ModuleNotFoundError('{module} hidden by test')\n"),
        )
        .expect("write blocker");
    }
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).expect("bin dir");
    let shim = bin.join("python3");
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\nPYTHONPATH='{}' exec '{real}' \"$@\"\n",
            block.display()
        ),
    )
    .expect("write shim");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).expect("chmod shim");
    }
    bin
}

fn discover(repo: &Path, function: &str, path_prefix: Option<&Path>) -> String {
    let mut cmd = script_cmd::bash();
    cmd.arg("-c")
        .arg(format!("source '{}' && {function}", preamble().display()))
        .current_dir(repo);
    if let Some(prefix) = path_prefix {
        let path = std::env::var("PATH").unwrap_or_default();
        cmd.env("PATH", format!("{}:{path}", prefix.display()));
    }
    let out = cmd.output().expect("run preamble");
    assert!(
        out.status.success(),
        "{function} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn helpers_resolve_their_keys_from_a_versioned_config_with_and_without_tomllib() {
    let repo = versioned_repo();
    let shim_dir = TempDir::new().expect("temp dir");
    let fallback = fallback_python(shim_dir.path());
    let hidden = Command::new(fallback.join("python3"))
        .args(["-c", "import tomllib"])
        .status()
        .expect("run shim");
    assert!(!hidden.success(), "the shim must hide tomllib");

    for (label, prefix) in [
        ("tomllib", None),
        ("regex fallback", Some(fallback.as_path())),
    ] {
        assert_eq!(
            discover(repo.path(), "discover_broker_url", prefix),
            "http://127.0.0.1:9200",
            "broker URL via {label}"
        );
        assert_eq!(
            discover(repo.path(), "discover_docs_base_url", prefix),
            "https://docs.example.invalid",
            "docs base URL via {label}"
        );
    }
}
