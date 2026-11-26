use super::*;
use crate::command_runner::test_support::FakeCommandRunner;
use std::path::PathBuf;
use tempfile::TempDir;

fn entry(branch: &str, slot: Option<u16>) -> WorktreeEntry {
    WorktreeEntry {
        branch: branch.to_string(),
        worktree_path: crate::domain::WorktreePath::new(PathBuf::from(format!("/tmp/wt-{branch}"))),
        cli: "claude".to_string(),
        profile: None,
        branch_created: false,
        base_branch: None,
        pending_boot_prompt: None,
        pending_entry_point: None,
        runtime_slot: slot,
        cli_session_id: None,
        conversation_started: None,
        spec_id: None,
        ..crate::session::test_support::worktree_entry()
    }
}

fn ports(base: u16, stride: u16, vars: &[&str]) -> WorktreePortsConfig {
    WorktreePortsConfig {
        base,
        stride,
        vars: vars.iter().map(|v| (*v).to_string()).collect(),
    }
}

// --- allocate_slot: lowest-unused with free-list reuse ---

#[test]
fn empty_roster_allocates_slot_zero() {
    assert_eq!(allocate_slot(&[]), 0);
}

#[test]
fn allocation_fills_the_lowest_free_slot() {
    let roster = [entry("a", Some(0)), entry("b", Some(1))];
    assert_eq!(allocate_slot(&roster), 2);
}

#[test]
fn removing_a_middle_worktree_frees_its_slot_for_reuse() {
    // "A removed worktree's port block is freed for reuse": dropping the
    // middle entry must hand slot 1 back rather than climbing to 3.
    let mut roster = vec![
        entry("a", Some(0)),
        entry("b", Some(1)),
        entry("c", Some(2)),
    ];
    assert_eq!(allocate_slot(&roster), 3);

    roster.remove(1);
    assert_eq!(allocate_slot(&roster), 1);

    // ...and the reused slot never collides with a still-live worktree.
    let reused = allocate_slot(&roster);
    let live: Vec<u16> = roster.iter().filter_map(|e| e.runtime_slot).collect();
    assert!(
        !live.contains(&reused),
        "slot {reused} is still held by {live:?}"
    );
}

#[test]
fn entries_without_a_slot_hold_no_block() {
    let roster = [entry("a", None), entry("b", Some(0)), entry("c", None)];
    assert_eq!(allocate_slot(&roster), 1);
}

// --- port_assignments: block arithmetic ---

#[test]
fn slot_zero_receives_the_base_block() {
    let assigned = port_assignments(&ports(3000, 10, &["PORT", "VITE_PORT"]), 0).unwrap();
    assert_eq!(
        assigned,
        vec![("PORT".to_string(), 3000), ("VITE_PORT".to_string(), 3001)]
    );
}

#[test]
fn later_slots_receive_stride_offset_blocks() {
    let cfg = ports(3000, 10, &["PORT", "VITE_PORT"]);
    assert_eq!(
        port_assignments(&cfg, 1).unwrap(),
        vec![("PORT".to_string(), 3010), ("VITE_PORT".to_string(), 3011)]
    );
    assert_eq!(
        port_assignments(&cfg, 4).unwrap(),
        vec![("PORT".to_string(), 3040), ("VITE_PORT".to_string(), 3041)]
    );
}

#[test]
fn no_two_slots_share_a_port() {
    let cfg = ports(3000, 10, &["PORT", "VITE_PORT", "API_PORT"]);
    let mut seen: Vec<u16> = Vec::new();
    for slot in 0..25 {
        for (_, port) in port_assignments(&cfg, slot).unwrap() {
            assert!(!seen.contains(&port), "port {port} assigned twice");
            seen.push(port);
        }
    }
}

#[test]
fn undersized_stride_still_yields_disjoint_blocks() {
    // stride 1 with 3 vars would overlap; effective_stride clamps to 3.
    let cfg = ports(3000, 1, &["A", "B", "C"]);
    let first = port_assignments(&cfg, 0).unwrap();
    let second = port_assignments(&cfg, 1).unwrap();
    let first_ports: Vec<u16> = first.iter().map(|(_, p)| *p).collect();
    let second_ports: Vec<u16> = second.iter().map(|(_, p)| *p).collect();
    assert_eq!(first_ports, vec![3000, 3001, 3002]);
    assert_eq!(second_ports, vec![3003, 3004, 3005]);
}

#[test]
fn empty_vars_assigns_no_ports() {
    assert!(
        port_assignments(&ports(3000, 10, &[]), 3)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn block_past_the_port_space_is_rejected() {
    let err = port_assignments(&ports(65_000, 1000, &["PORT"]), 5).unwrap_err();
    assert!(
        err.to_string().contains("65535"),
        "error should name the port ceiling; got {err}"
    );
}

// --- write_env_local: managed block handling ---

#[test]
fn managed_block_is_written_with_one_line_per_var() {
    let tmp = TempDir::new().unwrap();
    write_env_local(
        tmp.path(),
        &[
            ("PORT".to_string(), "3000".to_string()),
            ("VITE_PORT".to_string(), "3001".to_string()),
        ],
    )
    .unwrap();

    let contents = std::fs::read_to_string(tmp.path().join(ENV_LOCAL_FILE)).unwrap();
    assert_eq!(
        contents,
        format!("{MANAGED_BLOCK_START}\nPORT=3000\nVITE_PORT=3001\n{MANAGED_BLOCK_END}\n")
    );
}

#[test]
fn regenerating_the_managed_block_is_idempotent() {
    let tmp = TempDir::new().unwrap();
    let assignments = [("PORT".to_string(), "3000".to_string())];
    write_env_local(tmp.path(), &assignments).unwrap();
    let first = std::fs::read_to_string(tmp.path().join(ENV_LOCAL_FILE)).unwrap();

    write_env_local(tmp.path(), &assignments).unwrap();
    let second = std::fs::read_to_string(tmp.path().join(ENV_LOCAL_FILE)).unwrap();

    assert_eq!(first, second);
    assert_eq!(second.matches(MANAGED_BLOCK_START).count(), 1);
}

#[test]
fn user_content_outside_the_managed_block_is_preserved() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join(ENV_LOCAL_FILE);
    std::fs::write(&path, "USER_SETTING=keep-me\n").unwrap();

    write_env_local(tmp.path(), &[("PORT".to_string(), "3000".to_string())]).unwrap();
    let contents = std::fs::read_to_string(&path).unwrap();
    assert!(contents.contains("USER_SETTING=keep-me"));
    assert!(contents.contains("PORT=3000"));

    // Re-provisioning with a different slot replaces only the managed lines.
    write_env_local(tmp.path(), &[("PORT".to_string(), "3010".to_string())]).unwrap();
    let contents = std::fs::read_to_string(&path).unwrap();
    assert!(contents.contains("USER_SETTING=keep-me"));
    assert!(contents.contains("PORT=3010"));
    assert!(!contents.contains("PORT=3000"));
}

#[test]
fn no_assignments_and_no_existing_file_creates_nothing() {
    let tmp = TempDir::new().unwrap();
    write_env_local(tmp.path(), &[]).unwrap();
    assert!(!tmp.path().join(ENV_LOCAL_FILE).exists());
}

#[test]
fn no_assignments_strips_a_stale_managed_block() {
    let tmp = TempDir::new().unwrap();
    write_env_local(tmp.path(), &[("PORT".to_string(), "3000".to_string())]).unwrap();
    write_env_local(tmp.path(), &[]).unwrap();

    let contents = std::fs::read_to_string(tmp.path().join(ENV_LOCAL_FILE)).unwrap();
    assert!(
        !contents.contains("PORT=3000"),
        "stale ports must not survive; got {contents:?}"
    );
}

// --- copy_env_files ---

#[test]
fn declared_files_are_copied_into_the_worktree() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let worktree = tmp.path().join("wt");
    std::fs::create_dir_all(repo.join("config")).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(repo.join(".env"), "SECRET=abc\n").unwrap();
    std::fs::write(repo.join("config/.env.dev"), "DEV=1\n").unwrap();

    let warnings = copy_env_files(
        &repo,
        &worktree,
        &WorktreeEnvConfig {
            copy: vec![".env".to_string(), "config/.env.dev".to_string()],
        },
    )
    .unwrap();

    assert!(warnings.is_empty(), "got {warnings:?}");
    assert_eq!(
        std::fs::read_to_string(worktree.join(".env")).unwrap(),
        "SECRET=abc\n"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("config/.env.dev")).unwrap(),
        "DEV=1\n"
    );
}

#[test]
fn missing_declared_file_warns_and_continues() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let worktree = tmp.path().join("wt");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(repo.join(".env"), "SECRET=abc\n").unwrap();

    let warnings = copy_env_files(
        &repo,
        &worktree,
        &WorktreeEnvConfig {
            copy: vec![".env.absent".to_string(), ".env".to_string()],
        },
    )
    .unwrap();

    assert_eq!(warnings.len(), 1, "got {warnings:?}");
    assert!(warnings[0].contains(".env.absent"));
    assert!(
        worktree.join(".env").exists(),
        "the present file is still copied"
    );
}

#[test]
fn entries_escaping_the_repository_are_rejected() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let worktree = tmp.path().join("wt");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(tmp.path().join("outside.env"), "LEAK=1\n").unwrap();

    let warnings = copy_env_files(
        &repo,
        &worktree,
        &WorktreeEnvConfig {
            copy: vec!["../outside.env".to_string(), "/etc/hosts".to_string()],
        },
    )
    .unwrap();

    assert_eq!(warnings.len(), 2, "got {warnings:?}");
    assert!(!worktree.join("outside.env").exists());
    assert!(!worktree.join("hosts").exists());
}

// --- provision_worktree ---

#[test]
fn absent_configuration_provisions_nothing() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let worktree = tmp.path().join("wt");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(repo.join(".env"), "SECRET=abc\n").unwrap();

    let result =
        provision_worktree(&repo, &worktree, "feat-x", &WorktreeConfig::default(), 0).unwrap();

    assert_eq!(result, Provisioned::default());
    assert!(!worktree.join(".env").exists());
    assert!(!worktree.join(ENV_LOCAL_FILE).exists());
}

#[test]
fn port_allocation_never_mutates_the_copied_env_file() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let worktree = tmp.path().join("wt");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(repo.join(".env"), "PORT=3000\nSECRET=abc\n").unwrap();

    let config = WorktreeConfig {
        env: Some(WorktreeEnvConfig {
            copy: vec![".env".to_string()],
        }),
        ports: Some(ports(3000, 10, &["PORT"])),
        hooks: None,
        shared_deps: None,
    };
    let result = provision_worktree(&repo, &worktree, "feat-x", &config, 2).unwrap();

    assert_eq!(result.runtime_slot, Some(2));
    assert_eq!(
        std::fs::read_to_string(worktree.join(".env")).unwrap(),
        std::fs::read_to_string(repo.join(".env")).unwrap(),
        "the copied .env stays byte-for-byte identical to the source"
    );
    let local = std::fs::read_to_string(worktree.join(ENV_LOCAL_FILE)).unwrap();
    assert!(local.contains("PORT=3020"), "got {local:?}");
}

#[test]
fn env_only_configuration_records_no_slot() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let worktree = tmp.path().join("wt");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(repo.join(".env"), "SECRET=abc\n").unwrap();

    let config = WorktreeConfig {
        env: Some(WorktreeEnvConfig {
            copy: vec![".env".to_string()],
        }),
        ports: None,
        hooks: None,
        shared_deps: None,
    };
    let result = provision_worktree(&repo, &worktree, "feat-x", &config, 7).unwrap();

    assert_eq!(result.runtime_slot, None);
    assert!(worktree.join(".env").exists());
    assert!(!worktree.join(ENV_LOCAL_FILE).exists());
}

// --- hook placeholder substitution ---

#[test]
fn both_placeholders_are_substituted() {
    let substituted = substitute_placeholders(
        "db-branch.sh {worktree_id} --checkout {worktree_path}",
        "feat-auth-flow",
        Path::new("/repo/.git-paw/worktrees/feat-auth-flow"),
    );

    assert_eq!(
        substituted,
        "db-branch.sh feat-auth-flow --checkout /repo/.git-paw/worktrees/feat-auth-flow"
    );
}

#[test]
fn a_command_with_no_placeholder_is_unchanged() {
    let raw = "docker compose up -d";

    assert_eq!(
        substitute_placeholders(raw, "feat-auth-flow", Path::new("/repo/wt")),
        raw
    );
}

#[test]
fn every_occurrence_of_a_placeholder_is_substituted() {
    // A teardown script that names the resource twice (once to look it up, once
    // to log it) must not be left with a literal `{worktree_id}` in the second
    // position.
    let substituted = substitute_placeholders(
        "drop.sh {worktree_id} && echo dropped {worktree_id}",
        "fix-42",
        Path::new("/repo/wt"),
    );

    assert_eq!(substituted, "drop.sh fix-42 && echo dropped fix-42");
}

// --- on_create hook: argv, stdout parsing, failure policy ---

/// A worktree config carrying only an `on_create` hook.
fn on_create(command: &str) -> WorktreeConfig {
    WorktreeConfig {
        env: None,
        ports: None,
        hooks: Some(crate::config::WorktreeHooksConfig {
            on_create: Some(command.to_string()),
            on_remove: None,
        }),
        shared_deps: None,
    }
}

/// A repo + worktree pair under a fresh temp dir.
fn sandbox() -> (TempDir, PathBuf, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let worktree = tmp.path().join("wt");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    (tmp, repo, worktree)
}

#[test]
fn the_hook_runs_in_the_worktree_with_placeholders_expanded() {
    let (_tmp, repo, worktree) = sandbox();
    let runner = FakeCommandRunner::succeeding("");

    provision_worktree_with(
        &runner,
        &repo,
        &worktree,
        "feat/auth-flow",
        &on_create("db-branch.sh {worktree_id}"),
        0,
    )
    .unwrap();

    let calls = runner.calls();
    assert_eq!(calls.len(), 1, "exactly one hook invocation; got {calls:?}");
    let (program, argv) = &calls[0];
    assert_eq!(program, "/bin/sh");
    assert_eq!(argv[0], "-c");
    assert!(
        argv[1].contains("db-branch.sh feat-auth-flow"),
        "the id placeholder must be expanded; got {:?}",
        argv[1]
    );
    assert!(
        argv[1].starts_with(&format!("cd {}", shell_quote(&worktree.to_string_lossy()))),
        "the hook must start in the worktree; got {:?}",
        argv[1]
    );
}

#[test]
fn hook_output_is_merged_into_the_managed_block() {
    let (_tmp, repo, worktree) = sandbox();
    let runner = FakeCommandRunner::succeeding("DATABASE_URL=postgres://localhost/paw_wt1\n");

    let result =
        provision_worktree_with(&runner, &repo, &worktree, "wt1", &on_create("provision"), 0)
            .unwrap();

    let contents = std::fs::read_to_string(worktree.join(ENV_LOCAL_FILE)).unwrap();
    assert_eq!(
        contents,
        format!(
            "{MANAGED_BLOCK_START}\nDATABASE_URL=postgres://localhost/paw_wt1\n\
             {MANAGED_BLOCK_END}\n"
        )
    );
    assert_eq!(result.hook_env_keys, vec!["DATABASE_URL".to_string()]);
}

#[test]
fn ports_and_hook_keys_share_one_managed_block() {
    let (_tmp, repo, worktree) = sandbox();
    std::fs::write(
        worktree.join(ENV_LOCAL_FILE),
        "USER_SETTING=keep-me\nSECOND=also-keep\n",
    )
    .unwrap();
    let runner = FakeCommandRunner::succeeding("DATABASE_URL=postgres://localhost/wt\n");
    let mut config = on_create("provision");
    config.ports = Some(ports(3000, 10, &["PORT"]));

    provision_worktree_with(&runner, &repo, &worktree, "wt", &config, 1).unwrap();

    let contents = std::fs::read_to_string(worktree.join(ENV_LOCAL_FILE)).unwrap();
    assert_eq!(
        contents,
        format!(
            "USER_SETTING=keep-me\nSECOND=also-keep\n{MANAGED_BLOCK_START}\n\
             PORT=3010\nDATABASE_URL=postgres://localhost/wt\n{MANAGED_BLOCK_END}\n"
        ),
        "ports and hook keys share one block and user content is untouched"
    );
}

#[test]
fn non_assignment_output_is_ignored() {
    let (_tmp, repo, worktree) = sandbox();
    let runner = FakeCommandRunner::succeeding(
        "Creating branch...\n\nDATABASE_URL=postgres://localhost/wt\n\
         done in 1.2s\n9INVALID=x\nno-equals-here\n",
    );

    let result =
        provision_worktree_with(&runner, &repo, &worktree, "wt", &on_create("provision"), 0)
            .unwrap();

    assert_eq!(result.hook_env_keys, vec!["DATABASE_URL".to_string()]);
    let contents = std::fs::read_to_string(worktree.join(ENV_LOCAL_FILE)).unwrap();
    for noise in ["Creating branch", "done in", "9INVALID", "no-equals-here"] {
        assert!(
            !contents.contains(noise),
            "{noise:?} leaked into {contents:?}"
        );
    }
}

#[test]
fn a_value_containing_equals_signs_is_kept_verbatim() {
    let (_tmp, repo, worktree) = sandbox();
    let runner = FakeCommandRunner::succeeding("DSN=postgres://h/db?sslmode=require&x=1\n");

    provision_worktree_with(&runner, &repo, &worktree, "wt", &on_create("provision"), 0).unwrap();

    let contents = std::fs::read_to_string(worktree.join(ENV_LOCAL_FILE)).unwrap();
    assert!(
        contents.contains("DSN=postgres://h/db?sslmode=require&x=1"),
        "got {contents:?}"
    );
}

#[test]
fn re_provisioning_with_a_hook_is_idempotent() {
    let (_tmp, repo, worktree) = sandbox();
    let runner = FakeCommandRunner::succeeding("DATABASE_URL=postgres://localhost/wt\n");
    let mut config = on_create("provision");
    config.ports = Some(ports(3000, 10, &["PORT"]));

    provision_worktree_with(&runner, &repo, &worktree, "wt", &config, 0).unwrap();
    let first = std::fs::read_to_string(worktree.join(ENV_LOCAL_FILE)).unwrap();
    provision_worktree_with(&runner, &repo, &worktree, "wt", &config, 0).unwrap();
    let second = std::fs::read_to_string(worktree.join(ENV_LOCAL_FILE)).unwrap();

    assert_eq!(first, second);
    assert_eq!(second.matches(MANAGED_BLOCK_START).count(), 1);
}

#[test]
fn a_secret_value_never_reaches_the_reported_outcome() {
    // The hook's whole purpose is to surface a credential, so `Provisioned`
    // must carry the key and nothing else — anything a caller can print or
    // format is a potential log line.
    let (_tmp, repo, worktree) = sandbox();
    let secret = "postgres://admin:hunter2@localhost/paw_wt1";
    let runner = FakeCommandRunner::succeeding(&format!("DATABASE_URL={secret}\n"));

    let result =
        provision_worktree_with(&runner, &repo, &worktree, "wt", &on_create("provision"), 0)
            .unwrap();

    let rendered = format!("{result:?} {}", result.hook_summary().unwrap());
    assert!(
        !rendered.contains("hunter2") && !rendered.contains(secret),
        "the value leaked into {rendered:?}"
    );
    assert!(rendered.contains("DATABASE_URL"), "the key should be named");
    // ...and the value did land where it belongs.
    let contents = std::fs::read_to_string(worktree.join(ENV_LOCAL_FILE)).unwrap();
    assert!(contents.contains(secret), "got {contents:?}");
}

#[test]
fn a_failing_on_create_reports_its_status_and_stderr() {
    let (_tmp, repo, worktree) = sandbox();
    let runner = FakeCommandRunner::failing("could not reach the database host");

    let err = provision_worktree_with(&runner, &repo, &worktree, "wt", &on_create("provision"), 0)
        .unwrap_err();

    let message = err.to_string();
    assert!(message.contains("on_create"), "got {message}");
    assert!(message.contains("exit 1"), "got {message}");
    assert!(
        message.contains("could not reach the database host"),
        "got {message}"
    );
}

#[test]
fn a_failing_on_create_never_echoes_its_stdout() {
    // Failure reporting surfaces stderr; stdout is the secret-bearing channel
    // and must stay out of the error a caller will print.
    let (_tmp, repo, worktree) = sandbox();
    let runner = FakeCommandRunner::scripted(|_, _| {
        Ok(crate::command_runner::CommandOutput {
            success: false,
            code: Some(3),
            stdout: b"DATABASE_URL=postgres://admin:hunter2@localhost/db\n".to_vec(),
            stderr: b"provisioning aborted".to_vec(),
            ..Default::default()
        })
    });

    let err = provision_worktree_with(&runner, &repo, &worktree, "wt", &on_create("provision"), 0)
        .unwrap_err();

    let message = err.to_string();
    assert!(
        !message.contains("hunter2"),
        "the value leaked into {message}"
    );
    assert!(message.contains("exit 3"), "got {message}");
}

#[test]
fn an_absent_hook_runs_no_command() {
    let (_tmp, repo, worktree) = sandbox();
    let runner = FakeCommandRunner::succeeding("DATABASE_URL=should-not-happen\n");

    let result = provision_worktree_with(
        &runner,
        &repo,
        &worktree,
        "wt",
        &WorktreeConfig::default(),
        0,
    )
    .unwrap();

    assert!(runner.calls().is_empty(), "no hook was configured");
    assert_eq!(result, Provisioned::default());
    assert!(!worktree.join(ENV_LOCAL_FILE).exists());
}

#[test]
fn the_worktree_id_is_the_branch_derived_slug() {
    // The id a hook receives is the same slug that names the worktree's
    // directory under `.git-paw/worktrees/`, so a script can correlate the two.
    assert_eq!(worktree_id("feat/auth-flow"), "feat-auth-flow");
}

// --- on_remove hook: argv and non-blocking failure policy ---

#[test]
fn the_remove_hook_runs_in_the_worktree_with_placeholders_expanded() {
    let (_tmp, _repo, worktree) = sandbox();
    let runner = FakeCommandRunner::succeeding("");

    let warning = run_remove_hook_with(
        &runner,
        "drop-db.sh {worktree_id} --at {worktree_path}",
        "feat/auth-flow",
        &worktree,
    );

    assert!(warning.is_none(), "a successful hook warns about nothing");
    let calls = runner.calls();
    assert_eq!(calls.len(), 1, "exactly one hook invocation; got {calls:?}");
    let (program, argv) = &calls[0];
    assert_eq!(program, "/bin/sh");
    assert_eq!(argv[0], "-c");
    assert_eq!(
        argv[1],
        format!(
            "cd {q} && drop-db.sh feat-auth-flow --at {path}",
            q = shell_quote(&worktree.to_string_lossy()),
            path = worktree.display()
        )
    );
}

#[test]
fn a_failing_on_remove_returns_a_warning_naming_its_status_and_stderr() {
    // The warning is *returned*, not raised: the caller keeps removing the
    // worktree, so a resource git-paw could not drop never strands a checkout.
    let (_tmp, _repo, worktree) = sandbox();
    let runner = FakeCommandRunner::failing("database paw_wt1 does not exist");

    let warning = run_remove_hook_with(&runner, "drop-db.sh", "wt1", &worktree)
        .expect("a non-zero hook must produce a warning");

    assert!(warning.contains("on_remove"), "got {warning}");
    assert!(warning.contains("exit 1"), "got {warning}");
    assert!(
        warning.contains("database paw_wt1 does not exist"),
        "got {warning}"
    );
}

#[test]
fn an_unspawnable_on_remove_returns_a_warning_rather_than_failing() {
    let (_tmp, _repo, worktree) = sandbox();
    let runner = FakeCommandRunner::scripted(|_, _| {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no such shell",
        ))
    });

    let warning = run_remove_hook_with(&runner, "drop-db.sh", "wt1", &worktree)
        .expect("a hook that cannot spawn must produce a warning");

    assert!(warning.contains("no such shell"), "got {warning}");
}

// --- shared caches: forbidden outputs ---

#[test]
fn every_forbidden_output_is_refused_as_equal_and_inside() {
    for output in FORBIDDEN_OUTPUTS {
        for path in [
            (*output).to_string(),
            format!("{output}/debug"),
            format!("packages/web/{output}"),
        ] {
            assert_eq!(
                forbidden_component(Path::new(&path)),
                Some(*output),
                "{path} must be refused"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn every_forbidden_output_is_found_inside_a_containing_directory() {
    for output in FORBIDDEN_OUTPUTS {
        let tmp = TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("pkgs").join(output).join("x")).unwrap();
        assert_eq!(
            find_forbidden_below(tmp.path()),
            Some(Path::new("pkgs").join(output)),
            "{output} below the entry must be found"
        );
    }
}

#[test]
fn an_unrelated_path_is_not_forbidden() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir_all(tmp.path().join("archives/v1")).unwrap();
    std::fs::write(tmp.path().join("archives/target"), "a file, not a dir").unwrap();

    assert_eq!(
        forbidden_component(Path::new(".offline-cache/archives")),
        None
    );
    assert_eq!(forbidden_component(Path::new("targets")), None);
    assert_eq!(find_forbidden_below(tmp.path()), None);
}

// --- shared caches: plan_shared_links ---

fn linkable() -> LinkFacts {
    LinkFacts {
        ignore: IgnoreState::Ignored,
        tracked: false,
        contains_forbidden: None,
        exists_in_worktree: false,
        main_tree: MainTreeState::Directory,
    }
}

fn plan_one(entry: &str, facts: &LinkFacts) -> LinkDecision {
    let mut plan = plan_shared_links(&[entry.to_string()], |_| Ok(facts.clone()));
    assert_eq!(plan.len(), 1);
    plan.remove(0)
}

#[test]
fn a_safe_entry_is_linked_or_created_then_linked() {
    assert_eq!(
        plan_one("cache/pkgs", &linkable()),
        LinkDecision::Link(PathBuf::from("cache/pkgs"))
    );
    assert_eq!(
        plan_one(
            "./cache/pkgs",
            &LinkFacts {
                main_tree: MainTreeState::Missing,
                ..linkable()
            }
        ),
        LinkDecision::CreateThenLink(PathBuf::from("cache/pkgs"))
    );
}

#[test]
fn every_refusal_skips_with_a_warning_naming_the_entry_and_reason() {
    let cases: &[(&str, LinkFacts, &str)] = &[
        ("../shared", linkable(), "stay inside the repository"),
        ("/abs/cache", linkable(), "stay inside the repository"),
        ("", linkable(), "stay inside the repository"),
        (
            "cache",
            LinkFacts {
                ignore: IgnoreState::NotIgnored,
                ..linkable()
            },
            "not ignored",
        ),
        (
            ".pip-wheels",
            LinkFacts {
                ignore: IgnoreState::DirectoryPatternOnly,
                ..linkable()
            },
            "drop the trailing slash",
        ),
        (
            "cache",
            LinkFacts {
                main_tree: MainTreeState::ThroughSymlink,
                ..linkable()
            },
            "is a symlink in the main working tree",
        ),
        (
            "vendor",
            LinkFacts {
                tracked: true,
                ..linkable()
            },
            "tracked files",
        ),
        ("node_modules", linkable(), "build or install output"),
        ("target/debug", linkable(), "build or install output"),
        (
            "pkgs",
            LinkFacts {
                contains_forbidden: Some(PathBuf::from("a/.venv")),
                ..linkable()
            },
            "contains build or install output ('pkgs/a/.venv')",
        ),
        (
            "cache",
            LinkFacts {
                exists_in_worktree: true,
                ..linkable()
            },
            "already exists",
        ),
        (
            "cache",
            LinkFacts {
                main_tree: MainTreeState::NotDirectory,
                ..linkable()
            },
            "other than a directory",
        ),
    ];
    for (entry, facts, reason) in cases {
        let LinkDecision::Skip(warning) = plan_one(entry, facts) else {
            panic!("'{entry}' must be skipped");
        };
        assert!(
            warning.contains(&format!("'{entry}'")) && warning.contains(reason),
            "'{entry}': expected reason {reason:?}; got {warning:?}"
        );
    }
}

#[test]
fn a_facts_error_skips_only_that_entry() {
    let plan = plan_shared_links(&["bad".to_string(), "good".to_string()], |p| {
        if p == Path::new("bad") {
            Err("git check-ignore failed".to_string())
        } else {
            Ok(linkable())
        }
    });
    assert!(matches!(&plan[0], LinkDecision::Skip(w) if w.contains("git check-ignore failed")));
    assert_eq!(plan[1], LinkDecision::Link(PathBuf::from("good")));
}

#[test]
fn a_duplicate_entry_is_decided_once() {
    let plan = plan_shared_links(
        &[
            "cache".to_string(),
            "./cache".to_string(),
            "cache/".to_string(),
        ],
        |_| Ok(linkable()),
    );
    assert_eq!(plan, vec![LinkDecision::Link(PathBuf::from("cache"))]);
}

#[cfg(unix)]
#[test]
fn main_tree_state_refuses_a_symlinked_parent_or_entry() {
    let tmp = TempDir::new().unwrap();
    let main = tmp.path().join("main");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(main.join("real/dir")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(main.join("file"), "x").unwrap();
    std::os::unix::fs::symlink(&outside, main.join("cache")).unwrap();

    for (relative, expected) in [
        ("real/dir", MainTreeState::Directory),
        ("real/missing", MainTreeState::Missing),
        ("file", MainTreeState::NotDirectory),
        ("file/below", MainTreeState::NotDirectory),
        ("cache", MainTreeState::ThroughSymlink),
        ("cache/pkgs", MainTreeState::ThroughSymlink),
    ] {
        assert_eq!(
            main_tree_state(&main, Path::new(relative)),
            expected,
            "{relative}"
        );
    }
}

#[test]
fn path_only_refusals_never_probe_git_or_the_filesystem() {
    let plan = plan_shared_links(
        &["../shared".to_string(), "node_modules".to_string()],
        |p| panic!("facts must not be gathered for {}", p.display()),
    );
    assert!(plan.iter().all(|d| matches!(d, LinkDecision::Skip(_))));
}

// --- shared caches: unlink on teardown ---

#[cfg(unix)]
#[test]
fn unlinking_removes_only_links_into_the_main_tree() {
    let (tmp, repo, worktree) = sandbox();
    std::fs::create_dir_all(repo.join("cache")).unwrap();
    std::fs::write(repo.join("cache/blob"), "kept").unwrap();
    let elsewhere = tmp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(repo.join("cache"), worktree.join("cache")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, worktree.join("other")).unwrap();
    std::fs::create_dir_all(worktree.join("plain")).unwrap();
    // A link left by an earlier config, no longer declared.
    std::fs::create_dir_all(repo.join("stale")).unwrap();
    std::os::unix::fs::symlink(repo.join("stale"), worktree.join("stale")).unwrap();
    // A link into the worktree itself is the checkout's own business.
    std::os::unix::fs::symlink(worktree.join("plain"), worktree.join("self")).unwrap();

    let warnings = unlink_shared_caches(
        &repo,
        &worktree,
        &[
            "cache".into(),
            "other".into(),
            "plain".into(),
            "absent".into(),
        ],
    );

    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(std::fs::symlink_metadata(worktree.join("cache")).is_err());
    assert!(std::fs::symlink_metadata(worktree.join("stale")).is_err());
    assert!(std::fs::symlink_metadata(worktree.join("self")).is_ok());
    assert!(std::fs::symlink_metadata(worktree.join("other")).is_ok());
    assert!(worktree.join("plain").is_dir());
    assert_eq!(
        std::fs::read_to_string(repo.join("cache/blob")).unwrap(),
        "kept"
    );
}

#[cfg(unix)]
#[test]
fn a_tracked_relative_symlink_resolving_into_the_main_tree_survives_unlinking() {
    let tmp = TempDir::new().unwrap();
    let main = tmp.path().join("main");
    // Child placement: the worktree lives inside the main checkout.
    let worktree = main.join(".git-paw/worktrees/wt");
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::create_dir_all(main.join(".git-paw/worktrees/other")).unwrap();
    std::os::unix::fs::symlink("../other", worktree.join("x")).unwrap();
    std::fs::create_dir_all(main.join("cache")).unwrap();
    std::os::unix::fs::symlink(main.join("cache"), worktree.join("cache")).unwrap();

    let warnings = unlink_shared_caches(&main, &worktree, &["cache".into()]);

    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(
        std::fs::symlink_metadata(worktree.join("x")).is_ok(),
        "a checkout's own symlink must not be removed"
    );
    assert!(std::fs::symlink_metadata(worktree.join("cache")).is_err());
}
