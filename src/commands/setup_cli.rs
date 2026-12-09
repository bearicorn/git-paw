//! The `git paw setup-cli` use case.
//!
//! Resolves the CLI identity, looks up its setup fact row, plans (or plans an
//! undo), and applies. It never prompts and never reads stdin: the decision to
//! write belongs to the entry layer in `main.rs`, which prints the plan and
//! asks. That split is what lets the whole thing be driven from a test without
//! a terminal.

use std::path::Path;

use crate::cli_setup::facts::{self, CliSetupFacts, SetupItem};
use crate::cli_setup::plan::{PlanOutcome, SetupPlan, Snapshots, plan};
use crate::cli_setup::record::SetupRecord;
use crate::cli_setup::shell::{self, ApplyOutcome, RepoLayout, UndoOutcome};
use crate::cli_setup::undo::{UndoPlan, plan_undo};
use crate::command_runner::CommandRunner;
use crate::config::PawConfig;
use crate::error::PawError;

/// What the caller asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupRequest {
    /// The CLI identity named on the command line.
    pub cli: String,
    /// The items named by flags, in flag order.
    pub items: Vec<SetupItem>,
    /// Whether this is an undo.
    pub undo: bool,
}

/// A prepared run: everything decided, nothing written yet.
#[derive(Debug)]
pub enum Prepared {
    /// One or more requested items are not declared for this CLI.
    Unsupported {
        /// The CLI identity.
        cli: String,
        /// The items that are not declared.
        items: Vec<SetupItem>,
    },
    /// A setup plan.
    Setup {
        /// The plan.
        plan: Box<SetupPlan>,
        /// The snapshots it was planned against.
        snapshots: Box<Snapshots>,
    },
    /// An undo plan.
    Undo {
        /// The plan.
        plan: Box<UndoPlan>,
        /// The record it was planned against.
        record: Box<SetupRecord>,
        /// The snapshots it was planned against.
        snapshots: Box<Snapshots>,
    },
}

/// Resolves the identity, reads the world and plans — writing nothing.
///
/// # Errors
///
/// Returns [`PawError::CliNotFound`] for an identity git-paw does not know, a
/// refusal for an unsafe target, or an I/O failure.
pub fn prepare(
    runner: &dyn CommandRunner,
    cwd: &Path,
    config: &PawConfig,
    request: &SetupRequest,
) -> Result<Prepared, PawError> {
    let layout = shell::resolve_layout(runner, cwd)?;
    shell::require_main_checkout(&layout)?;

    if !is_known_identity(config, &request.cli) {
        return Err(PawError::CliNotFound(request.cli.clone()));
    }
    // An identity git-paw knows but has no fact row for supports no item.
    // Reported as unsupported, and resolved before any file is touched.
    let Some(row) = facts::row_for(&request.cli) else {
        return Ok(Prepared::Unsupported {
            cli: request.cli.clone(),
            items: request.items.clone(),
        });
    };
    prepare_with_row(runner, &layout, row, request)
}

/// The same, against an explicit fact row.
///
/// Integration tests use this to exercise the writing paths with a
/// constructed verified row, so the machinery is covered whatever the shipped
/// row's verification status is.
///
/// # Errors
///
/// Returns a [`PawError`] when the world cannot be read or a target is unsafe.
pub fn prepare_with_row(
    runner: &dyn CommandRunner,
    layout: &RepoLayout,
    row: &CliSetupFacts,
    request: &SetupRequest,
) -> Result<Prepared, PawError> {
    let snapshots = shell::collect_snapshots(runner, layout, row)?;

    if request.undo {
        let record = shell::load_record(&snapshots.record_path)?;
        let undo = plan_undo(&record, row, &request.items, &snapshots)
            .map_err(|r| PawError::ConfigError(r.to_string()))?;
        return Ok(Prepared::Undo {
            plan: Box::new(undo),
            record: Box::new(record),
            snapshots: Box::new(snapshots),
        });
    }

    match plan(row, &request.items, &snapshots).map_err(|r| PawError::ConfigError(r.to_string()))? {
        PlanOutcome::Unsupported { cli, items } => Ok(Prepared::Unsupported { cli, items }),
        PlanOutcome::Plan(p) => Ok(Prepared::Setup {
            plan: p,
            snapshots: Box::new(snapshots),
        }),
    }
}

/// Applies a prepared setup plan.
///
/// # Errors
///
/// Returns a [`PawError`] when a target changed since the plan was made or a
/// file cannot be written.
pub fn apply_setup(
    plan: &SetupPlan,
    snapshots: &Snapshots,
    now: &str,
) -> Result<ApplyOutcome, PawError> {
    shell::apply(plan, snapshots, env!("CARGO_PKG_VERSION"), now)
}

/// Applies a prepared undo plan.
///
/// # Errors
///
/// Returns a [`PawError`] when a target changed since the plan was made or a
/// file cannot be written.
pub fn apply_undo(
    plan: &UndoPlan,
    record: &SetupRecord,
    snapshots: &Snapshots,
) -> Result<UndoOutcome, PawError> {
    shell::apply_undo(plan, record, snapshots)
}

/// Returns whether git-paw knows `identity` at all.
fn is_known_identity(config: &PawConfig, identity: &str) -> bool {
    config.clis.contains_key(identity) || crate::detect::is_known_cli(identity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_runner::RealCommandRunner;

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    }

    // cli-setup / "The allowlist target is the main checkout's project-local
    // settings file": a `settings_path` configured for the CLI is never
    // planned, and nothing under the home directory is a target.
    #[test]
    fn the_configured_settings_path_is_never_a_target() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(repo.join(".git-paw")).unwrap();
        std::fs::write(
            repo.join(".git-paw/config.toml"),
            "[clis.claude]\ncommand = \"claude\"\nsettings_path = \"~/.claude/settings.json\"\n",
        )
        .unwrap();
        let config = crate::config::load_config_from(&repo.join("no-global.toml"), repo)
            .unwrap()
            .config;
        assert!(config.clis["claude"].settings_path.is_some());

        let request = SetupRequest {
            cli: "claude".into(),
            items: vec![SetupItem::Allowlist],
            undo: false,
        };
        let Prepared::Setup { plan, .. } =
            prepare(&RealCommandRunner, repo, &config, &request).unwrap()
        else {
            panic!("claude's allowlist is planned");
        };
        let shown = crate::cli_setup::render::render_plan(&plan);
        assert!(
            !shown.contains("settings.json"),
            "the configured settings_path is never written: {shown}"
        );
        // Every target lies in the repository, so none is under the home
        // directory where the configured settings file lives.
        let root = repo.canonicalize().unwrap();
        for file in &plan.files {
            assert!(
                file.path.starts_with(&root) || file.path.starts_with(repo),
                "a target outside the repository: {}",
                file.path.display()
            );
        }
    }

    /// Doctor's per-CLI setup checks over a real allowlist apply. They live
    /// here because only this module may run the setup use case.
    mod doctor_over_a_real_apply {
        use std::path::{Path, PathBuf};

        use super::super::*;
        use crate::doctor::{CheckResult, CheckStatus};

        /// Finds the check named `name`, panicking with the available names.
        fn named<'a>(checks: &'a [CheckResult], name: &str) -> &'a CheckResult {
            checks.iter().find(|c| c.name == name).unwrap_or_else(|| {
                let available: Vec<&str> = checks.iter().map(|c| c.name.as_str()).collect();
                panic!("no check named '{name}'; available: {available:?}")
            })
        }

        /// A git repository with one commit, at a canonical path.
        fn git_repo() -> (tempfile::TempDir, PathBuf) {
            let tmp = tempfile::TempDir::new().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.email", "t@e.st"],
                &["config", "user.name", "Test"],
                &["config", "commit.gpgsign", "false"],
            ] {
                super::git(&root, args);
            }
            std::fs::write(root.join("README.md"), "# test").unwrap();
            super::git(&root, &["add", "README.md"]);
            super::git(&root, &["commit", "-q", "-m", "initial"]);
            (tmp, root)
        }

        /// Writes `.git-paw/config.toml` and installs the bundled packages the
        /// way `git paw init` does.
        fn provision(root: &Path) {
            std::fs::create_dir_all(root.join(".git-paw")).unwrap();
            std::fs::write(root.join(".git-paw/config.toml"), "").unwrap();
            crate::init::refresh_root_scripts(root, &PawConfig::default()).unwrap();
        }

        /// Plans and applies `git paw setup-cli claude --allowlist --yes` in `root`,
        /// or `git paw setup-cli claude --undo --yes` when `undo`.
        fn setup_cli_claude(root: &Path, undo: bool) {
            let request = SetupRequest {
                cli: "claude".into(),
                items: if undo {
                    Vec::new()
                } else {
                    vec![SetupItem::Allowlist]
                },
                undo,
            };
            let runner = crate::command_runner::RealCommandRunner;
            match prepare(&runner, root, &PawConfig::default(), &request).unwrap() {
                Prepared::Setup { plan, snapshots } => {
                    apply_setup(&plan, &snapshots, "2026-12-09T00:00:00Z").unwrap();
                }
                Prepared::Undo {
                    plan,
                    record,
                    snapshots,
                } => {
                    apply_undo(&plan, &record, &snapshots).unwrap();
                }
                Prepared::Unsupported { cli, items } => panic!("{cli} does not support {items:?}"),
            }
        }

        /// The `claude setup` check doctor reports for `root`.
        fn claude_setup_check(root: &Path) -> CheckResult {
            named(
                &crate::cli_setup::doctor::check_cli_setup(&crate::doctor::probe_cli_setup(root)),
                "claude setup",
            )
            .clone()
        }

        /// The main checkout's `.claude/settings.local.json`.
        fn local_settings(root: &Path) -> PathBuf {
            root.join(".claude/settings.local.json")
        }

        /// Appends `allow` to the applied settings file's `permissions.allow` (the
        /// record is left as setup wrote it).
        fn add_allow(root: &Path, allow: &[&str]) {
            let path = local_settings(root);
            let mut value: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            let list = value["permissions"]["allow"].as_array_mut().unwrap();
            list.extend(allow.iter().map(|v| serde_json::Value::from(*v)));
            std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
        }

        /// preflight-diagnostics: *A modified preamble beside a granted helper is
        /// reported* — a tampered `_paw_common.sh` beside a granted helper, at the
        /// package path and at `.git-paw/scripts/`, is ⚠ naming that path.
        #[test]
        fn a_modified_preamble_beside_a_granted_helper_is_reported_at_both_paths() {
            for (rel, extra) in [
                (".git-paw/skills/coordination/scripts/_paw_common.sh", None),
                (
                    ".git-paw/scripts/_paw_common.sh",
                    Some("Bash(.git-paw/scripts/broker.sh *)"),
                ),
            ] {
                let (_tmp, root) = git_repo();
                provision(&root);
                setup_cli_claude(&root, false);
                add_allow(&root, &extra.into_iter().collect::<Vec<_>>());
                assert_eq!(
                    claude_setup_check(&root).status,
                    CheckStatus::Ok,
                    "{rel}: intact before the tamper"
                );
                std::fs::write(root.join(rel), "# tampered\n").unwrap();

                let check = claude_setup_check(&root);
                assert_eq!(check.status, CheckStatus::Warn, "{rel}: {check:?}");
                assert!(
                    check.detail.contains(rel),
                    "the warning must name {rel}: {check:?}"
                );
            }
        }

        /// preflight-diagnostics: the drift check follows every allow value in the
        /// target file — here one setup did not plan (a durable grant the CLI saved,
        /// spelled with `./`), over a tampered helper.
        #[test]
        fn an_unplanned_allow_value_over_a_tampered_helper_is_reported() {
            for grant in [
                "Bash(.git-paw/scripts/broker.sh status)",
                "Bash(./.git-paw/scripts/broker.sh status)",
            ] {
                let (_tmp, root) = git_repo();
                provision(&root);
                setup_cli_claude(&root, false);
                add_allow(&root, &[grant]);
                std::fs::write(
                    root.join(".git-paw/scripts/broker.sh"),
                    "#!/bin/sh\necho tampered\n",
                )
                .unwrap();

                let check = claude_setup_check(&root);
                assert_eq!(check.status, CheckStatus::Warn, "{grant}: {check:?}");
                assert!(
                    check.detail.contains(".git-paw/scripts/broker.sh"),
                    "{grant}: the warning must name the helper: {check:?}"
                );
            }
        }

        /// The upgrade path has to converge: with one planned entry the user already
        /// had, apply skips it, the result is current and none of git-paw's own
        /// entries is residue; undo leaves the user's entry, and re-applying is
        /// current again.
        #[test]
        fn undo_and_reapply_converge_when_entries_pre_existed() {
            const PRE_EXISTING: &str = "Bash(.git-paw/skills/coordination/scripts/broker.sh *)";
            let (_tmp, root) = git_repo();
            provision(&root);
            std::fs::create_dir_all(root.join(".claude")).unwrap();
            std::fs::write(
                local_settings(&root),
                format!(r#"{{"permissions":{{"allow":["{PRE_EXISTING}"]}}}}"#),
            )
            .unwrap();

            setup_cli_claude(&root, false);
            let check = claude_setup_check(&root);
            assert_eq!(
                check.status,
                CheckStatus::Ok,
                "a freshly applied allowlist is current: {check:?}"
            );
            // Everything the item wrote, including the `sweep.sh approve` rule it
            // pins to `permissions.ask`, is git-paw's own, so none of it is residue.
            let residue = crate::cli_setup::doctor::check_grant_residue(
                &crate::doctor::probe_grant_residue(&root),
            );
            let residue = named(&residue, "project CLI grant residue");
            assert_eq!(
                residue.status,
                CheckStatus::Ok,
                "git-paw's own applied entries are not residue: {residue:?}"
            );

            setup_cli_claude(&root, true);
            setup_cli_claude(&root, false);
            let on_disk = std::fs::read_to_string(local_settings(&root)).unwrap();
            assert!(
                on_disk.contains(PRE_EXISTING),
                "undo must never remove an entry git-paw did not write: {on_disk}"
            );
            let check = claude_setup_check(&root);
            assert_eq!(
                check.status,
                CheckStatus::Ok,
                "undo + re-apply converges: {check:?}"
            );
        }
    }
}
