//! `git paw config check` end to end: the real binary against a test
//! repository, an isolated `HOME` and `XDG_CONFIG_HOME`, so the developer's
//! own global config is never read.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

mod helpers;
use helpers::{TestRepo, setup_test_repo};

/// A test repository plus an isolated home holding the global config.
struct Env {
    repo: TestRepo,
    home: TempDir,
}

impl Env {
    fn new() -> Self {
        Self {
            repo: setup_test_repo(),
            home: TempDir::new().expect("home"),
        }
    }

    fn xdg(&self) -> PathBuf {
        self.home.path().join("xdg")
    }

    /// Where the binary looks for the global config under this home.
    fn global_path(&self) -> PathBuf {
        let dir = if cfg!(target_os = "macos") {
            self.home.path().join("Library/Application Support")
        } else {
            self.xdg()
        };
        dir.join("git-paw/config.toml")
    }

    fn repo_path(&self) -> PathBuf {
        self.repo.path().join(".git-paw/config.toml")
    }

    fn write_global(&self, text: &str) -> PathBuf {
        write(&self.global_path(), text)
    }

    fn write_repo(&self, text: &str) -> PathBuf {
        write(&self.repo_path(), text)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(assert_cmd::cargo::cargo_bin("git-paw"))
            .current_dir(self.repo.path())
            .env("HOME", self.home.path())
            .env("XDG_CONFIG_HOME", self.xdg())
            .env_remove("XDG_DATA_HOME")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .args(["config", "check"])
            .args(args)
            .output()
            .expect("run git-paw")
    }
}

fn write(path: &Path, text: &str) -> PathBuf {
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, text).expect("write config");
    path.to_path_buf()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}):\n{}", stdout(out)))
}

/// Whether `reported` names the same file as `file`, resolving symlinks
/// (the binary reports the repository's canonical path).
fn same_file(reported: &Value, file: &Path) -> bool {
    let canonical = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    reported
        .as_str()
        .is_some_and(|r| canonical(Path::new(r)) == canonical(file))
}

/// The findings in `doc` for `file`.
fn findings_for<'a>(doc: &'a Value, file: &Path) -> Vec<&'a Value> {
    doc["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| same_file(&f["file"], file))
        .collect()
}

/// Scenario: Unknown key in the global file is reported with its path.
#[test]
fn an_unknown_key_in_the_global_file_is_a_warning_naming_the_file_and_key() {
    let env = Env::new();
    let global = env.write_global("[broker]\nprot = 9119\n");
    let out = env.run(&["--json"]);
    assert_eq!(out.status.code(), Some(0), "warnings alone exit 0");
    let doc = json(&out);
    let found = findings_for(&doc, &global);
    assert_eq!(found.len(), 1, "{doc}");
    assert_eq!(found[0]["key_path"], "broker.prot");
    assert_eq!(found[0]["severity"], "warning");

    let text = stdout(&env.run(&[]));
    assert!(text.contains(&global.display().to_string()), "{text}");
    assert!(text.contains("broker.prot"), "{text}");
}

/// Scenario: Deprecated auto-approval tables are reported once each.
#[test]
fn each_deprecated_auto_approval_table_is_one_finding() {
    let env = Env::new();
    let repo = env.write_repo(
        "[supervisor.auto_approve]\nenabled = true\n\n\
         [supervisor.common_dev_allowlist]\nstacks = [\"rust\", \"elixir\"]\n",
    );
    let doc = json(&env.run(&["--json"]));
    let found = findings_for(&doc, &repo);
    let keys: Vec<&str> = found
        .iter()
        .filter_map(|f| f["key_path"].as_str())
        .collect();
    assert_eq!(
        keys,
        ["supervisor.auto_approve", "supervisor.common_dev_allowlist"],
        "{doc}"
    );
    for f in &found {
        let message = f["message"].as_str().expect("message");
        assert!(
            message.contains("0.17.0") && message.contains("no effect"),
            "{f}"
        );
    }
    assert!(!doc["findings"].to_string().contains("elixir"), "{doc}");
}

/// Scenario: Unknown default CLI is reported.
#[test]
fn an_unknown_default_cli_is_a_warning() {
    let env = Env::new();
    let repo = env.write_repo("default_cli = \"clade\"\n");
    let doc = json(&env.run(&["--json"]));
    let found = findings_for(&doc, &repo);
    assert_eq!(found.len(), 1, "{doc}");
    assert_eq!(found[0]["key_path"], "default_cli");
    assert_eq!(found[0]["severity"], "warning");
}

/// Scenario: Explicit empty values are not unknown.
#[test]
fn an_explicitly_empty_list_is_not_flagged() {
    let env = Env::new();
    env.write_repo("[worktree.env]\ncopy = []\n");
    let out = env.run(&["--json", "--strict"]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    assert_eq!(json(&out)["findings"], serde_json::json!([]));
}

/// Scenario: Syntax error is an error with a position.
#[test]
fn a_syntax_error_names_its_line_and_exits_1() {
    let env = Env::new();
    let repo =
        env.write_repo("default_cli = \"claude\"\nmouse = true\n[broker]\nbind = \"127.0.0.1\n");
    let out = env.run(&["--json"]);
    assert_eq!(out.status.code(), Some(1), "an error exits 1");
    let doc = json(&out);
    let found = findings_for(&doc, &repo);
    assert_eq!(found.len(), 1, "only the syntax finding: {doc}");
    assert_eq!(found[0]["severity"], "error");
    assert!(
        found[0]["message"]
            .as_str()
            .expect("message")
            .contains("line 4"),
        "{doc}"
    );
}

/// Scenario: A value rejected at load is an error.
#[test]
fn a_value_rejected_at_load_is_an_error_on_its_key() {
    let env = Env::new();
    let repo =
        env.write_repo("[clis.x]\ncommand = \"x\"\napproval_args = { always = \"--yolo\" }\n");
    let out = env.run(&["--json"]);
    assert_eq!(out.status.code(), Some(1));
    let doc = json(&out);
    let found = findings_for(&doc, &repo);
    assert_eq!(found.len(), 1, "{doc}");
    assert_eq!(found[0]["key_path"], "clis.x.approval_args");
    assert_eq!(found[0]["severity"], "error");
}

/// Scenario: A newer config version is an error.
#[test]
fn a_newer_config_version_is_the_migration_api_finding() {
    let env = Env::new();
    let repo = env.write_repo("version = 99\n");
    let out = env.run(&["--json"]);
    assert_eq!(out.status.code(), Some(1));
    let doc = json(&out);
    let found = findings_for(&doc, &repo);
    assert_eq!(found.len(), 1, "{doc}");
    assert_eq!(found[0]["key_path"], "version");
    assert!(
        found[0]["message"]
            .as_str()
            .expect("message")
            .contains("newer"),
        "{doc}"
    );
}

/// Scenario: Files are never modified.
#[test]
fn checking_never_creates_modifies_or_deletes_a_file() {
    let env = Env::new();
    let global_text = "[broker]\nprot = 1\n";
    let repo_text = "[supervisor.auto_approve]\nenabled = true\n";
    let global = env.write_global(global_text);
    let repo = env.write_repo(repo_text);
    let mtime = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).expect("mtime");
    let before = (mtime(&global), mtime(&repo));
    for args in [&[][..], &["--json"], &["--strict"], &["--strict", "--json"]] {
        let _ = env.run(args);
    }
    assert_eq!(fs::read_to_string(&global).expect("read"), global_text);
    assert_eq!(fs::read_to_string(&repo).expect("read"), repo_text);
    assert_eq!((mtime(&global), mtime(&repo)), before);

    // With neither file present, none is created.
    let empty = Env::new();
    let _ = empty.run(&[]);
    assert!(!empty.global_path().exists());
    assert!(!empty.repo_path().exists());
}

/// Scenarios: Warnings alone exit 0 / Strict mode fails on warnings / An
/// error exits 1.
#[test]
fn the_exit_status_follows_errors_and_strict_warnings() {
    for (config, args, code) in [
        ("[broker]\nprot = 1\n", &[][..], 0),
        ("[broker]\nprot = 1\n", &["--strict"][..], 1),
        ("[broker\n", &[][..], 1),
        ("mouse = true\n", &["--strict"][..], 0),
    ] {
        let env = Env::new();
        env.write_repo(config);
        let out = env.run(args);
        assert_eq!(
            out.status.code(),
            Some(code),
            "{config:?} {args:?}: {}",
            stdout(&out)
        );
    }
}

/// Scenario: JSON output carries every finding.
#[test]
fn json_lists_the_files_and_every_finding() {
    let env = Env::new();
    let repo = env.write_repo("bogus = 1\n[supervisor.auto_approve]\nenabled = true\n");
    let doc = json(&env.run(&["--json"]));
    assert_eq!(doc["schema_version"], 1);
    let files = doc["files"].as_array().expect("files");
    assert_eq!(files.len(), 2, "{doc}");
    assert_eq!(files[0]["kind"], "global");
    assert_eq!(files[0]["present"], false);
    assert_eq!(files[0]["config_version"], Value::Null);
    assert_eq!(files[1]["kind"], "repo");
    assert!(same_file(&files[1]["path"], &repo), "{doc}");
    assert_eq!(files[1]["present"], true);
    assert_eq!(files[1]["config_version"], 1);
    let found = findings_for(&doc, &repo);
    assert_eq!(found.len(), 2, "{doc}");
    for f in found {
        for key in ["file", "key_path", "severity", "message", "remedy"] {
            assert!(f.get(key).is_some(), "{key} missing from {f}");
        }
    }
}

/// Scenario: JSON output is printed when an error is found.
#[test]
fn json_with_invalid_toml_prints_the_document_and_exits_1() {
    let env = Env::new();
    let repo = env.write_repo("[broker\n");
    let out = env.run(&["--json"]);
    assert_eq!(out.status.code(), Some(1));
    let doc = json(&out);
    assert_eq!(doc["files"][1]["config_version"], Value::Null);
    let found = findings_for(&doc, &repo);
    assert_eq!(found.len(), 1, "{doc}");
    assert_eq!(found[0]["severity"], "error");
}

/// Scenario: Broken repo file, valid global file.
#[test]
fn a_broken_repo_file_still_lets_the_global_file_be_validated() {
    let env = Env::new();
    let repo = env.write_repo("[broker\n");
    let global = env.write_global("[broker]\nprot = 1\n");
    let doc = json(&env.run(&["--json"]));
    assert_eq!(findings_for(&doc, &repo).len(), 1, "{doc}");
    let global_found = findings_for(&doc, &global);
    assert_eq!(global_found.len(), 1, "{doc}");
    assert_eq!(global_found[0]["key_path"], "broker.prot");
}

/// The `files` entry of `doc` for `file`.
fn file_entry<'a>(doc: &'a Value, file: &Path) -> &'a Value {
    doc["files"]
        .as_array()
        .expect("files")
        .iter()
        .find(|f| same_file(&f["path"], file))
        .unwrap_or_else(|| panic!("no files entry for {}: {doc}", file.display()))
}

/// Scenario "Each old key is a finding with its new name".
#[test]
fn each_version1_key_is_a_finding_with_its_version2_name() {
    let env = Env::new();
    let repo = env
        .write_repo("[supervisor]\ntest_command = \"just check\"\nagent_approval = \"manual\"\n");
    let out = env.run(&["--json"]);
    assert_eq!(out.status.code(), Some(0), "warnings alone exit 0");
    let doc = json(&out);
    let found = findings_for(&doc, &repo);
    for (old, new) in [
        (
            "supervisor.test_command",
            "[orchestrator.gates] test_command",
        ),
        ("supervisor.agent_approval", "[workers] approval"),
    ] {
        let finding = found
            .iter()
            .find(|f| f["key_path"] == old)
            .unwrap_or_else(|| panic!("no finding for {old}: {doc}"));
        assert_eq!(finding["severity"], "warning", "{finding}");
        let message = finding["message"].as_str().unwrap_or_default();
        assert!(
            message.contains(new) && message.contains("0.21.0"),
            "{finding}"
        );
    }
    assert_eq!(file_entry(&doc, &repo)["config_version"], 1, "{doc}");
    assert_eq!(env.run(&["--json", "--strict"]).status.code(), Some(1));
}

/// Scenario "A dropped table has no version-2 name": its finding comes from
/// the registry ("Config findings come from the registry").
#[test]
fn a_dropped_table_has_no_version2_name() {
    let env = Env::new();
    let repo = env.write_repo("[supervisor.common_dev_allowlist]\nstacks = [\"rust\"]\n");
    let doc = json(&env.run(&["--json"]));
    let found = findings_for(&doc, &repo);
    assert_eq!(found.len(), 1, "{doc}");
    let message = found[0]["message"].as_str().unwrap_or_default();
    let dep = git_paw::deprecation::lookup("[supervisor.common_dev_allowlist]")
        .expect("the table is a registry entry");
    assert!(
        message.contains(dep.since) && message.contains("no effect"),
        "{message}"
    );
    assert!(!doc.to_string().contains("workers."), "{doc}");
}

/// Scenario "A conflict is an error finding".
#[test]
fn a_conflict_is_an_error_finding() {
    let env = Env::new();
    let repo = env.write_repo("[supervisor]\ncli = \"a\"\n[orchestrator]\ncli = \"b\"\n");
    let out = env.run(&["--json"]);
    assert_eq!(out.status.code(), Some(1));
    let doc = json(&out);
    let errors: Vec<_> = findings_for(&doc, &repo)
        .into_iter()
        .filter(|f| f["severity"] == "error")
        .collect();
    assert_eq!(errors.len(), 1, "{doc}");
    let message = errors[0]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("[supervisor] cli") && message.contains("[orchestrator] cli"),
        "{message}"
    );
    assert_eq!(errors[0]["key_path"], "supervisor.cli");
}
