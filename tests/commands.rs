//! The commands other than `land`, against real repositories.

mod common;

use std::path::Path;

use common::{GATED, Repo};

#[test]
fn verify_names_the_failed_check_keeps_results_and_tells_a_broken_base() {
    let r = Repo::new();
    r.config(
        "version = 3\n[branches.feature]\nname = \"feat/{name}\"\n[verify]\ngate = [\"lint\", \"test\"]\n[verify.checks]\nlint = [\"sh\", \"-c\", \"echo lint >> ../lint-runs; true\"]\ntest = [\"sh\", \"-c\", \"test ! -f broken\"]\n",
    );
    r.branch("feat/ok", "ok.txt", "ok\n");
    let doc = r.paw(&["verify", "feat/ok", "--json"]).expect(0).json();
    assert_eq!(doc["passed"], true);
    assert_eq!(doc["branches"][0]["checks"][1]["name"], "test");
    // A pass is kept per commit and check, and reused.
    let doc = r.paw(&["verify", "feat/ok", "--json"]).expect(0).json();
    assert_eq!(doc["branches"][0]["checks"][0]["reused"], true);

    r.branch("feat/bad", "broken", "x\n");
    let doc = r.paw(&["verify", "feat/bad", "--json"]).expect(3).json();
    assert_eq!(doc["branches"][0]["checks"][1]["outcome"], "fail");
    assert_eq!(
        doc["branches"][0]["checks"][0]["outcome"], "pass",
        "every check runs"
    );
    assert_eq!(
        doc["branches"][0]["base_broken"].as_array().unwrap().len(),
        0
    );

    // The base fails the same check: base broken.
    r.write("broken", "x\n");
    r.commit_all("break main");
    r.branch("feat/later", "l.txt", "l\n");
    let run = r
        .paw(&["verify", "feat/later", "--check", "test", "--json"])
        .expect(3);
    assert_eq!(run.json()["branches"][0]["base_broken"][0], "test");
    // Scratch worktrees are gone afterwards.
    assert_eq!(r.git(&["worktree", "list"]).lines().count(), 1);
}

#[test]
fn verify_refuses_uncommitted_changes() {
    let r = Repo::new();
    r.config(GATED);
    r.write("README.md", "dirty\n");
    let run = r.paw(&["verify"]).expect(2);
    assert!(run.err().contains("uncommitted"), "{}", run.err());
    // Files no commit has count too: the checks would see them.
    r.git(&["checkout", "-q", "--", "README.md"]);
    r.write("forgotten.rs", "needed\n");
    let run = r.paw(&["verify"]).expect(2);
    assert!(run.err().contains("forgotten.rs"), "{}", run.err());
}

#[test]
fn worktrees_provisioned_at_once_keep_their_records_and_ports_apart() {
    let r = Repo::new();
    r.config(&format!(
        "{GATED}[worktree]\nports = {{ vars = [\"PORT\"], base = 4100, stride = 10 }}\n"
    ));
    let runs: Vec<_> = (0..8)
        .map(|n| {
            r.spawn_paw(&[
                "provision",
                "--name",
                &format!("t{n}"),
                "--type",
                "feature",
                "--json",
            ])
        })
        .collect();
    let mut ports: Vec<String> = Vec::new();
    for run in runs {
        let out = run.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        ports.push(doc["set_up"]["env"][0][1].as_str().unwrap().to_string());
    }
    ports.sort();
    ports.dedup();
    assert_eq!(ports.len(), 8, "a port each: {ports:?}");
    let recs = std::fs::read_to_string(r.state().join("worktrees.json")).unwrap();
    let recs: serde_json::Value = serde_json::from_str(&recs).unwrap();
    assert_eq!(recs["list"].as_array().unwrap().len(), 8);
}

#[test]
fn provision_sets_up_a_worktree_and_remove_undoes_it() {
    let r = Repo::new();
    r.write(".env", "PORT=8080\nAPI=x\n");
    r.write(".gitignore", ".env\n");
    r.config(
        "version = 3\n[branches.feature]\nname = \"feat/{name}\"\n[worktree]\nenv = { copy = [\".env\"] }\nports = { vars = [\"PORT\"], base = 4100, stride = 10 }\nhooks = { on_create = [\"sh\", \"-c\", \"echo DB=db_{id}\"], on_remove = [\"sh\", \"-c\", \"touch ../removed-{id}\"] }\n",
    );
    let run = r
        .paw(&["provision", "--name", "Login Page", "--type", "feature"])
        .expect(0);
    let path = run.out().lines().last().unwrap().to_string();
    let wt = Path::new(&path);
    assert!(
        path.ends_with(".git-paw/worktrees/feat-login-page"),
        "{path}"
    );
    assert_eq!(
        r.git_in(wt, &["branch", "--show-current"]),
        "feat/login-page"
    );
    let env_local = std::fs::read_to_string(wt.join(".env.local")).unwrap();
    assert!(
        env_local.contains("PORT=4100") && env_local.contains("DB=db_feat-login-page"),
        "{env_local}"
    );
    assert!(wt.join(".env").exists());
    assert_eq!(
        r.git(&["status", "--porcelain"]),
        "",
        "the worktree folder is ignored"
    );
    // A second worktree gets the next port slot.
    r.git(&["branch", "feat/two"]);
    let p2 = r.paw(&["provision", "feat/two", "--json"]).expect(0).json();
    assert_eq!(p2["set_up"]["slot"], 1);
    // --remove runs on_remove; --delete removes the worktree, and the branch only once landed.
    r.paw(&["provision", "--remove", &path, "--delete"])
        .expect(0);
    assert!(!wt.exists());
    assert!(
        wt.parent()
            .unwrap()
            .join("removed-feat-login-page")
            .exists()
            || r.dir.join(".git-paw/removed-feat-login-page").exists()
    );
    assert!(
        !r.git(&["branch", "--list", "feat/login-page"]).is_empty(),
        "not landed: the branch stays"
    );
}

#[test]
fn clean_removes_landed_worktrees_and_branches_git_paw_created() {
    let r = Repo::new();
    r.config(GATED);
    let path = r
        .paw(&["provision", "--name", "x", "--type", "feature"])
        .expect(0)
        .out()
        .lines()
        .last()
        .unwrap()
        .to_string();
    std::fs::write(Path::new(&path).join("x.txt"), "x\n").unwrap();
    r.git_in(Path::new(&path), &["add", "-A"]);
    r.git_in(Path::new(&path), &["commit", "-q", "-m", "x"]);
    let path2 = r
        .paw(&["provision", "--name", "y", "--type", "feature"])
        .expect(0)
        .out()
        .lines()
        .last()
        .unwrap()
        .to_string();
    r.paw(&["land", "feat/x", "--force"]).expect(0);
    let doc = r.paw(&["clean", "--json"]).expect(0).json();
    let cleaned = doc["cleaned"].as_array().unwrap();
    assert_eq!(cleaned.len(), 1, "{doc}");
    assert_eq!(cleaned[0]["deleted_branch"], true);
    assert!(!Path::new(&path).exists());
    assert!(
        Path::new(&path2).exists(),
        "an unlanded branch's worktree stays"
    );
    // Named, an unlanded branch is no longer followed; its branch stays.
    std::fs::write(Path::new(&path2).join("wip.txt"), "wip\n").unwrap();
    r.paw(&["clean", "feat/y"]).expect(3);
    assert!(
        Path::new(&path2).exists(),
        "uncommitted changes: asked, and kept off a terminal"
    );
    r.paw(&["clean", "feat/y", "--force"]).expect(0);
    assert!(!Path::new(&path2).exists());
    assert!(!r.git(&["branch", "--list", "feat/y"]).is_empty());
}

#[test]
fn config_check_reports_findings_and_strict_fails_on_warnings() {
    let r = Repo::new();
    r.write(
        ".git-paw/config.toml",
        "version = 3\n[land]\nmdoe = \"host\"\n[verify.checks]\nlint = \"just lint\"\n[agents.claude]\npreset = \"claude\"\n",
    );
    let run = r.paw(&["config", "check", "--json"]).expect(1);
    let doc = run.json();
    assert_eq!(doc["ok"], false);
    let msgs: Vec<String> = doc["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["message"].as_str().unwrap().to_string())
        .collect();
    assert!(msgs.iter().any(|m| m.contains("land.mdoe")), "{msgs:?}");
    assert!(
        msgs.iter()
            .any(|m| m.contains("[\"sh\", \"-c\", \"just lint\"]")),
        "{msgs:?}"
    );
    assert!(msgs.iter().any(|m| m.contains("v0.25.0")), "{msgs:?}");
    r.write(
        ".git-paw/config.toml",
        "version = 3\n[land]\nmdoe = \"host\"\n",
    );
    r.paw(&["config", "check"]).expect(0);
    r.paw(&["config", "check", "--strict"]).expect(1);
}

#[test]
fn a_version_2_config_is_refused_with_the_steps_and_init_moves_it_aside() {
    let r = Repo::new();
    r.config("[broker]\nenabled = true\n[finish]\nstrategy = \"merge-commit\"\n");
    let run = r.paw(&["land", "--dry-run"]).expect(2);
    assert!(run.err().contains("git paw doctor --fix"), "{}", run.err());
    let bare = r.paw(&[]).expect(0).out();
    assert!(
        bare.contains("git paw doctor --fix") && bare.contains("Why it changed"),
        "{bare}"
    );
    let run = r.paw(&["init"]).expect(0);
    assert!(
        run.out().contains("finish -> \"ff-only\" is how"),
        "{}",
        run.out()
    );
    assert!(r.dir.join(".git-paw/config.v2.toml").exists());
    assert!(
        std::fs::read_to_string(r.dir.join(".gitignore"))
            .unwrap()
            .contains("/.git-paw/worktrees/")
    );
    r.paw(&["config", "check", "--strict"]).expect(0);
    let run = r.paw(&["init"]).expect(2);
    assert!(run.err().contains("already version 3"), "{}", run.err());
}

#[test]
fn a_version_2_base_is_skipped_for_a_version_3_local_file() {
    let r = Repo::new();
    r.config("[broker]\nenabled = true\n");
    r.paw(&["init", "--local"]).expect(0);
    let run = r.paw(&["land", "--dry-run"]).expect(0);
    assert!(
        run.err().contains("version 2 config, skipped"),
        "{}",
        run.err()
    );
    // Shown once a day.
    let run = r.paw(&["land", "--dry-run"]).expect(0);
    assert!(
        !run.err().contains("version 2 config, skipped"),
        "{}",
        run.err()
    );
}

#[test]
fn doctor_leaves_tracked_files_alone_while_the_base_is_version_2() {
    let r = Repo::new();
    r.write(".gitignore", ".git-paw/logs/\n");
    r.write(
        "AGENTS.md",
        "# Mine\n<!-- git-paw:start -->\nold\n<!-- git-paw:end -->\n",
    );
    r.config("[broker]\nenabled = true\n");
    r.paw(&["init", "--local"]).expect(0);
    r.paw(&["doctor", "--fix"]);
    assert_eq!(r.git(&["status", "--porcelain", "-uno"]), "");
}

#[test]
fn config_check_reads_the_file_of_the_worktree_it_runs_in() {
    let r = Repo::new();
    r.config(GATED);
    r.git(&["worktree", "add", "-q", "-b", "feat/x", "../wt"]);
    let wt = r.tmp.path().join("wt");
    std::fs::write(wt.join(".git-paw/config.toml"), "version = 3\nbroken\n").unwrap();
    assert_ne!(r.paw_in(&wt, &["config", "check"]).code(), 0);
    r.paw(&["config", "check"]).expect(0);
}

#[test]
fn a_bare_repository_works_from_the_worktree_with_its_default_branch() {
    for name in [".bare", ".git"] {
        bare_repository(name);
    }
}

fn bare_repository(name: &str) {
    use std::os::unix::fs::PermissionsExt;
    let r = Repo::new();
    let proj = r.tmp.path().join("proj");
    let bare = proj.join(name);
    r.git(&["clone", "-q", "--bare", ".", bare.to_str().unwrap()]);
    r.git_in(&bare, &["worktree", "add", "-q", "-b", "side", "../side"]);
    let (main, side) = (proj.join("main"), proj.join("side"));
    let run = r.paw_in(&side, &["status"]).expect(2);
    assert!(run.err().contains("default branch, main"), "{}", run.err());
    r.git_in(&bare, &["worktree", "add", "-q", "../main", "main"]);
    // From another worktree too, the config goes where it can be committed.
    r.paw_in(&side, &["init"]).expect(0);
    let config = main.join(".git-paw/config.toml");
    let gate = GATED.replace(r#"["sh", "-c", "test ! -f broken"]"#, r#"["./check.sh"]"#);
    assert!(config.exists() && gate.contains("check.sh"));
    std::fs::write(&config, gate).unwrap();
    let check = main.join("check.sh");
    std::fs::write(&check, "#!/bin/sh\ntest ! -e bad.txt\n").unwrap();
    std::fs::set_permissions(&check, std::fs::Permissions::from_mode(0o755)).unwrap();
    r.git_in(
        &main,
        &["add", ".git-paw/config.toml", ".gitignore", "check.sh"],
    );
    r.git_in(&main, &["commit", "-q", "-m", "config"]);
    for (b, code) in [("feat/x", 0), ("feat/bad", 3)] {
        let made = r.paw_in(&side, &["provision", b]).expect(0);
        let wt = std::path::PathBuf::from(made.out().lines().last().unwrap());
        let file = format!("{}.txt", &b[5..]);
        std::fs::write(wt.join(&file), "x\n").unwrap();
        r.git_in(&wt, &["add", &file]);
        r.git_in(&wt, &["commit", "-q", "-m", "x"]);
        let run = r.paw_in(&wt, &["land", b]).expect(2);
        assert!(run.err().contains("set up for feat/"), "{}", run.err());
        r.paw_in(&main, &["land", b]).expect(code);
        assert_eq!(main.join(&file).exists(), code == 0);
        // Beside `main`, or removing that would take it along.
        let around = proj.canonicalize().unwrap().join(".git-paw/worktrees");
        assert!(wt.starts_with(around), "{}", wt.display());
    }
    // Its records and its local file go by the project's name, and one command
    // finds what another wrote.
    r.paw_in(&main, &["init", "--local"]).expect(0);
    let repos = r.home().join(".config/git-paw/repos");
    let file = std::fs::read_dir(repos).unwrap().next().unwrap().unwrap();
    let file = file.file_name().to_string_lossy().into_owned();
    assert!(file.starts_with("proj-"), "{file}");
    let run = r.paw_in(&side, &["config", "check"]).expect(0);
    assert!(run.out().contains(&file), "{}", run.out());
    r.paw_in(&main, &["doctor"]).expect(0);
    r.paw_in(&main, &["provision", "main"]).expect(2);
    r.git_in(&main, &["bisect", "start"]);
    r.git_in(&main, &["checkout", "-q", "--detach"]);
    r.paw_in(&main, &["status"]).expect(0);
}

#[test]
fn doctor_finds_and_fixes_v023_leftovers_and_stale_records() {
    let r = Repo::new();
    r.config(GATED);
    let hooks = r.dir.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(
        hooks.join("pre-push"),
        "#!/bin/sh\n# >>> git-paw managed hook >>>\nexit 1\n# <<< git-paw managed hook <<<\n",
    )
    .unwrap();
    std::fs::write(
        hooks.join("post-commit"),
        "#!/bin/sh\necho mine\n# >>> git-paw managed hook >>>\nx\n# <<< git-paw managed hook <<<\n",
    )
    .unwrap();
    let sessions = if cfg!(target_os = "macos") {
        r.home()
            .join("Library/Application Support/git-paw/sessions")
    } else {
        r.home().join(".local/share/git-paw/sessions")
    };
    std::fs::create_dir_all(&sessions).unwrap();
    let receipt = serde_json::json!({
        "session_name": "paw-repo",
        "repo_path": r.dir.canonicalize().unwrap(),
        "worktrees": [{ "branch": "feat/a", "worktree_path": "/x/a", "cli": "claude" }],
    });
    std::fs::write(sessions.join("paw-repo.json"), receipt.to_string()).unwrap();
    let path = r
        .paw(&["provision", "--name", "z", "--type", "feature"])
        .expect(0)
        .out()
        .lines()
        .last()
        .unwrap()
        .to_string();
    std::fs::remove_dir_all(&path).unwrap();

    let doc = r.paw(&["doctor", "--json"]).expect(0).json();
    let text = doc.to_string();
    assert!(
        text.contains("tmux session") && text.contains("paw-repo"),
        "{text}"
    );
    assert!(text.contains("worktree record"), "{text}");
    let bare = r.paw(&[]).expect(0).out();
    assert!(bare.contains("tmux kill-session -t paw-repo"), "{bare}");

    r.paw(&["doctor", "--fix"]).expect(0);
    assert!(!hooks.join("pre-push").exists());
    assert_eq!(
        std::fs::read_to_string(hooks.join("post-commit")).unwrap(),
        "#!/bin/sh\necho mine\n"
    );
    assert!(!sessions.join("paw-repo.json").exists());
    let kept = std::fs::read_to_string(r.state().join("v023-sessions.json")).unwrap();
    assert!(kept.contains("feat/a") && kept.contains("claude"), "{kept}");
    // The worktree that is gone is for `clean`, which runs its hook.
    let doc = r.paw(&["doctor", "--json"]).expect(0).json().to_string();
    assert!(doc.contains("git paw clean feat/z"), "{doc}");
    r.paw(&["clean"]).expect(0);
    let doc = r.paw(&["doctor", "--json"]).expect(0).json().to_string();
    assert!(!doc.contains("\"warning\""), "{doc}");
}

#[test]
fn a_repository_named_in_the_environment_is_not_the_one_acted_on() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/here", "h.txt", "h\n");
    // git sets this for its hooks, and a hook may run git-paw elsewhere.
    let other = Repo::new();
    let theirs = other.dir.join(".git");
    let run = r.paw_with(
        ("GIT_DIR", theirs.to_str().unwrap()),
        &["land", "feat/here", "--json"],
    );
    assert_eq!(run.expect(0).json()["outcomes"][0]["branch"], "feat/here");
    assert_eq!(r.tip("main"), r.tip("feat/here"));
}

#[test]
fn doctor_exits_1_on_a_missing_command() {
    let r = Repo::new();
    r.config(
        "version = 3\n[verify]\ngate = [\"t\"]\n[verify.checks]\nt = [\"no-such-program-paw\"]\n",
    );
    let run = r.paw(&["doctor"]).expect(1);
    assert!(run.out().contains("no-such-program-paw"), "{}", run.out());
}

#[test]
fn removed_commands_name_their_replacement_and_exit_2() {
    let r = Repo::new();
    for (args, want) in [
        (vec!["start"], "help agents"),
        (vec!["finish"], "git paw land"),
        (vec!["purge"], "clean --all"),
        (vec!["config", "migrate"], "doctor --fix"),
        (vec!["doctor", "--live"], "doctor"),
        (vec!["doctor", "--live", "--cli", "claude"], "doctor"),
    ] {
        let run = r.paw(&args).expect(2);
        assert!(run.err().contains(want), "{args:?}: {}", run.err());
    }
}

#[test]
fn help_agents_and_completions_print() {
    let r = Repo::new();
    assert!(
        r.paw(&["help", "agents"])
            .expect(0)
            .out()
            .contains("Exit codes")
    );
    assert!(
        r.paw(&["completions", "zsh"])
            .expect(0)
            .out()
            .contains("git-paw")
    );
    assert!(
        r.paw(&["help", "land"])
            .expect(0)
            .out()
            .contains("Usage: git paw land")
    );
    r.paw(&["help", "nonsense"]).expect(2);
}

#[test]
fn status_shows_branches_and_their_next_step() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "x.txt", "x\n");
    let doc = r.paw(&["status", "--json"]).expect(0).json();
    assert_eq!(doc["rows"][0]["branch"], "feat/x");
    assert_eq!(doc["rows"][0]["ahead"], 1);
    assert_eq!(doc["rows"][0]["next"], "git paw land feat/x");
    r.paw(&["status", "nope"]).expect(2);
    let bare = r.paw(&[]).expect(0).out();
    assert!(
        bare.contains("feat/x") && bare.contains("help agents"),
        "{bare}"
    );
}

#[test]
fn a_git_older_than_2_38_is_refused() {
    // The version check is a unit test (`app::tests`); here, only that a
    // command outside a repository is refused cleanly.
    let dir = tempfile::tempdir().unwrap();
    let r = Repo::new();
    let run = r.paw_in(dir.path(), &["status"]).expect(2);
    assert!(run.err().contains("not a git repository"), "{}", run.err());
}

#[test]
fn provision_refuses_the_main_checkouts_branch() {
    let r = Repo::new();
    r.config(GATED);
    let run = r.paw(&["provision", "main"]).expect(2);
    assert!(run.err().contains("main checkout"), "{}", run.err());
}

#[test]
fn guards_refuse_a_push_and_a_commit_on_another_branch() {
    let r = Repo::new();
    r.config(&format!("{GATED}[guards]\nprovisioned = true\n"));
    let remote = r.tmp.path().join("remote.git");
    r.git(&["init", "-q", "--bare", remote.to_str().unwrap()]);
    r.git(&["remote", "add", "origin", remote.to_str().unwrap()]);
    let path = r
        .paw(&["provision", "--name", "g", "--type", "feature"])
        .expect(0)
        .out()
        .lines()
        .last()
        .unwrap()
        .to_string();
    let wt = Path::new(&path);
    std::fs::write(wt.join("g.txt"), "g\n").unwrap();
    r.git_in(wt, &["add", "g.txt"]);
    r.git_in(wt, &["commit", "-q", "-m", "g"]);
    let push = std::process::Command::new("git")
        .args(["push", "-q", "origin", "HEAD"])
        .current_dir(wt)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(!push.status.success());
    assert!(
        String::from_utf8_lossy(&push.stderr).contains("git paw land"),
        "{}",
        String::from_utf8_lossy(&push.stderr)
    );
    r.git_in(wt, &["checkout", "-q", "-b", "other"]);
    std::fs::write(wt.join("o.txt"), "o\n").unwrap();
    r.git_in(wt, &["add", "o.txt"]);
    let commit = std::process::Command::new("git")
        .args(["commit", "-q", "-m", "o"])
        .current_dir(wt)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        !commit.status.success(),
        "a commit on another branch is refused"
    );
    // The main checkout is not guarded.
    r.git(&["push", "-q", "origin", "main"]);
}

#[test]
fn a_check_past_its_time_limit_is_stopped_with_its_children() {
    let r = Repo::new();
    r.config("version = 3\n[branches.feature]\nname = \"feat/{name}\"\n[verify]\ngate = [\"slow\"]\ntimeout = \"1s\"\n[verify.checks]\nslow = [\"sh\", \"-c\", \"sleep 600 & echo $! > child; wait\"]\n");
    r.write(".gitignore", "child\n");
    r.commit_all("ignore");
    r.branch("feat/s", "s.txt", "s\n");
    let wt = r.tmp.path().join("wt");
    r.git(&["worktree", "add", "-q", wt.to_str().unwrap(), "feat/s"]);
    let doc = r.paw(&["verify", "feat/s", "--json"]).expect(3).json();
    let child = std::fs::read_to_string(wt.join("child")).unwrap();
    let alive = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", child.trim()])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&alive.stdout);
    assert!(state.trim().is_empty() || state.starts_with('Z'), "{state}");
    assert_eq!(
        doc["branches"][0]["checks"][0]["outcome"], "timeout",
        "{doc}"
    );
}

#[test]
fn the_migration_page_lists_every_old_key_as_the_table_does() {
    let page = include_str!("../docs/src/user-guide/migration.md");
    let table: toml::Value = toml::from_str(include_str!("../presets/v2-keys.toml")).unwrap();
    let mut seen = 0;
    for (key, text) in table
        .as_table()
        .unwrap()
        .values()
        .flat_map(|section| section.as_table().unwrap())
    {
        let row = page
            .lines()
            .find(|l| l.starts_with('|') && l.contains(&format!("`{key}`")))
            .unwrap_or_else(|| panic!("no row for `{key}`"));
        assert!(row.contains(text.as_str().unwrap()), "`{key}`: {row}");
        seen += 1;
    }
    assert!(seen > 50, "{seen}");
}

#[test]
fn an_old_git_is_refused_before_anything_is_done() {
    use std::os::unix::fs::PermissionsExt;
    let r = Repo::new();
    r.config("version = 3\n[branches.feature]\nname = \"feat/{name}\"\n");
    r.branch("feat/x", "x.txt", "x\n");
    let main = r.tip("main");
    // Says it is old, and works like the real one otherwise.
    let bin = r.tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let real = std::process::Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let real = String::from_utf8(real.stdout).unwrap();
    let script = format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && echo 'git version 2.34.1' && exit\nexec '{}' \"$@\"\n",
        real.trim()
    );
    std::fs::write(bin.join("git"), script).unwrap();
    std::fs::set_permissions(bin.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let run = r.paw_with(("PATH", &path), &["land", "feat/x"]).expect(2);
    assert!(run.err().contains("2.34.1"), "{}", run.err());
    assert_eq!(r.tip("main"), main);
}

#[test]
fn bare_repositories_side_by_side_share_nothing() {
    let r = Repo::new();
    let dir = r.tmp.path().join("all");
    for name in ["a", "b", ".c", ".d"] {
        let bare = dir.join(format!("{name}.git"));
        r.git(&["clone", "-q", "--bare", ".", bare.to_str().unwrap()]);
        let main = format!("../main{name}");
        r.git_in(&bare, &["worktree", "add", "-q", &main, "main"]);
        let main = dir.join(format!("main{name}"));
        let made = r.paw_in(&main, &["provision", "feat/x"]).expect(0);
        let wt = made.out().lines().last().unwrap().to_string();
        assert!(wt.contains(&format!("{name}.git/.git-paw")), "{wt}");
        let said = r.paw_in(&main, &["doctor"]);
        assert!(said.out().contains("1 recorded"), "{}", said.out());
        assert!(said.out().contains("outside the repo"), "{}", said.out());
    }
    // A location the config sets is read from the main worktree.
    let main = dir.join("maina");
    std::fs::create_dir_all(main.join(".git-paw")).unwrap();
    let set = "version = 3\n[worktree]\nlocation = \"apart/{id}\"\n";
    std::fs::write(main.join(".git-paw/config.toml"), set).unwrap();
    r.git_in(&main, &["add", ".git-paw/config.toml"]);
    r.git_in(&main, &["commit", "-q", "-m", "config"]);
    r.paw_in(&main, &["provision", "feat/y"]).expect(0);
    assert!(main.join("apart/feat-y").is_dir());
}

#[test]
fn a_repository_whose_config_never_says_bare_is_an_ordinary_one() {
    let r = Repo::new();
    r.git(&["config", "--unset", "core.bare"]);
    r.paw(&["status"]).expect(0);
}
