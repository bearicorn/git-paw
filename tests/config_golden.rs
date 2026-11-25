//! Golden config fixtures: one `config.toml` per release era, each pinned to
//! the `PawConfig` it loads to and the file git-paw writes back for it.
//!
//! The expected outputs were captured before the config load pipeline was
//! reworked, so these tests pin that every pre-existing config still loads
//! to the same model and saves to the same TOML.
//!
//! Regenerate the expected files with `GIT_PAW_BLESS_CONFIG_GOLDEN=1` — only
//! when a behaviour change is intended.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use git_paw::config::{load_repo_config, repo_config_path, save_repo_config};

const FIXTURES: [&str; 6] = [
    "v0.2.0",
    "v0.4-broker",
    "v0.5-supervisor",
    "v0.7-mcp",
    "v0.15-worktree",
    "current-template",
];

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config")
}

/// Loads `name.toml` as a repo config and returns the loaded model's Debug
/// snapshot plus the TOML git-paw writes for that model.
fn load_and_save(name: &str) -> (String, String) {
    let source = fs::read_to_string(fixture_dir().join(format!("{name}.toml"))).expect("fixture");
    let repo = TempDir::new().expect("temp dir");
    let path = repo_config_path(repo.path());
    fs::create_dir_all(path.parent().unwrap()).expect("config dir");
    fs::write(&path, &source).expect("write fixture");

    let config = load_repo_config(repo.path()).expect("fixture loads").config;

    let out = TempDir::new().expect("temp dir");
    save_repo_config(out.path(), &config).expect("save");
    let saved = fs::read_to_string(repo_config_path(out.path())).expect("read saved");
    (format!("{config:#?}\n"), saved)
}

fn check_or_bless(path: &Path, actual: &str, what: &str) {
    if std::env::var_os("GIT_PAW_BLESS_CONFIG_GOLDEN").is_some() {
        fs::write(path, actual).expect("bless");
        return;
    }
    let expected = fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("missing golden {}: {e}", path.display()));
    assert_eq!(actual, expected, "{what} drifted from {}", path.display());
}

#[test]
fn every_era_fixture_loads_to_its_golden_model() {
    for name in FIXTURES {
        let (loaded, _) = load_and_save(name);
        check_or_bless(
            &fixture_dir().join(format!("{name}.loaded.txt")),
            &loaded,
            "loaded model",
        );
    }
}

/// Scenario: Serialized output differs only by the version line. git-paw
/// writes the version-2 layout with a leading `version = 2`; the golden files
/// hold the document after that line.
#[test]
fn every_era_fixture_saves_to_its_golden_toml_plus_a_leading_version_line() {
    for name in FIXTURES {
        let (_, saved) = load_and_save(name);
        let Some(rest) = saved.strip_prefix("version = 2\n") else {
            panic!("{name}: saved config must start with `version = 2`:\n{saved}");
        };
        check_or_bless(
            &fixture_dir().join(format!("{name}.saved.toml")),
            rest,
            "saved TOML after the version line",
        );
    }
}

/// Scenario: Merge semantics are unchanged. A global and a repo fixture with
/// overlapping scalars, sections and `[clis.*]` entries merge to the model the
/// pre-split code produced for the same two files.
#[test]
fn global_over_repo_merge_matches_the_golden_merge() {
    let dir = TempDir::new().expect("temp dir");
    let global = dir.path().join("global.toml");
    fs::write(
        &global,
        fs::read_to_string(fixture_dir().join("v0.15-worktree.toml")).unwrap(),
    )
    .expect("write global");
    let repo = dir.path().join("repo");
    let path = repo_config_path(&repo);
    fs::create_dir_all(path.parent().unwrap()).expect("config dir");
    fs::write(
        &path,
        fs::read_to_string(fixture_dir().join("v0.4-broker.toml")).unwrap(),
    )
    .expect("write repo");

    let merged = git_paw::config::load_config_from(&global, &repo)
        .expect("merged loads")
        .config;
    check_or_bless(
        &fixture_dir().join("merge-v0.15-over-v0.4.loaded.txt"),
        &format!("{merged:#?}\n"),
        "merged model",
    );
}
