//! Spec selection for a spec-driven launch: the `--from-all-specs` /
//! `--specs` flag pair resolved into a [`SpecMode`], and the filter that
//! applies it to the discovered specs.

use crate::error::PawError;
use crate::interactive;

/// Spec selection mode resolved from the `--from-all-specs` and `--specs`
/// CLI flags. The mode controls how the discovered `SpecEntry` set is
/// filtered before launching worktrees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpecMode {
    /// No spec mode requested — fall through to the regular branch flow.
    None,
    /// `--from-all-specs` (or its hidden `--from-specs` alias) — launch
    /// every discovered spec.
    All,
    /// Bare `--specs` — open the multi-select picker (TTY required).
    Picker,
    /// `--specs NAME[,NAME...]` — narrow to the supplied names.
    Narrow(Vec<String>),
}

impl SpecMode {
    /// Converts the parsed `(from_all_specs, specs)` flag pair into a
    /// `SpecMode`. Mutual exclusion is enforced at the clap layer, so this
    /// translation is total.
    pub fn from_flags(from_all_specs: bool, specs: Option<&[String]>) -> Self {
        if from_all_specs {
            return Self::All;
        }
        match specs {
            None => Self::None,
            Some([]) => Self::Picker,
            Some(values) => Self::Narrow(values.to_vec()),
        }
    }
}

/// Discovers the specs a launch in `mode` chooses from. `SpecMode::All`
/// takes the format's wave under `[specs] wave` (for Spec Kit, one feature by
/// default) and prints each held-back or human-waiting spec on stderr through
/// `out`; every other mode scans every pending spec.
///
/// # Errors
///
/// A scan error, [`PawError::ConfigError`] when two launched or held
/// branches derive one broker agent id, or [`PawError::NotAttempted`] when
/// the wave launches nothing because it waits on a human.
pub(crate) fn discover_specs(
    mode: &SpecMode,
    config: &crate::config::PawConfig,
    repo_root: &std::path::Path,
    specs_format: Option<crate::specs::SpecBackendKind>,
    out: &mut dyn super::Output,
) -> Result<Vec<crate::specs::SpecEntry>, PawError> {
    if *mode != SpecMode::All {
        return crate::specs::scan_specs_with_override(config, repo_root, specs_format);
    }
    let plan = crate::specs::plan_all_specs(config, repo_root, specs_format)?;
    for line in plan.report_lines() {
        out.warn(&line);
    }
    // A held feature launches beside this wave's agents later, so its
    // branches must not derive one of their broker agent ids either.
    if config.broker.enabled {
        let branches: Vec<&str> = plan
            .launch
            .iter()
            .chain(&plan.held_entries)
            .map(|e| e.branch.as_str())
            .collect();
        if let Some(clash) = crate::broker::messages::ensure_distinct_agent_ids(&branches, &[]) {
            return Err(PawError::ConfigError(clash.to_string()));
        }
    }
    if plan.launch.is_empty() && !plan.waiting.is_empty() {
        return Err(PawError::NotAttempted(
            "nothing to launch: the current wave waits on a human; complete the [HUMAN] \
             tasks named above, then launch again"
                .to_string(),
        ));
    }
    Ok(plan.launch)
}

/// Applies the `SpecMode` filter to the discovered `SpecEntry` set.
///
/// - `SpecMode::None` and `SpecMode::All` return the input unchanged.
/// - `SpecMode::Picker` requires an interactive terminal: with `interactive`
///   false this returns a `PawError::SpecError` directing the user at the
///   explicit forms; otherwise the caller-supplied `prompter` runs the
///   picker.
/// - `SpecMode::Narrow(names)` resolves each name against the discovered
///   set via `crate::specs::resolve::resolve_specs`.
pub(crate) fn apply_spec_mode(
    mode: &SpecMode,
    discovered: Vec<crate::specs::SpecEntry>,
    prompter: &dyn interactive::Prompter,
    interactive: bool,
) -> Result<Vec<crate::specs::SpecEntry>, PawError> {
    match mode {
        SpecMode::None | SpecMode::All => Ok(discovered),
        SpecMode::Picker => {
            if !interactive {
                return Err(PawError::SpecError(
                    "--specs without values requires an interactive terminal\n  \
                     Use `--specs NAME[,NAME...]` to narrow explicitly, or\n  \
                     `--from-all-specs` to launch every discovered spec."
                        .to_string(),
                ));
            }
            prompter.select_specs(&discovered)
        }
        SpecMode::Narrow(names) => crate::specs::resolve::resolve_specs(&discovered, names),
    }
}

/// The CLI's remedy at the end of the uncommitted-spec refusal; an MCP
/// client, which has no `--force`, gets [`UNCOMMITTED_SPECS_MCP_HINT`].
pub(crate) const UNCOMMITTED_SPECS_CLI_HINT: &str =
    "commit them first, or pass --force to launch anyway";

/// The end of a dry run's uncommitted-spec warning that names the CLI flag;
/// the MCP wording drops it.
pub(crate) const UNCOMMITTED_SPECS_DRY_RUN_CLI_TAIL: &str = " without --force";

/// The MCP wording of [`UNCOMMITTED_SPECS_CLI_HINT`].
pub(crate) const UNCOMMITTED_SPECS_MCP_HINT: &str =
    "commit them first, then start the session again";

/// Refuses a launch from `specs` when any of them is untracked or has
/// uncommitted changes, unless `force` is set: worktree agents are cut from a
/// commit and would not see them. With `force`, prints one line through `out`
/// and lets the launch proceed; a `dry_run` preview prints one line saying a
/// launch would refuse and continues. Each spec is checked where its format
/// keeps it, under the specs directory `config` (and `--specs-format`)
/// resolve; a spec outside the repository is not checked.
///
/// # Errors
///
/// [`PawError::NotAttempted`] naming each spec and `--force`, or the error of
/// a `git status` that could not run.
pub(crate) fn refuse_uncommitted_specs(
    config: &crate::config::PawConfig,
    repo_root: &std::path::Path,
    specs_format: Option<crate::specs::SpecBackendKind>,
    specs: &[crate::specs::SpecEntry],
    force: bool,
    dry_run: bool,
    out: &mut dyn super::Output,
) -> Result<(), PawError> {
    let Some(resolved) = crate::specs::resolve_specs_dir(config, specs_format, repo_root)? else {
        return Ok(());
    };
    let locations = crate::specs::locate_specs(&repo_root.join(&resolved.dir), specs);
    let uncommitted = crate::git::check_uncommitted_specs(repo_root, specs, &locations)?;
    if uncommitted.is_empty() {
        return Ok(());
    }
    if force {
        out.warn(&format!(
            "warning: uncommitted changes in {} ignored because of --force",
            uncommitted.join(", ")
        ));
        return Ok(());
    }
    if dry_run {
        out.warn(&format!(
            "warning: uncommitted changes in {}; a launch would refuse them\
             {UNCOMMITTED_SPECS_DRY_RUN_CLI_TAIL}",
            uncommitted.join(", ")
        ));
        return Ok(());
    }
    Err(PawError::NotAttempted(format!(
        "{} spec(s) have uncommitted changes and worktree agents would not see them: {}\n\
         {UNCOMMITTED_SPECS_CLI_HINT}",
        uncommitted.len(),
        uncommitted.join(", ")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_mode_from_flags_translates_each_combination() {
        assert_eq!(SpecMode::from_flags(true, None), SpecMode::All);
        assert_eq!(SpecMode::from_flags(false, None), SpecMode::None);
        let empty: Vec<String> = Vec::new();
        assert_eq!(SpecMode::from_flags(false, Some(&empty)), SpecMode::Picker);
        let names = vec!["add-auth".to_string(), "fix-session".to_string()];
        assert_eq!(
            SpecMode::from_flags(false, Some(&names)),
            SpecMode::Narrow(names)
        );
    }

    /// `--from-specs` discovery (`SpecMode::All`): no `[specs]` section is an
    /// error naming it; an empty directory or only finished markdown specs
    /// discover nothing (`start` then says "No pending specs found."); a
    /// pending spec of either format is discovered under its id, with the
    /// `spec/` branch.
    #[test]
    fn from_specs_discovery_per_config_and_spec_state() {
        use crate::commands::CaptureOutput;
        use crate::config::{PawConfig, SpecsConfig};

        let specs = |dir: &str, ty: &str| PawConfig {
            specs: Some(SpecsConfig {
                dir: Some(dir.to_string()),
                spec_type: Some(ty.to_string()),
                wave: None,
            }),
            ..PawConfig::default()
        };
        let discover = |config: &PawConfig, root: &std::path::Path| {
            discover_specs(
                &SpecMode::All,
                config,
                root,
                None,
                &mut CaptureOutput::default(),
            )
        };

        let repo = tempfile::tempdir().unwrap();
        let err = discover(&PawConfig::default(), repo.path()).unwrap_err();
        assert!(err.to_string().contains("[specs]"), "{err}");

        let openspec = specs("openspec/changes", "openspec");
        std::fs::create_dir_all(repo.path().join("openspec/changes")).unwrap();
        assert!(discover(&openspec, repo.path()).unwrap().is_empty());
        let change = repo.path().join("openspec/changes/add-auth");
        std::fs::create_dir_all(&change).unwrap();
        std::fs::write(change.join("tasks.md"), "Implement authentication\n").unwrap();
        let found = discover(&openspec, repo.path()).unwrap();
        let ids: Vec<_> = found
            .iter()
            .map(|e| (e.id.as_str(), e.branch.as_str()))
            .collect();
        assert_eq!(ids, [("add-auth", "spec/add-auth")]);

        let markdown = specs("specs", "markdown");
        let md = repo.path().join("specs/add-auth.md");
        std::fs::create_dir_all(repo.path().join("specs")).unwrap();
        std::fs::write(&md, "---\npaw_status: done\n---\nAlready implemented\n").unwrap();
        assert!(discover(&markdown, repo.path()).unwrap().is_empty());
        std::fs::write(
            &md,
            "---\npaw_status: pending\n---\nImplement authentication\n",
        )
        .unwrap();
        let found = discover(&markdown, repo.path()).unwrap();
        let ids: Vec<_> = found.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["add-auth"]);
    }
}
