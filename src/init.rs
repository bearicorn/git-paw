//! Project initialization.
//!
//! Implements `git paw init` — creates `.git-paw/` directory, generates
//! default config, and manages `.gitignore`.

use std::fmt::Write as _;
use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use dialoguer::{Confirm, Input, Select};

use crate::config;
use crate::error::PawError;
use crate::git;
use crate::session;

/// Gitignore entries managed by init: every path git-paw writes under
/// `.git-paw/` except `config.toml`, so `git add .git-paw/` stages only the
/// config. `.git-paw/tmp/` is the repo-local scratch dir (isolated verify
/// worktrees, self-test sessions) — preferred over OS temp because it is
/// OS-independent. An explicit list rather than `.git-paw/*` plus a negation,
/// which would also hide a file a consumer deliberately keeps there.
const GITIGNORE_ENTRIES: &[&str] = &[
    ".git-paw/logs/",
    ".git-paw/tmp/",
    ".git-paw/worktrees/",
    ".git-paw/skills/",
    ".git-paw/scripts/",
    ".git-paw/sessions/",
    ".git-paw/session-summary.md",
    ".git-paw/session-learnings.md",
    ".git-paw/AGENTS.local.md",
    ".git-paw/.sweep-progress",
    ".git-paw/.sweep-stuck-dedup",
    ".git-paw/.add-remove.lock",
];

/// The bundled helper scripts [`run_init`] installs, as
/// `(file name, embedded content)` pairs in install order.
///
/// Derived from the bundled package registry
/// ([`crate::skills::bundled_packages`]): every package's scripts in registry
/// order, each file name once (the shared `_paw_common.sh` preamble every
/// helper-shipping package lists is installed once, first).
///
/// These are also the compatibility copies under `.git-paw/scripts/`.
/// Exposed so diagnostics (`git paw doctor`) and the setup grant table can
/// compare against the running binary's embedded set without duplicating it.
#[must_use]
pub fn bundled_scripts() -> Vec<(&'static str, &'static str)> {
    let mut scripts: Vec<(&'static str, &'static str)> = Vec::new();
    for file in crate::skills::bundled_packages()
        .iter()
        .flat_map(|p| p.scripts)
    {
        if !scripts.iter().any(|(name, _)| *name == file.file_name()) {
            scripts.push((file.file_name(), file.content));
        }
    }
    scripts
}

/// Embedded content of the bundled helper `name`, for tests.
#[cfg(test)]
fn bundled_script(name: &str) -> &'static str {
    bundled_scripts()
        .into_iter()
        .find(|(n, _)| *n == name)
        .map_or("", |(_, content)| content)
}

/// The `.gitignore` entries [`run_init`] guarantees are present.
///
/// Exposed so diagnostics (`git paw doctor`) can report a missing entry
/// against the same canonical list init writes, rather than a second copy
/// that could drift.
#[must_use]
pub fn required_gitignore_entries() -> &'static [&'static str] {
    GITIGNORE_ENTRIES
}

/// Files tracked in the index under one managed `.gitignore` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedGenerated {
    /// The `.gitignore` entry, e.g. `.git-paw/scripts/`.
    pub entry: &'static str,
    /// The tracked files under it, repository-relative.
    pub files: Vec<String>,
}

/// The files tracked in the main checkout's index under the paths init
/// ignores ([`required_gitignore_entries`]), grouped by entry, in entry order.
/// Ignoring a path does not untrack it, so a repository that committed
/// generated files before an entry existed keeps them in the index.
///
/// Read-only: one `git ls-files`. `None` when the main checkout cannot be
/// located or git fails.
#[must_use]
pub fn tracked_generated_files(
    runner: &dyn crate::command_runner::CommandRunner,
    repo_root: &Path,
) -> Option<Vec<TrackedGenerated>> {
    let main = crate::cli_setup::shell::resolve_layout(runner, repo_root)
        .ok()?
        .main_checkout;
    let root = main.display().to_string();
    let mut args = vec!["-C", root.as_str(), "ls-files", "-z", "--"];
    args.extend(GITIGNORE_ENTRIES.iter().copied());
    let out = runner.run("git", &args).ok().filter(|o| o.success)?;
    let listed = String::from_utf8_lossy(&out.stdout);
    let files: Vec<&str> = listed.split('\0').filter(|f| !f.is_empty()).collect();
    Some(
        GITIGNORE_ENTRIES
            .iter()
            .filter_map(|&entry| {
                let under: Vec<String> = files
                    .iter()
                    .filter(|f| {
                        if entry.ends_with('/') {
                            f.starts_with(entry)
                        } else {
                            **f == entry
                        }
                    })
                    .map(ToString::to_string)
                    .collect();
                (!under.is_empty()).then_some(TrackedGenerated {
                    entry,
                    files: under,
                })
            })
            .collect(),
    )
}

/// One line naming the tracked generated files, shared by doctor, init and
/// start.
#[must_use]
pub fn tracked_generated_detail(tracked: &[TrackedGenerated]) -> String {
    const SHOWN: usize = 10;
    let files: Vec<&str> = tracked
        .iter()
        .flat_map(|t| t.files.iter().map(String::as_str))
        .collect();
    let mut named = files
        .iter()
        .take(SHOWN)
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    if files.len() > SHOWN {
        let _ = write!(named, " and {} more", files.len() - SHOWN);
    }
    let noun = if files.len() == 1 {
        "file is"
    } else {
        "files are"
    };
    format!(
        "{} generated {noun} tracked in the index: {named}",
        files.len()
    )
}

/// The command that untracks [`TrackedGenerated`] entries, one argument per
/// entry, followed by the commit it needs.
#[must_use]
pub fn tracked_generated_remedy(tracked: &[TrackedGenerated]) -> String {
    let entries: Vec<&str> = tracked.iter().map(|t| t.entry).collect();
    format!(
        "run `git rm -r --cached {}` and commit the removal (the files stay on disk)",
        entries.join(" ")
    )
}

/// Runs the `git paw init` command.
///
/// Creates `.git-paw/` directory structure, generates a default config,
/// installs every bundled skill package under `<repo>/.git-paw/skills/`
/// (helpers executable, mode `0o755` on Unix) with the helpers' deprecated
/// compatibility copies under `.git-paw/scripts/`, and manages `.gitignore`.
/// A package file is rewritten only when its content differs, so re-running
/// `git paw init` picks up updates that ship with new versions of the binary.
/// Idempotent — running twice produces identical results for the directory
/// tree, `config.toml`, and `.gitignore`.
pub fn run_init() -> Result<(), PawError> {
    let cwd = std::env::current_dir()
        .map_err(|e| PawError::InitError(format!("cannot read current directory: {e}")))?;
    let repo_root = git::validate_repo(&cwd)?;

    let paw_dir = repo_root.join(".git-paw");
    let logs_dir = paw_dir.join("logs");
    let tmp_dir = paw_dir.join("tmp");
    let config_path = paw_dir.join("config.toml");

    // 1. Create .git-paw/ directory
    let created_dir = create_dir_if_missing(&paw_dir)?;
    if created_dir {
        println!("  Created .git-paw/");
    }

    // 2. Create .git-paw/logs/ directory
    let created_logs = create_dir_if_missing(&logs_dir)?;
    if created_logs {
        println!("  Created .git-paw/logs/");
    }

    // 2b. Create .git-paw/tmp/ — repo-local scratch for isolated verify
    //     worktrees and self-test sessions (preferred over OS temp).
    let created_tmp = create_dir_if_missing(&tmp_dir)?;
    if created_tmp {
        println!("  Created .git-paw/tmp/");
    }

    let mut managed_changed = false;

    // 4. Generate or migrate config. For a fresh config, prompt for the
    //    default start mode and for the spec system to record in `[specs]`.
    //    For an existing config with neither `default_mode` nor a version-1
    //    [supervisor] table, ask for the start mode too, and backfill any
    //    top-level default key the file is missing. Init never mutates
    //    existing sections or keys — it only appends absent ones.
    let mut placement_before = None;
    let (created_config, migration) = if config_path.exists() {
        // A config that does not load is never replaced by the defaults:
        // reconcile `.gitignore`, then stop before migrating or rendering
        // anything from values the user did not write. The error names the
        // file.
        let loaded = match config::load_config(&repo_root, None) {
            Ok(loaded) => {
                for warning in &loaded.warnings {
                    eprintln!("{warning}");
                }
                loaded.config
            }
            Err(e) => {
                if ensure_gitignore_entry(&repo_root)? {
                    println!("  Updated .gitignore");
                }
                return Err(e);
            }
        };
        // Resolve the placement BEFORE migrating, so a backfilled
        // `worktree_placement` can be compared against what the repo actually
        // resolved.
        placement_before = Some(loaded.worktree_placement());
        let migration = migrate_existing_config(&config_path)?;
        (false, migration)
    } else {
        let mode = prompt_default_mode()?;
        // The config is the source of truth for the spec system, so ASK the
        // user to choose it at init (no filesystem auto-detection). A
        // non-interactive init writes a commented template to fill in later.
        let specs_section = Some(prompt_specs_section()?);
        write_config_if_missing(&config_path, Some(&mode), specs_section.as_deref())?;
        (true, ConfigMigration::default())
    };
    if created_config {
        println!("  Created .git-paw/config.toml");
    } else if migration.changed() {
        println!("  Updated .git-paw/config.toml ({})", migration.summary());
    }

    // 4b. Warn — never relocate — when the backfilled `worktree_placement`
    //     changes the repo's resolved layout and worktrees already exist under
    //     the previous one.
    warn_if_placement_backfilled(&repo_root, &migration, placement_before);

    // 5. Manage .gitignore
    let updated_gitignore = ensure_gitignore_entry(&repo_root)?;
    if updated_gitignore {
        println!("  Updated .gitignore");
    }

    // 6. Install every bundled package at the root under `.git-paw/skills/`
    //    (rendered from the possibly just written config), with the helpers'
    //    compatibility copies under `.git-paw/scripts/`. Each file is reported
    //    only when its content changed.
    // A reload of the file migrated above: its warnings were shown already.
    let config = config::load_config(&repo_root, None)
        .map(config::Loaded::discard_warnings)
        .unwrap_or_default();
    for (rel, outcome) in refresh_root_scripts(&repo_root, &config)? {
        outcome.report(&rel);
        managed_changed |= outcome.changed();
    }

    // 7. Inject the orchestrator pointer section into the root AGENTS.md.
    let agents_md_existed = repo_root.join("AGENTS.md").exists();
    if crate::agents::inject_orchestrator_pointer(&repo_root)? {
        managed_changed = true;
        if agents_md_existed {
            println!("  Updated AGENTS.md (orchestrator pointer section)");
        } else {
            println!("  Created AGENTS.md (orchestrator pointer section)");
        }
    }

    // 8. Report generated files still tracked in the index. Untracking is a
    //    commit the user makes, so init never touches the index, and the
    //    report is not a change.
    if let Some(tracked) =
        tracked_generated_files(&crate::command_runner::RealCommandRunner, &repo_root)
            .filter(|t| !t.is_empty())
    {
        println!("  {}", tracked_generated_detail(&tracked));
        println!("    {}", tracked_generated_remedy(&tracked));
    }

    if !created_dir
        && !created_logs
        && !created_tmp
        && !created_config
        && !migration.changed()
        && !updated_gitignore
        && !managed_changed
    {
        println!("Already initialized. Nothing to do.");
    } else {
        println!("Initialized git-paw.");
    }

    Ok(())
}

/// Installs every registered bundled package at the repository root under
/// `.git-paw/skills/<package>/`, with its helpers' compatibility copies under
/// `.git-paw/scripts/`, writing only files that are missing or differ, and
/// returns each file's repository-relative path and [`WriteOutcome`].
///
/// Rendered files (`SKILL.md`, references) are compared with a fresh render
/// from `config` as it is now ([`render_root_packages`]), so a config change
/// made after `git paw init` — a `[supervisor]` gate command, say — reaches the
/// root packages on the next call. `git paw init`, every `git paw start` and a
/// drive loop bound to an existing session call this, so a skill never runs
/// with an old helper and a fresh clone gets its root helpers without `init`.
/// It never writes the config, `.gitignore` or `AGENTS.md`.
///
/// # Errors
///
/// Returns an error when a skill cannot be resolved, a file cannot be written,
/// or a target (or a directory on the way) is a symlink.
pub fn refresh_root_scripts(
    repo_root: &Path,
    config: &config::PawConfig,
) -> Result<Vec<(String, WriteOutcome)>, PawError> {
    let rendered = render_root_packages(repo_root, config)?;
    install_packages(repo_root, &rendered)
}

/// Renders every registered bundled package for the repository root, from
/// session-independent inputs: the orchestrator's reserved agent id (never
/// the current branch, so a branch switch leaves the root skills current),
/// the configured broker URL (pinned or per-repository default, never a
/// session's recorded one), the project name, the
/// `[supervisor]` gate commands and the configured spec format. Pure apart
/// from resolving overrides: writes nothing, so
/// `git paw doctor` can compare the installed root files with it.
///
/// # Errors
///
/// Returns an error when a package's skill cannot be resolved.
pub fn render_root_packages(
    repo_root: &Path,
    config: &config::PawConfig,
) -> Result<
    Vec<(
        &'static crate::skills::BundledPackage,
        Vec<crate::skills::RenderedFile>,
    )>,
    PawError,
> {
    render_root_packages_with(repo_root, config, |name| {
        crate::skills::resolve(name, repo_root)
    })
}

/// [`render_root_packages`] with the skill lookup passed in, so a test can
/// resolve from the embedded defaults alone.
fn render_root_packages_with(
    repo_root: &Path,
    config: &config::PawConfig,
    resolve: impl Fn(&str) -> Result<crate::skills::SkillTemplate, crate::skills::SkillError>,
) -> Result<
    Vec<(
        &'static crate::skills::BundledPackage,
        Vec<crate::skills::RenderedFile>,
    )>,
    PawError,
> {
    let skill_err = |e: crate::skills::SkillError| PawError::InitError(e.to_string());
    let backends: Vec<crate::specs::SpecBackendKind> = crate::specs::resolved_spec_kind(config)
        .into_iter()
        .collect();
    let supervisor = config.supervisor.clone().unwrap_or_default();
    // Session-independent, like every other input here: the pinned port, else
    // the per-repository default. A start that stepped past a held port does
    // not change it, so doctor never sees the root skills churn; the helpers
    // reach the session's recorded address through `GIT_PAW_BROKER_URL` or
    // `git paw __broker-url`.
    let broker_url = config
        .broker
        .url_on(config.broker.effective_port(repo_root));
    let project = git::project_name(repo_root);
    let inputs = crate::skills::RenderInputs {
        branch: crate::surface::ROOT_AGENT_ID,
        root: true,
        broker_url: &broker_url,
        project: &project,
        gates: supervisor.gate_commands(),
        backends: &backends,
        family: crate::agent_cli::CliFamily::Generic,
    };
    crate::skills::bundled_packages()
        .iter()
        .map(|package| {
            let template = resolve(package.name).map_err(skill_err)?;
            let resolved = crate::skills::ResolvedPackage { package, template };
            Ok((package, crate::skills::render_package(&resolved, &inputs)))
        })
        .collect()
}

/// Provisions the packages a launch path selected for an agent worktree
/// ([`crate::skills::resolve_worktree_packages`]) into
/// `<worktree_root>/.git-paw/skills/<package>/`, rendered for that agent, with
/// their helpers' compatibility copies under `.git-paw/scripts/`. Called at
/// per-worktree setup on every launch path (bare, spec-driven and supervisor
/// `git paw start`, `git paw add`) before the agent's boot prompt, so the
/// agent finds the helper at the path its boot block invokes without
/// hand-copying it.
///
/// A fresh worktree checkout has none of these (they are gitignored). Helpers
/// always come from the binary's embedded registry, never from a skill
/// override directory, so a worktree's helper matches the running binary.
/// Idempotent: a reused worktree's files are rewritten only when missing or
/// different.
///
/// # Errors
///
/// Returns an error when a file cannot be written or a target is a symlink.
pub fn provision_worktree_helpers(
    worktree_root: &Path,
    packages: &[crate::skills::ResolvedPackage],
    inputs: &crate::skills::RenderInputs<'_>,
) -> Result<(), PawError> {
    let rendered: Vec<_> = packages
        .iter()
        .map(|resolved| {
            (
                resolved.package,
                crate::skills::render_package(resolved, inputs),
            )
        })
        .collect();
    install_packages(worktree_root, &rendered)?;
    Ok(())
}

/// The one writer of installed packages: writes each rendered package under
/// `<root>/.git-paw/skills/<package>/` (scripts `0o755`) and each helper's
/// compatibility copy — `_paw_common.sh` included — under
/// `<root>/.git-paw/scripts/`, from the same embedded constants, through the
/// atomic [`write_managed_file`]. Also writes the self-ignoring
/// `.git-paw/skills/.gitignore` and `.git-paw/scripts/.gitignore`, which keep
/// the packages and copies out of `git add -A` even where `.gitignore`
/// predates their entries.
fn install_packages(
    root: &Path,
    rendered: &[(
        &'static crate::skills::BundledPackage,
        Vec<crate::skills::RenderedFile>,
    )],
) -> Result<Vec<(String, WriteOutcome)>, PawError> {
    // A committed symlink anywhere on the way would redirect the writes
    // outside the checkout; these directories hold binary-managed files only.
    let mut dirs = vec![
        ".git-paw".to_string(),
        SKILLS_DIR.to_string(),
        COMPAT_SCRIPTS_DIR.to_string(),
    ];
    for (package, files) in rendered {
        let package_dir = format!("{SKILLS_DIR}/{}", package.name);
        for file in files {
            if let Some((sub, _)) = file.path.rsplit_once('/') {
                dirs.push(format!("{package_dir}/{sub}"));
            }
        }
        dirs.push(package_dir);
    }
    for dir in &dirs {
        refuse_symlink(&root.join(dir))?;
    }

    create_dir_if_missing(&root.join(SKILLS_DIR))?;
    create_dir_if_missing(&root.join(COMPAT_SCRIPTS_DIR))?;
    let mut outcomes = Vec::new();
    for dir in [SKILLS_DIR, COMPAT_SCRIPTS_DIR] {
        let ignore_rel = format!("{dir}/.gitignore");
        let outcome = write_managed_file(&root.join(&ignore_rel), "*\n")?;
        outcomes.push((ignore_rel, outcome));
    }
    let mut compat: Vec<(&'static str, &'static str)> = Vec::new();
    for (package, files) in rendered {
        for file in files {
            let rel = format!("{SKILLS_DIR}/{}/{}", package.name, file.path);
            let path = root.join(&rel);
            if let Some(parent) = path.parent() {
                create_dir_if_missing(parent)?;
            }
            let outcome = if file.executable {
                install_script(&path, &file.content)?
            } else {
                write_managed_file(&path, &file.content)?
            };
            outcomes.push((rel, outcome));
        }
        for script in package.scripts {
            if !compat.iter().any(|(name, _)| *name == script.file_name()) {
                compat.push((script.file_name(), script.content));
            }
        }
    }
    for (name, content) in compat {
        let rel = format!("{COMPAT_SCRIPTS_DIR}/{name}");
        let outcome = install_script(&root.join(&rel), content)?;
        outcomes.push((rel, outcome));
    }
    Ok(outcomes)
}

/// The deprecated compatibility directory every installed helper is also
/// copied to, relative to the checkout root. Nothing bundled names it; it
/// keeps invocations of the pre-package path working through 0.x and is
/// removed under the v1.0.0 deprecation policy.
pub const COMPAT_SCRIPTS_DIR: &str = ".git-paw/scripts";

/// What a binary-managed write did to the file on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    /// The file did not exist and was written.
    Created,
    /// The file existed with different content and was overwritten.
    Updated,
    /// The file already held exactly this content; nothing was written.
    Unchanged,
}

impl WriteOutcome {
    /// Whether the write created or changed the file.
    #[must_use]
    pub fn changed(self) -> bool {
        self != Self::Unchanged
    }

    /// Prints init's `Created` / `Updated` line for `rel`; nothing when the
    /// content was already current.
    fn report(self, rel: &str) {
        match self {
            Self::Created => println!("  Created {rel}"),
            Self::Updated => println!("  Updated {rel}"),
            Self::Unchanged => {}
        }
    }
}

/// The directory the bundled packages are installed under, relative to the
/// checkout root.
pub const SKILLS_DIR: &str = ".git-paw/skills";

/// Fails when `path` exists as a symlink.
fn refuse_symlink(path: &Path) -> Result<(), PawError> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(PawError::InitError(format!(
            "refusing to write binary-managed files through a symlink at '{}' — \
             remove it and re-run",
            path.display()
        )));
    }
    Ok(())
}

/// Writes binary-managed `content` to `path` unless the file already holds
/// exactly that content, and reports what happened.
///
/// The new content is written to a temporary file created exclusively in
/// `path`'s own directory, given its final mode, and renamed over `path`. A
/// same-directory rename is atomic, so a reader that already has the old file
/// open (bash reads a running script incrementally) keeps reading the old
/// bytes, and the next reader sees the complete new file — never a partial
/// one. The temporary file is removed on any error.
///
/// REFUSES when `path` is a symlink: a link committed at a binary-managed path
/// in a hostile repository is never legitimate, and naming it is safer than
/// replacing it silently.
fn write_managed_file(path: &Path, content: &str) -> Result<WriteOutcome, PawError> {
    write_managed(path, content, None)
}

/// Writes a bundled helper script `content` to `path` through
/// [`write_managed_file`]'s atomic replacement and leaves it executable (mode
/// `0o755` on Unix) — already executable when the rename makes it visible.
/// The scripts are binary-managed content: users with local edits SHALL back
/// the file up before re-running `git paw init`.
///
/// REFUSES when `path` is a symlink. Provisioning runs on every launch path,
/// into every agent worktree; a link committed at `.git-paw/scripts/broker.sh`
/// in a hostile repository must never have its target overwritten or chmod-ed,
/// so the write stops and names the path.
fn install_script(path: &Path, content: &str) -> Result<WriteOutcome, PawError> {
    write_managed(path, content, Some(0o755))
}

/// Shared body of [`write_managed_file`] and [`install_script`]; `mode` is the
/// Unix mode to leave the file with (`None` keeps an existing file's mode, or
/// `0o644` for a new one).
fn write_managed(path: &Path, content: &str, mode: Option<u32>) -> Result<WriteOutcome, PawError> {
    refuse_symlink(path)?;
    let outcome = match fs::read(path) {
        Ok(existing) if existing == content.as_bytes() => {
            set_mode_if_needed(path, mode)?;
            return Ok(WriteOutcome::Unchanged);
        }
        Ok(_) => WriteOutcome::Updated,
        Err(_) => WriteOutcome::Created,
    };
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        mode.or_else(|| {
            fs::metadata(path)
                .ok()
                .map(|m| m.permissions().mode() & 0o7777)
        })
        .unwrap_or(0o644)
    };
    #[cfg(not(unix))]
    let mode = mode.unwrap_or(0);
    replace_atomically(path, content.as_bytes(), mode)?;
    Ok(outcome)
}

/// Re-sets `mode` on an unchanged file whose mode differs (an executable bit
/// lost by hand); a no-op off Unix or when `mode` is `None`.
fn set_mode_if_needed(path: &Path, mode: Option<u32>) -> Result<(), PawError> {
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        let current = fs::metadata(path)
            .map_err(|e| PawError::InitError(format!("failed to stat '{}': {e}", path.display())))?
            .permissions()
            .mode();
        if current & 0o7777 != mode {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|e| {
                PawError::InitError(format!(
                    "failed to set the mode of '{}': {e}",
                    path.display()
                ))
            })?;
        }
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

/// Writes `bytes` to a fresh temporary file beside `path`, sets `mode` (Unix),
/// and renames it over `path`; the temporary file is removed on any error.
fn replace_atomically(path: &Path, bytes: &[u8], mode: u32) -> Result<(), PawError> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let write_err = |e: std::io::Error| {
        PawError::InitError(format!("failed to write '{}': {e}", path.display()))
    };
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());

    // Exclusive creation: an existing file (or a planted symlink) at the
    // temporary path fails the open instead of being followed; retry with a
    // fresh suffix.
    let (tmp, mut file) = loop {
        let candidate = dir.join(format!(
            ".{name}.tmp-{}-{nanos:x}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => break (candidate, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(write_err(e)),
        }
    };

    let result = (|| {
        file.write_all(bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        #[cfg(not(unix))]
        let _ = mode;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(write_err(e));
    }
    Ok(())
}

/// Creates a directory if it doesn't exist. Returns `true` if created.
fn create_dir_if_missing(path: &Path) -> Result<bool, PawError> {
    if path.is_dir() {
        return Ok(false);
    }
    fs::create_dir_all(path)
        .map_err(|e| PawError::InitError(format!("failed to create '{}': {e}", path.display())))?;
    Ok(true)
}

/// The top-level config key whose generated default (`"child"`) differs from
/// the placement resolved when the key is absent (`"sibling"`), so backfilling
/// it changes where new worktrees are created.
const WORKTREE_PLACEMENT_KEY: &str = "worktree_placement";

/// What [`migrate_existing_config`] changed in an existing `config.toml`.
#[derive(Debug, Default)]
struct ConfigMigration {
    /// Whether a missing `[section]` was appended.
    sections_added: bool,
    /// Top-level default keys backfilled, in generated-template order.
    keys_added: Vec<String>,
}

impl ConfigMigration {
    /// Returns `true` when the migration modified the file.
    fn changed(&self) -> bool {
        self.sections_added || !self.keys_added.is_empty()
    }

    /// Renders the action summary init prints after the file name, e.g.
    /// `added missing keys: worktree_placement`.
    fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.sections_added {
            parts.push("added missing sections".to_string());
        }
        if !self.keys_added.is_empty() {
            parts.push(format!(
                "added missing keys: {}",
                self.keys_added.join(", ")
            ));
        }
        parts.join("; ")
    }
}

/// Appends any missing sections AND backfills any missing top-level default
/// key in an existing `config.toml`, reporting what changed. Does not touch
/// any existing field, value, or commented example — this is the safe upgrade
/// path for config surface added across versions.
fn migrate_existing_config(path: &Path) -> Result<ConfigMigration, PawError> {
    let existing = fs::read_to_string(path)
        .map_err(|e| PawError::InitError(format!("failed to read config: {e}")))?;
    let template = config::generate_default_config();

    // Top-level default keys absent from the file as the user left it,
    // computed before the seeding below so an empty config still reports the
    // keys it gains.
    let mut missing_keys = missing_top_level_keys(&existing, &template);

    // A version-1 [supervisor] table is read through migration, never
    // rewritten; stamping `version = 2` onto it would make the file invalid.
    // Nor is a file that writes the version-1 approval value `"auto"`:
    // stamping it would turn its `accept-edits` into the wider `auto`.
    let version1_table = has_version1_table(&existing);
    if version1_table {
        missing_keys.retain(|(key, _)| key != "version");
        println!(
            "  Left .git-paw/config.toml unversioned: it uses the version-1 [supervisor] \
             table; run `git paw config migrate` to rewrite it with the version-2 names"
        );
    } else if uses_version1_auto(&existing) {
        missing_keys.retain(|(key, _)| key != "version");
        println!(
            "  Left .git-paw/config.toml unversioned: it uses the version-1 approval \
             value \"auto\"; run `git paw config migrate` to rewrite it as \"accept-edits\""
        );
    }

    // An empty config has no user content to preserve, so init seeds the
    // generated template verbatim: every default section (commented out) plus
    // every top-level default key.
    let seeded_template = existing.trim().is_empty();
    let mut new_content = if seeded_template { template } else { existing };

    // Backfill absent top-level keys at the end of the root-table region, not
    // the end of the file — a key appended after a `[section]` header would
    // land in that section's table instead of the root one. Strictly additive:
    // existing keys, values, and commented examples are left byte-for-byte.
    if !seeded_template && !missing_keys.is_empty() {
        let mut block = String::new();
        for (_, line) in &missing_keys {
            block.push_str(line);
            block.push('\n');
        }
        let insert_at = top_level_insert_offset(&new_content);
        if insert_at == new_content.len() {
            if !new_content.is_empty() && !new_content.ends_with('\n') {
                new_content.push('\n');
            }
            new_content.push_str(&block);
        } else {
            // Keep a blank line between the backfill and the section header it
            // is inserted above.
            block.push('\n');
            new_content.insert_str(insert_at, &block);
        }
    }

    // Stamping `version = 2` onto a version-1 file that implied the
    // dashboard would drop it, so the stamp writes the key the migration set.
    let stamps_version = !seeded_template && missing_keys.iter().any(|(key, _)| key == "version");
    let implied_dashboard = stamps_version
        && toml::from_str::<toml::Value>(&new_content)
            .is_ok_and(|doc| config::migrate::v1_implies_dashboard(&doc));
    if implied_dashboard {
        write_dashboard_enabled(&mut new_content);
    }

    // The start mode: asked only when the file records none, either as
    // `default_mode` or as a version-1 [supervisor] table. Presence is a
    // line-based scan rather than a TOML parse so comments and field order
    // survive.
    let mut keys_added: Vec<String> = missing_keys.into_iter().map(|(key, _)| key).collect();
    if implied_dashboard {
        keys_added.push("dashboard.enabled".to_string());
    }
    let mut sections_added = seeded_template;
    let has_mode = top_level_key_lines(&new_content)
        .iter()
        .any(|(key, _)| *key == "default_mode");
    if !version1_table && !has_mode {
        let mode = prompt_default_mode()?;
        sections_added |= apply_mode_choice(&mut new_content, &mode)?;
        keys_added.push("default_mode".to_string());
    }

    let migration = ConfigMigration {
        sections_added,
        keys_added,
    };
    if !migration.changed() {
        return Ok(migration);
    }

    fs::write(path, new_content)
        .map_err(|e| PawError::InitError(format!("failed to write config: {e}")))?;
    Ok(migration)
}

/// Writes `enabled = true` under the active `[dashboard]` header, or appends
/// a `[dashboard]` table when the file has none. Leaves every other line as
/// it was.
fn write_dashboard_enabled(content: &mut String) {
    let mut offset = 0;
    for line in content.split_inclusive('\n') {
        offset += line.len();
        let header = line.split('#').next().unwrap_or_default().trim();
        if header == "[dashboard]" {
            if !line.ends_with('\n') {
                content.push('\n');
                offset += 1;
            }
            content.insert_str(offset, "enabled = true\n");
            return;
        }
    }
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str("\n[dashboard]\nenabled = true\n");
}

/// Returns the simple top-level `key = value` lines in `content`, as
/// `(key, line)` pairs in file order.
///
/// "Top-level" is the region TOML assigns to the root table: everything before
/// the first *active* `[section]` header (a commented header opens no table, so
/// it is not a boundary). Parsing is deliberately conservative — only the bare
/// `key = value` form the generated template emits is recognised, so anything
/// exotic (quoted or dotted keys, multi-line values) is ignored rather than
/// misread. A miss is fail-safe: the key is simply not backfilled.
fn top_level_key_lines(content: &str) -> Vec<(&str, &str)> {
    let mut keys = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            break;
        }
        let Some((key, _)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !key.is_empty()
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            keys.push((key, trimmed));
        }
    }
    keys
}

/// Returns the generated `template`'s top-level default keys that are absent
/// from `existing`, as `(key, line)` pairs in template order.
///
/// The `line` is the assignment to append verbatim, so a backfilled key
/// carries its generated-default value.
fn missing_top_level_keys(existing: &str, template: &str) -> Vec<(String, String)> {
    let present: std::collections::HashSet<&str> = top_level_key_lines(existing)
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    top_level_key_lines(template)
        .into_iter()
        .filter(|(key, _)| !present.contains(key))
        .map(|(key, line)| (key.to_string(), line.to_string()))
        .collect()
}

/// Returns the byte offset at which a backfilled top-level key must be
/// inserted into `content`: the start of the first *active* `[section]` header
/// line, or the end of the file when there is none.
fn top_level_insert_offset(content: &str) -> usize {
    let mut offset = 0;
    for line in content.split_inclusive('\n') {
        // A commented header starts with `#`, so it never matches here.
        if line.trim().starts_with('[') {
            return offset;
        }
        offset += line.len();
    }
    content.len()
}

/// Returns the recorded worktree paths that live OUTSIDE the repo's
/// child-placement directory (`<repo_root>/.git-paw/worktrees/`) — the ones
/// created under the previous sibling layout.
///
/// Enumerated from session state, the same mechanism `status` and `purge` use.
fn sibling_layout_worktrees(
    repo_root: &Path,
    worktrees: &[session::WorktreeEntry],
) -> Vec<PathBuf> {
    let child_root = repo_root.join(".git-paw").join("worktrees");
    worktrees
        .iter()
        .filter(|entry| !entry.worktree_path.as_path().starts_with(&child_root))
        .map(|entry| entry.worktree_path.as_path().to_path_buf())
        .collect()
}

/// Renders the warning for a backfilled `worktree_placement` that changes the
/// repo's resolved layout, or `None` when no worktree exists under the previous
/// layout (nothing to warn about).
///
/// Init only ever warns: no worktree is moved, deleted, or re-registered, so
/// the message says where the existing ones stayed and how to keep the old
/// layout.
fn placement_backfill_warning(sibling_worktrees: &[PathBuf]) -> Option<String> {
    if sibling_worktrees.is_empty() {
        return None;
    }
    let mut lines = vec![
        "warning: init backfilled worktree_placement = \"child\" — new agent worktrees \
         will be created inside the repo at .git-paw/worktrees/."
            .to_string(),
        format!(
            "  {} existing worktree(s) remain in their previous (sibling) location; \
             init did not move them:",
            sibling_worktrees.len()
        ),
    ];
    lines.extend(
        sibling_worktrees
            .iter()
            .map(|path| format!("    {}", path.display())),
    );
    lines.push(
        "  To keep the previous layout, set worktree_placement = \"sibling\" in \
         .git-paw/config.toml;"
            .to_string(),
    );
    lines.push(
        "  otherwise leave it as \"child\" and new agents will use the contained layout."
            .to_string(),
    );
    Some(lines.join("\n") + "\n")
}

/// Warns — never relocates — when the migration backfilled
/// `worktree_placement` and that changes the repo's resolved layout while
/// worktrees already exist under the previous (sibling) one.
///
/// Worktrees are enumerated from session state, the mechanism `status` and
/// `purge` use; a missing or unreadable session means there is nothing to warn
/// about. `placement_before` is the placement the repo resolved *before* the
/// migration wrote anything.
fn warn_if_placement_backfilled(
    repo_root: &Path,
    migration: &ConfigMigration,
    placement_before: Option<config::WorktreePlacement>,
) {
    if !migration
        .keys_added
        .iter()
        .any(|key| key == WORKTREE_PLACEMENT_KEY)
        || placement_before != Some(config::WorktreePlacement::Sibling)
    {
        return;
    }
    let recorded = session::find_session_for_repo(repo_root)
        .ok()
        .flatten()
        .map(|s| s.worktrees)
        .unwrap_or_default();
    if let Some(warning) =
        placement_backfill_warning(&sibling_layout_worktrees(repo_root, &recorded))
    {
        eprint!("{warning}");
    }
}

/// Returns `true` if a non-commented `[section]` header exists in `content`.
fn has_section(content: &str, section: &str) -> bool {
    let header = format!("[{section}]");
    content.lines().any(|line| {
        let trimmed = line.trim_start();
        !trimmed.starts_with('#') && trimmed.trim_end() == header
    })
}

/// Returns `true` if `content` has an active version-1 `[supervisor]` or
/// `[supervisor.<sub>]` table header.
fn has_version1_table(content: &str) -> bool {
    content.lines().any(|line| {
        let trimmed = line.trim();
        trimmed == "[supervisor]" || trimmed.starts_with("[supervisor.")
    })
}

/// Returns `true` if `content` is a version-1 document that writes the
/// approval value `"auto"` or an `approval_args` key `auto`, which version 2
/// spells `accept-edits`.
fn uses_version1_auto(content: &str) -> bool {
    let Ok(table) = toml::from_str::<toml::Table>(content) else {
        return false;
    };
    let doc = toml::Value::Table(table);
    config::migrate::declared_version(&doc) == Ok(1)
        && !config::migrate::v1_auto_paths(&doc).is_empty()
}

/// Writes the default config if the file doesn't already exist. Returns `true` if written.
///
/// If `mode` is `Some`, the user's init-time start-mode choice is written
/// into the generated config (see [`apply_mode_choice`]).
///
/// If `specs_section` is `Some`, it is appended to the generated config — the
/// user's init-time spec-system choice, or a commented `[specs]` template when
/// init runs non-interactively. The config is the source of truth for the spec
/// system; git-paw never auto-detects it from the filesystem.
fn write_config_if_missing(
    path: &Path,
    mode: Option<&ModeChoice>,
    specs_section: Option<&str>,
) -> Result<bool, PawError> {
    if path.exists() {
        return Ok(false);
    }
    let mut content = config::generate_default_config();
    if let Some(mode) = mode {
        apply_mode_choice(&mut content, mode)?;
    }
    if let Some(section) = specs_section {
        content.push_str(section);
    }
    fs::write(path, content)
        .map_err(|e| PawError::InitError(format!("failed to write config: {e}")))?;
    Ok(true)
}

/// The spec systems git-paw can scan, and each one's conventional
/// directory, in [`SpecBackendKind::ALL`](crate::specs::SpecBackendKind::ALL)
/// order. Presented at init and written into `[specs]`.
fn spec_systems() -> [(&'static str, &'static str); 4] {
    crate::specs::SpecBackendKind::ALL.map(|k| (k.as_str(), k.backend().default_dir()))
}

/// Commented `[specs]` template written by a non-interactive init, so the user
/// can uncomment and fill it in. The config — never filesystem detection — is
/// the source of truth for which spec system to use.
const COMMENTED_SPECS_TEMPLATE: &str = "\n# Spec system (required to launch from specs). Uncomment and pick one:\n\
# [specs]\n\
# type = \"openspec\"   # \"openspec\", \"markdown\", \"speckit\", or \"superpowers\"\n\
# dir = \"specs\"       # openspec/markdown/speckit: \"specs\"; superpowers: \"docs/superpowers/plans\"\n";

/// Prompts the user to choose the project's spec system and returns the
/// matching TOML `[specs]` section. git-paw does NOT auto-detect the spec
/// system from the filesystem — the config is the source of truth, so init
/// records an explicit choice. A non-interactive init (CI, tests, piped stdin)
/// writes a commented template instead so init stays scriptable.
fn prompt_specs_section() -> Result<String, PawError> {
    if !std::io::stdin().is_terminal() {
        return Ok(COMMENTED_SPECS_TEMPLATE.to_string());
    }

    let labels: Vec<&str> = spec_systems().iter().map(|(name, _)| *name).collect();
    let idx = Select::new()
        .with_prompt("Which spec system does this project use? (recorded in config; git-paw never auto-detects it)")
        .items(&labels)
        .default(0)
        .interact()
        .map_err(|e| PawError::InitError(format!("prompt failed: {e}")))?;
    Ok(specs_section_for(idx))
}

/// Builds the active `[specs]` section for the spec system at `idx` in
/// [`spec_systems`]. Factored out of [`prompt_specs_section`] so the
/// index-to-section mapping is unit-testable without a TTY; `idx` always
/// comes from `Select`, which is bounded to `0..spec_systems().len()`.
fn specs_section_for(idx: usize) -> String {
    let (spec_type, dir) = spec_systems()[idx];
    format!("\n[specs]\ntype = \"{spec_type}\"\ndir = \"{dir}\"\n")
}

/// The init-time default start-mode choice.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ModeChoice {
    /// Whether coordinated mode is the default.
    coordinated: bool,
    /// The gate test command; empty for none.
    test_command: String,
}

/// Asks "Use coordinated mode by default?" and, on yes, for the test command.
///
/// A non-interactive init (CI, tests, piped stdin) answers bare, so `git
/// paw start` never prompts later and init stays scriptable.
fn prompt_default_mode() -> Result<ModeChoice, PawError> {
    let bare = ModeChoice {
        coordinated: false,
        test_command: String::new(),
    };
    if !std::io::stdin().is_terminal() {
        return Ok(bare);
    }

    let coordinated = Confirm::new()
        .with_prompt("Use coordinated mode by default?")
        .default(false)
        .interact()
        .map_err(|e| PawError::InitError(format!("prompt failed: {e}")))?;
    if !coordinated {
        return Ok(bare);
    }

    let test_command: String = Input::new()
        .with_prompt("Test command to run after each agent completes (e.g. 'just check', leave empty to skip)")
        .allow_empty(true)
        .interact_text()
        .map_err(|e| PawError::InitError(format!("prompt failed: {e}")))?;

    Ok(ModeChoice {
        coordinated: true,
        test_command,
    })
}

/// The `default_mode` line and, for a coordinated choice with a test
/// command, the `[orchestrator.gates]` section. The command is trimmed and
/// TOML-escaped; an empty or whitespace-only command adds no section.
fn mode_choice_toml(choice: &ModeChoice) -> Result<(String, Option<String>), PawError> {
    let mode = if choice.coordinated {
        "coordinated"
    } else {
        "bare"
    };
    let line = format!("default_mode = \"{mode}\"");
    let trimmed = choice.test_command.trim();
    if !choice.coordinated || trimmed.is_empty() {
        return Ok((line, None));
    }
    let escaped = trimmed.replace('\\', "\\\\").replace('"', "\\\"");
    let mut section = String::from("\n[orchestrator.gates]\n");
    writeln!(section, "test_command = \"{escaped}\"")
        .map_err(|e| PawError::InitError(format!("format gates section: {e}")))?;
    Ok((line, Some(section)))
}

/// Writes `choice` into `content`: `default_mode` at the end of the root
/// table region, and `[orchestrator.gates]` appended unless the file already
/// has that table. Returns whether a section was appended.
fn apply_mode_choice(content: &mut String, choice: &ModeChoice) -> Result<bool, PawError> {
    let (line, section) = mode_choice_toml(choice)?;
    let insert_at = top_level_insert_offset(content);
    if insert_at == content.len() {
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        content.push_str(&line);
        content.push('\n');
    } else {
        content.insert_str(insert_at, &format!("{line}\n\n"));
    }
    let Some(section) = section.filter(|_| !has_section(content, "orchestrator.gates")) else {
        return Ok(false);
    };
    if !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str(&section);
    Ok(true)
}

/// Ensures `.gitignore` contains all managed entries. Returns `true` if modified.
fn ensure_gitignore_entry(repo_root: &Path) -> Result<bool, PawError> {
    let gitignore_path = repo_root.join(".gitignore");

    let existing = match fs::read_to_string(&gitignore_path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(PawError::InitError(format!(
                "failed to read .gitignore: {e}"
            )));
        }
    };

    let existing_lines: std::collections::HashSet<&str> = existing.lines().map(str::trim).collect();
    let missing: Vec<&&str> = GITIGNORE_ENTRIES
        .iter()
        .filter(|e| !existing_lines.contains(**e))
        .collect();

    if missing.is_empty() {
        return Ok(false);
    }

    let mut content = existing;
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    for entry in missing {
        content.push_str(entry);
        content.push('\n');
    }

    fs::write(&gitignore_path, content)
        .map_err(|e| PawError::InitError(format!("failed to write .gitignore: {e}")))?;

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn setup_repo() -> TempDir {
        let dir = TempDir::new().unwrap();
        // Create a minimal .git dir so validate_repo-like checks work
        fs::create_dir(dir.path().join(".git")).unwrap();
        dir
    }

    // --- create_dir_if_missing ---

    #[test]
    fn creates_directory_when_missing() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("new-dir");
        assert!(create_dir_if_missing(&target).unwrap());
        assert!(target.is_dir());
    }

    #[test]
    fn skips_existing_directory() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("existing");
        fs::create_dir(&target).unwrap();
        assert!(!create_dir_if_missing(&target).unwrap());
    }

    // --- write_config_if_missing ---

    #[test]
    fn writes_config_when_missing() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        assert!(write_config_if_missing(&config_path, None, None).unwrap());
        let content = fs::read_to_string(&config_path).unwrap();
        assert!(content.contains("default_cli"));
    }

    #[test]
    fn skips_existing_config() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        fs::write(&config_path, "existing").unwrap();
        assert!(!write_config_if_missing(&config_path, None, None).unwrap());
        assert_eq!(fs::read_to_string(&config_path).unwrap(), "existing");
    }

    fn coordinated(test_command: &str) -> ModeChoice {
        ModeChoice {
            coordinated: true,
            test_command: test_command.to_string(),
        }
    }

    fn bare() -> ModeChoice {
        ModeChoice {
            coordinated: false,
            test_command: String::new(),
        }
    }

    /// Scenario "Init with coordinated mode enabled".
    #[test]
    fn writes_coordinated_mode_and_gates_when_chosen() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        assert!(
            write_config_if_missing(&config_path, Some(&coordinated("just check")), None).unwrap()
        );

        let content = fs::read_to_string(&config_path).unwrap();
        assert!(!content.contains("[supervisor"), "{content}");
        let parsed: crate::config::PawConfig = content.parse().unwrap();
        assert_eq!(
            parsed.default_mode,
            Some(crate::config::DefaultMode::Coordinated)
        );
        let group = parsed.supervisor.unwrap();
        assert_eq!(group.test_command.as_deref(), Some("just check"));
    }

    #[test]
    fn prompt_specs_section_non_interactive_writes_commented_template() {
        // `cargo test` runs with a non-terminal stdin, so this exercises the
        // non-interactive fallback: a commented [specs] template (no filesystem
        // detection). An interactive `Select` cannot be driven from a test.
        let section = prompt_specs_section().expect("section");
        assert!(
            section.contains("# [specs]"),
            "non-interactive init writes a COMMENTED template; got: {section}"
        );
        assert!(
            !section.contains(".specify/specs"),
            "Spec Kit's conventional dir is specs; got: {section}"
        );
        for (name, _) in spec_systems() {
            assert!(
                section.contains(name),
                "template lists {name}; got: {section}"
            );
        }
    }

    #[test]
    fn spec_systems_cover_the_four_backends_in_order() {
        let names: Vec<&str> = spec_systems().iter().map(|(n, _)| *n).collect();
        assert_eq!(names, ["openspec", "markdown", "speckit", "superpowers"]);
    }

    #[test]
    fn specs_section_for_maps_each_index_to_its_backend_section() {
        // The interactive `Select` yields the chosen index; this is the pure
        // index -> `[specs]` section mapping it feeds into, unit-tested without
        // a TTY. The end-to-end keystroke path (Select -> written config) is
        // covered by the `tests/init_interactive_specs.rs` tmux integration
        // test.
        assert_eq!(
            specs_section_for(0),
            "\n[specs]\ntype = \"openspec\"\ndir = \"specs\"\n"
        );
        assert_eq!(
            specs_section_for(1),
            "\n[specs]\ntype = \"markdown\"\ndir = \"specs\"\n"
        );
        assert_eq!(
            specs_section_for(2),
            "\n[specs]\ntype = \"speckit\"\ndir = \"specs\"\n"
        );
        assert_eq!(
            specs_section_for(3),
            "\n[specs]\ntype = \"superpowers\"\ndir = \"docs/superpowers/plans\"\n"
        );
    }

    #[test]
    fn mode_choice_toml_writes_only_default_mode_without_a_test_command() {
        for (choice, expected) in [
            (bare(), "default_mode = \"bare\""),
            (
                ModeChoice {
                    coordinated: false,
                    test_command: "just check".into(),
                },
                "default_mode = \"bare\"",
            ),
            (coordinated(""), "default_mode = \"coordinated\""),
            (coordinated("   "), "default_mode = \"coordinated\""),
        ] {
            assert_eq!(
                mode_choice_toml(&choice).unwrap(),
                (expected.to_string(), None),
                "{choice:?}"
            );
        }
    }

    #[test]
    fn mode_choice_toml_records_and_escapes_test_command() {
        let (line, section) = mode_choice_toml(&coordinated("  just \"check\"\\x  ")).unwrap();
        let parsed: crate::config::PawConfig =
            format!("{line}\n{}", section.unwrap()).parse().unwrap();
        assert_eq!(
            parsed.supervisor.unwrap().test_command.as_deref(),
            Some("just \"check\"\\x")
        );
    }

    #[test]
    fn write_config_appends_specs_section_when_provided() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        let specs_section = "\n[specs]\ntype = \"speckit\"\ndir = \".specify/specs\"\n";
        assert!(write_config_if_missing(&config_path, None, Some(specs_section)).unwrap());

        let content = fs::read_to_string(&config_path).unwrap();
        let parsed: crate::config::PawConfig =
            crate::config::wire::test_support::parse_config(&content).unwrap();
        let specs = parsed.specs.expect("specs section parsed");
        assert_eq!(specs.spec_type.as_deref(), Some("speckit"));
        assert_eq!(specs.dir.as_deref(), Some(".specify/specs"));
    }

    /// Scenario "Init with coordinated mode declined".
    #[test]
    fn writes_bare_mode_when_declined() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        assert!(write_config_if_missing(&config_path, Some(&bare()), None).unwrap());

        let content = fs::read_to_string(&config_path).unwrap();
        let parsed: crate::config::PawConfig = content.parse().unwrap();
        assert_eq!(parsed.default_mode, Some(crate::config::DefaultMode::Bare));
        assert!(parsed.supervisor.is_none());
    }

    // --- ensure_gitignore_entry ---

    #[test]
    fn creates_gitignore_with_entry() {
        let dir = setup_repo();
        assert!(ensure_gitignore_entry(dir.path()).unwrap());
        let content = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        for entry in GITIGNORE_ENTRIES {
            assert!(content.contains(entry), "missing {entry}");
        }
    }

    #[test]
    fn appends_to_existing_gitignore() {
        let dir = setup_repo();
        fs::write(dir.path().join(".gitignore"), "node_modules/\n").unwrap();
        assert!(ensure_gitignore_entry(dir.path()).unwrap());
        let content = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert!(content.contains("node_modules/"));
        for entry in GITIGNORE_ENTRIES {
            assert!(content.contains(entry), "missing {entry}");
        }
    }

    #[test]
    fn appends_newline_if_missing() {
        let dir = setup_repo();
        fs::write(dir.path().join(".gitignore"), "node_modules/").unwrap();
        assert!(ensure_gitignore_entry(dir.path()).unwrap());
        let content = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert!(content.contains("node_modules/\n"));
        for entry in GITIGNORE_ENTRIES {
            assert!(content.contains(entry), "missing {entry}");
        }
    }

    #[test]
    fn skips_when_all_entries_already_present() {
        let dir = setup_repo();
        let mut lines = String::from("node_modules/\n");
        for entry in GITIGNORE_ENTRIES {
            lines.push_str(entry);
            lines.push('\n');
        }
        fs::write(dir.path().join(".gitignore"), lines).unwrap();
        assert!(!ensure_gitignore_entry(dir.path()).unwrap());
    }

    #[test]
    fn session_summary_added_alongside_logs() {
        let dir = setup_repo();
        fs::write(dir.path().join(".gitignore"), ".git-paw/logs/\n").unwrap();
        assert!(ensure_gitignore_entry(dir.path()).unwrap());
        let content = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert!(content.contains(".git-paw/session-summary.md"));
        assert_eq!(content.matches(".git-paw/logs/").count(), 1);
    }

    #[test]
    fn session_learnings_added_to_gitignore() {
        // The learnings aggregator writes .git-paw/session-learnings.md as
        // per-session runtime output; it must never be committed (an agent's
        // `git add -A` otherwise sweeps it into a PR).
        let dir = setup_repo();
        fs::write(dir.path().join(".gitignore"), ".git-paw/logs/\n").unwrap();
        assert!(ensure_gitignore_entry(dir.path()).unwrap());
        let content = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert!(
            content.contains(".git-paw/session-learnings.md"),
            "init must gitignore the per-session .git-paw/session-learnings.md output"
        );
    }

    #[test]
    fn repo_local_tmp_added_to_gitignore_and_not_duplicated() {
        // The repo-local scratch dir must be ignored so verify worktrees /
        // self-test sessions are never committed in the consuming repo.
        let dir = setup_repo();
        // Pre-seed only logs/ — tmp/ must be appended.
        fs::write(dir.path().join(".gitignore"), ".git-paw/logs/\n").unwrap();
        assert!(ensure_gitignore_entry(dir.path()).unwrap());
        let content = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert!(
            content.contains(".git-paw/tmp/"),
            "init must gitignore the repo-local .git-paw/tmp/ scratch dir"
        );
        // Idempotent: a second pass adds nothing and keeps a single entry.
        assert!(!ensure_gitignore_entry(dir.path()).unwrap());
        let content2 = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert_eq!(
            content2.matches(".git-paw/tmp/").count(),
            1,
            ".git-paw/tmp/ must appear exactly once after repeated init"
        );
    }

    #[test]
    fn worktrees_dir_added_to_gitignore_and_not_duplicated() {
        // Child-placement worktrees live under .git-paw/worktrees/; that path
        // must be ignored so in-repo worktrees are never staged.
        let dir = setup_repo();
        // Pre-seed only logs/ — worktrees/ must be appended.
        fs::write(dir.path().join(".gitignore"), ".git-paw/logs/\n").unwrap();
        assert!(ensure_gitignore_entry(dir.path()).unwrap());
        let content = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert!(
            content.contains(".git-paw/worktrees/"),
            "init must gitignore the in-repo .git-paw/worktrees/ dir"
        );
        // Idempotent: a second pass adds nothing and keeps a single entry.
        assert!(!ensure_gitignore_entry(dir.path()).unwrap());
        let content2 = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert_eq!(
            content2.matches(".git-paw/worktrees/").count(),
            1,
            ".git-paw/worktrees/ must appear exactly once after repeated init"
        );
    }

    // --- migrate_existing_config ---

    #[test]
    fn has_section_detects_active_header() {
        assert!(has_section("[supervisor]\nenabled = true\n", "supervisor"));
        assert!(!has_section("# [supervisor]\n", "supervisor"));
        assert!(!has_section("[broker]\n", "supervisor"));
    }

    /// Migration does not touch existing sections. A config already containing
    /// `[supervisor]` plus a custom `[broker]` port must round-trip with both
    /// sections and the custom port intact.
    #[test]
    fn migrate_preserves_existing_supervisor_and_custom_broker_port() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        let initial = r#"[broker]
enabled = true
port = 12345

[supervisor]
enabled = true
cli = "echo"
"#;
        fs::write(&config_path, initial).unwrap();

        let migration = migrate_existing_config(&config_path).unwrap();
        assert!(
            !migration.sections_added,
            "migrate must not append a section when [supervisor] already exists"
        );

        let after = fs::read_to_string(&config_path).unwrap();
        assert!(
            after.contains("port = 12345"),
            "custom broker port must be preserved verbatim; got:\n{after}"
        );
        assert!(
            after.contains("[supervisor]"),
            "supervisor header must be preserved; got:\n{after}"
        );
        assert!(
            after.contains("cli = \"echo\""),
            "supervisor cli must be preserved; got:\n{after}"
        );

        // The TOML must still parse to a config with the expected fields.
        let parsed: crate::config::PawConfig =
            crate::config::wire::test_support::parse_config(&after).unwrap();
        let supervisor = parsed.supervisor.expect("supervisor present");
        assert_eq!(
            parsed.default_mode,
            Some(crate::config::DefaultMode::Coordinated)
        );
        assert_eq!(supervisor.cli.as_deref(), Some("echo"));
        assert_eq!(parsed.broker.port, Some(12345));
    }

    /// Scenario "init stamps a layout-neutral file": with no start mode
    /// recorded, migrate stamps `version = 2` and writes the non-interactive
    /// answer `default_mode = "bare"` into the root table. The pre-existing
    /// `[broker]` section and its custom port must remain untouched.
    #[test]
    fn migrate_records_bare_mode_when_missing_and_keeps_broker_port() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        let initial = "[broker]\nenabled = true\nport = 9119\n";
        fs::write(&config_path, initial).unwrap();

        let migration = migrate_existing_config(&config_path).unwrap();
        assert!(migration.changed());
        assert!(
            migration.keys_added.contains(&"default_mode".to_string())
                && migration.keys_added.contains(&"version".to_string()),
            "{:?}",
            migration.keys_added
        );

        let after = fs::read_to_string(&config_path).unwrap();
        assert!(after.contains("port = 9119"), "got:\n{after}");
        assert!(!after.contains("[supervisor"), "got:\n{after}");

        let parsed: crate::config::PawConfig =
            crate::config::wire::test_support::parse_config(&after).unwrap();
        assert_eq!(parsed.default_mode, Some(crate::config::DefaultMode::Bare));
        assert_eq!(
            after.lines().find(|l| l.starts_with("version")),
            Some("version = 2")
        );
        assert_eq!(parsed.broker.port, Some(9119));
    }

    /// Scenario "Stamping a version-1 broker config writes the key"
    /// (`core-configuration`): the version-1 file implied the dashboard, so
    /// stamping `version = 2` writes `[dashboard] enabled = true` with it —
    /// under an existing `[dashboard]` header, or as a new table.
    #[test]
    fn stamping_a_version1_file_that_implied_the_dashboard_writes_the_key() {
        for initial in [
            "[broker]\nenabled = true\n",
            "[broker]\nenabled = true\n[dashboard]  # panel\nshow_message_log = false\n",
            "[dashboard.broker_log]\nheight_lines = 30\n",
        ] {
            let dir = TempDir::new().unwrap();
            let config_path = dir.path().join("config.toml");
            fs::write(&config_path, initial).unwrap();

            let migration = migrate_existing_config(&config_path).unwrap();
            assert!(
                migration
                    .keys_added
                    .contains(&"dashboard.enabled".to_string()),
                "{initial}: {:?}",
                migration.keys_added
            );

            let after = fs::read_to_string(&config_path).unwrap();
            let parsed: crate::config::PawConfig =
                crate::config::wire::test_support::parse_config(&after)
                    .unwrap_or_else(|e| panic!("{e}\n{after}"));
            assert_eq!(
                after.lines().find(|l| l.starts_with("version")),
                Some("version = 2"),
                "{after}"
            );
            assert!(
                parsed.dashboard.is_some_and(|d| d.is_enabled()),
                "{initial} stamped as:\n{after}"
            );
        }
    }

    /// A version-1 file that implied no dashboard is stamped without one.
    #[test]
    fn stamping_a_version1_file_without_broker_writes_no_dashboard() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        fs::write(&config_path, "[broker]\nenabled = false\n").unwrap();

        let migration = migrate_existing_config(&config_path).unwrap();
        assert!(
            !migration
                .keys_added
                .contains(&"dashboard.enabled".to_string())
        );
        let after = fs::read_to_string(&config_path).unwrap();
        assert!(!after.contains("enabled = true"), "{after}");
    }

    /// Running migrate twice must produce identical content — the second run
    /// has nothing to do.
    #[test]
    fn migrate_existing_config_is_idempotent() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        fs::write(&config_path, "[broker]\nenabled = true\nport = 9119\n").unwrap();

        migrate_existing_config(&config_path).unwrap();
        let first = fs::read_to_string(&config_path).unwrap();
        let migration = migrate_existing_config(&config_path).unwrap();
        let second = fs::read_to_string(&config_path).unwrap();

        assert!(!migration.changed(), "second migrate must be a no-op");
        assert_eq!(first, second);
    }

    /// Bug F (v0-5-0-audit-cleanup §9d) — a config with an UNCOMMENTED
    /// `[supervisor]` block must survive migrate without growing a
    /// duplicate header. `has_section` is comment-aware: it only
    /// matches active headers, so the uncommented user block is
    /// detected and no stanza is appended. The file MUST still parse as
    /// valid TOML afterwards (no `duplicate key` error).
    #[test]
    fn migrate_against_uncommented_supervisor_does_not_create_duplicate() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        let initial = r#"# user-authored config
branch_prefix = "feat/"

[supervisor]
enabled = true
cli = "claude-oss"
test_command = "just check"
"#;
        fs::write(&config_path, initial).unwrap();

        let migration = migrate_existing_config(&config_path).unwrap();
        assert!(
            !migration.sections_added,
            "migrate must not append a section when an uncommented [supervisor] block already exists"
        );

        let after = fs::read_to_string(&config_path).unwrap();
        let header_count = after.lines().filter(|l| l.trim() == "[supervisor]").count();
        assert_eq!(
            header_count, 1,
            "exactly one [supervisor] header must exist; found {header_count} in:\n{after}"
        );

        // Crucially, the file must parse without a duplicate-key error.
        let parsed: crate::config::PawConfig = crate::config::wire::test_support::parse_config(&after).expect(
            "config with uncommented [supervisor] must parse cleanly after migrate (no duplicate key)",
        );
        let supervisor = parsed.supervisor.expect("supervisor present");
        assert_eq!(
            parsed.default_mode,
            Some(crate::config::DefaultMode::Coordinated)
        );
        assert_eq!(supervisor.cli.as_deref(), Some("claude-oss"));
        assert_eq!(supervisor.test_command.as_deref(), Some("just check"));
    }

    /// 9d.7 sibling — when a user writes `branch_prefix = "feat/"` only
    /// (no sections), running migrate appends the disabled
    /// `[supervisor]` opt-out and preserves the user's `branch_prefix`.
    /// The file parses as valid TOML.
    ///
    /// NOTE: the wider variant of 9d.7 (also appending commented
    /// stanzas for `[broker]`, `[dashboard]`, etc.) is intentionally
    /// deferred — it is a feature addition (richer migration), not a
    /// bug fix. The current scope of `migrate_existing_config` is
    /// limited to the `[supervisor]` section per the existing tests in
    /// this module.
    #[test]
    fn migrate_against_branch_prefix_only_preserves_user_field() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        fs::write(&config_path, "branch_prefix = \"feat/\"\n").unwrap();

        let migration = migrate_existing_config(&config_path).unwrap();
        assert!(
            migration.keys_added.contains(&"default_mode".to_string()),
            "migrate must record the start mode; got {:?}",
            migration.keys_added
        );

        let after = fs::read_to_string(&config_path).unwrap();
        assert!(
            after.contains("branch_prefix = \"feat/\""),
            "user branch_prefix must be preserved verbatim; got:\n{after}"
        );
        assert!(
            after.contains("default_mode = \"bare\""),
            "the start mode must be recorded; got:\n{after}"
        );

        // Most importantly: the result parses as valid TOML.
        let parsed: crate::config::PawConfig =
            crate::config::wire::test_support::parse_config(&after)
                .expect("config with branch_prefix + appended supervisor must parse cleanly");
        assert_eq!(parsed.branch_prefix.as_deref(), Some("feat/"));
    }

    // --- top-level default-key backfill (init-config-backfill) ---

    /// The root-table region ends at the first ACTIVE `[section]` header, and a
    /// commented example is not a set key — so both a key that only appears
    /// inside a section and a key that is only shown commented out are still
    /// reported as absent (and therefore backfilled, leaving the comment alone).
    #[test]
    fn missing_top_level_keys_reports_only_absent_root_table_keys() {
        let template = "worktree_placement = \"child\"\nbranch_prefix = \"spec/\"\n";
        for (existing, expected) in [
            (
                "worktree_placement = \"sibling\"\nbranch_prefix = \"feat/\"\n",
                vec![],
            ),
            (
                "[broker]\nport = 9200\n",
                vec!["worktree_placement", "branch_prefix"],
            ),
            (
                "# worktree_placement = \"sibling\"\nbranch_prefix = \"feat/\"\n",
                vec!["worktree_placement"],
            ),
            (
                "[broker]\nworktree_placement = \"child\"\n",
                vec!["worktree_placement", "branch_prefix"],
            ),
        ] {
            let missing = missing_top_level_keys(existing, template);
            let keys: Vec<&str> = missing.iter().map(|(key, _)| key.as_str()).collect();
            assert_eq!(keys, expected, "existing config:\n{existing}");
        }
    }

    /// The backfilled assignment carries the template's generated-default
    /// value, so the key is written as `worktree_placement = "child"`.
    #[test]
    fn missing_top_level_keys_carries_the_generated_default_value() {
        let missing = missing_top_level_keys("", &crate::config::generate_default_config());
        assert_eq!(
            missing,
            vec![
                ("version".to_string(), "version = 2".to_string()),
                (
                    "worktree_placement".to_string(),
                    "worktree_placement = \"child\"".to_string()
                ),
            ],
            "the generated template's top-level default keys are version and worktree_placement"
        );
    }

    /// Scenario: Init backfills a missing top-level default key. A config with
    /// every managed section but no `worktree_placement` gains the key at its
    /// generated default, and every pre-existing byte survives.
    #[test]
    fn migrate_backfills_absent_top_level_key_and_preserves_other_content() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        let initial = "# user config\nbranch_prefix = \"feat/\"\n\n[broker]\nport = 9200\n\n[supervisor]\nenabled = true\n";
        fs::write(&config_path, initial).unwrap();

        let migration = migrate_existing_config(&config_path).unwrap();
        assert!(migration.changed());
        assert_eq!(
            migration.keys_added,
            vec!["worktree_placement".to_string()],
            "a version-1 [supervisor] file is never stamped with a version"
        );
        assert!(
            !migration.sections_added,
            "[supervisor] is already present, so no section is appended"
        );

        let after = fs::read_to_string(&config_path).unwrap();
        let parsed: crate::config::PawConfig =
            crate::config::wire::test_support::parse_config(&after)
                .unwrap_or_else(|e| panic!("backfilled config must parse; {e}\n{after}"));
        assert_eq!(
            parsed.worktree_placement(),
            crate::config::WorktreePlacement::Child,
            "the backfilled key resolves to the generated default; got:\n{after}"
        );
        // Existing settings untouched.
        assert_eq!(parsed.branch_prefix.as_deref(), Some("feat/"));
        assert_eq!(parsed.broker.port, Some(9200));
        assert_eq!(
            parsed.default_mode,
            Some(crate::config::DefaultMode::Coordinated)
        );
        // Strictly additive: removing the single inserted assignment restores
        // the original file byte-for-byte.
        assert_eq!(
            after.replace("worktree_placement = \"child\"\n\n", ""),
            initial,
            "backfill must only ADD the assignment; got:\n{after}"
        );
    }

    /// Scenario: Init is a no-op only when all sections and top-level keys are
    /// present — exercised against the exact config `git paw init` generates.
    #[test]
    fn migrate_is_noop_when_every_section_and_top_level_key_is_present() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        let initial = format!(
            "{}{}",
            crate::config::generate_default_config(),
            "default_mode = \"bare\"\n"
        );
        fs::write(&config_path, &initial).unwrap();

        let migration = migrate_existing_config(&config_path).unwrap();
        assert!(
            !migration.changed(),
            "an already-current config must not be modified; reported: {}",
            migration.summary()
        );
        assert_eq!(
            fs::read_to_string(&config_path).unwrap(),
            initial,
            "the file content must be unchanged"
        );
    }

    /// Scenario: Init on a completely empty config file adds all sections and
    /// keys — the commented section templates plus every top-level default key.
    #[test]
    fn migrate_on_empty_config_adds_all_sections_commented_and_top_level_keys() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        fs::write(&config_path, "").unwrap();

        let migration = migrate_existing_config(&config_path).unwrap();
        assert!(migration.sections_added);
        assert_eq!(
            migration.keys_added,
            vec![
                "version".to_string(),
                "worktree_placement".to_string(),
                "default_mode".to_string()
            ]
        );

        let after = fs::read_to_string(&config_path).unwrap();
        let parsed: crate::config::PawConfig =
            crate::config::wire::test_support::parse_config(&after)
                .unwrap_or_else(|e| panic!("seeded config must parse; {e}\n{after}"));
        assert_eq!(
            parsed.worktree_placement(),
            crate::config::WorktreePlacement::Child,
            "top-level default keys are written; got:\n{after}"
        );
        for header in [
            "# [dashboard]",
            "# [layout]",
            "# [specs]",
            "# [logging]",
            "# [broker]",
            "# [orchestrator]",
            "# [orchestrator.gates]",
            "# [workers]",
            "# [drive]",
            "# [opsx]",
            "# [governance]",
            "# [mcp]",
        ] {
            assert!(
                after.contains(header),
                "empty config must gain the commented `{header}` template; got:\n{after}"
            );
        }
    }

    /// Back-compat: a config that already sets `worktree_placement` (either
    /// value) is left exactly as-is — the key is neither duplicated nor
    /// re-valued.
    #[test]
    fn migrate_preserves_an_already_set_worktree_placement() {
        for value in ["child", "sibling"] {
            let dir = TempDir::new().unwrap();
            let config_path = dir.path().join("config.toml");
            let initial = format!(
                "version = 1\nworktree_placement = \"{value}\"\n\n[supervisor]\nenabled = false\n"
            );
            fs::write(&config_path, &initial).unwrap();

            let migration = migrate_existing_config(&config_path).unwrap();
            assert!(
                !migration.changed(),
                "a config already setting worktree_placement = \"{value}\" is current"
            );
            let after = fs::read_to_string(&config_path).unwrap();
            assert_eq!(after, initial, "content must be preserved for {value}");
            assert_eq!(
                after.matches("worktree_placement").count(),
                1,
                "the key must not be duplicated for {value}; got:\n{after}"
            );
        }
    }

    /// The action summary init prints names each kind of change, matching the
    /// existing "added missing sections" reporting.
    #[test]
    fn config_migration_summary_reports_each_kind_of_change() {
        for (sections_added, keys, expected) in [
            (true, vec![], "added missing sections"),
            (
                false,
                vec!["worktree_placement".to_string()],
                "added missing keys: worktree_placement",
            ),
            (
                true,
                vec!["worktree_placement".to_string()],
                "added missing sections; added missing keys: worktree_placement",
            ),
        ] {
            let migration = ConfigMigration {
                sections_added,
                keys_added: keys,
            };
            assert_eq!(migration.summary(), expected);
        }
    }

    // --- worktree-placement change warning (init-config-backfill) ---

    /// Builds a recorded session worktree entry for `branch` at `path`.
    fn worktree_entry(branch: &str, path: &Path) -> session::WorktreeEntry {
        session::WorktreeEntry {
            branch: branch.to_string(),
            worktree_path: crate::domain::WorktreePath::new(path.to_path_buf()),
            cli: "claude".to_string(),
            profile: None,
            branch_created: true,
            base_branch: None,
            pending_boot_prompt: None,
            pending_entry_point: None,
            runtime_slot: None,
            cli_session_id: None,
            conversation_started: None,
            spec_id: None,
            ..crate::session::test_support::worktree_entry()
        }
    }

    /// Only worktrees outside `<repo>/.git-paw/worktrees/` are under the
    /// previous (sibling) layout, so an already-contained worktree is not
    /// reported as stranded.
    #[test]
    fn sibling_layout_worktrees_excludes_child_placed_entries() {
        let repo_root = Path::new("/repo");
        let entries = [
            worktree_entry("feat/a", Path::new("/repo-feat-a")),
            worktree_entry("feat/b", Path::new("/repo/.git-paw/worktrees/feat-b")),
        ];
        assert_eq!(
            sibling_layout_worktrees(repo_root, &entries),
            vec![PathBuf::from("/repo-feat-a")]
        );
    }

    /// Scenario: Backfilling child placement into a repo with existing sibling
    /// worktrees warns — and init moves, deletes, and re-registers nothing.
    #[test]
    fn backfilling_placement_warns_without_touching_existing_worktrees() {
        let dir = TempDir::new().unwrap();
        let repo_root = dir.path().join("proj");
        fs::create_dir_all(repo_root.join(".git-paw")).unwrap();
        // A sibling-layout worktree that already exists on disk, with work in it.
        let sibling = dir.path().join("proj-feat-a");
        fs::create_dir_all(&sibling).unwrap();
        fs::write(sibling.join("agent-work.txt"), "in progress").unwrap();
        let recorded = [worktree_entry("feat/a", &sibling)];

        // A config that omits worktree_placement (so the repo resolves to the
        // sibling layout) but needs no section appended.
        let config_path = repo_root.join(".git-paw").join("config.toml");
        fs::write(&config_path, "[supervisor]\nenabled = false\n").unwrap();

        let migration = migrate_existing_config(&config_path).unwrap();
        assert_eq!(
            migration.keys_added,
            vec![WORKTREE_PLACEMENT_KEY.to_string()]
        );

        let stranded = sibling_layout_worktrees(&repo_root, &recorded);
        let warning = placement_backfill_warning(&stranded).expect("warning is emitted");
        assert!(
            warning.contains("previous (sibling) location"),
            "warning states existing worktrees stay put; got:\n{warning}"
        );
        assert!(
            warning.contains("did not move them"),
            "warning states init did not move them; got:\n{warning}"
        );
        assert!(
            warning.contains("worktree_placement = \"sibling\""),
            "warning includes the keep-the-old-layout remediation; got:\n{warning}"
        );
        assert!(
            warning.contains(&sibling.display().to_string()),
            "warning names the stranded worktree; got:\n{warning}"
        );

        // Nothing moved, deleted, or re-registered: the worktree and its
        // contents are still on disk, and the recorded path is unchanged.
        assert_eq!(
            fs::read_to_string(sibling.join("agent-work.txt")).unwrap(),
            "in progress",
            "init must not touch an existing worktree on disk"
        );
        assert_eq!(
            recorded[0].worktree_path, sibling,
            "init must not re-register an existing worktree"
        );
    }

    /// Scenario: Backfilling placement with no existing worktrees does not
    /// warn — the key is still written.
    #[test]
    fn backfilling_placement_with_no_worktrees_writes_key_without_warning() {
        let dir = TempDir::new().unwrap();
        let repo_root = dir.path().join("proj");
        fs::create_dir_all(repo_root.join(".git-paw")).unwrap();
        let config_path = repo_root.join(".git-paw").join("config.toml");
        fs::write(&config_path, "[supervisor]\nenabled = false\n").unwrap();

        let migration = migrate_existing_config(&config_path).unwrap();
        assert_eq!(
            migration.keys_added,
            vec![WORKTREE_PLACEMENT_KEY.to_string()]
        );
        let after = fs::read_to_string(&config_path).unwrap();
        let parsed: crate::config::PawConfig =
            crate::config::wire::test_support::parse_config(&after).unwrap();
        assert_eq!(
            parsed.worktree_placement(),
            crate::config::WorktreePlacement::Child,
            "the key is written even with no worktrees; got:\n{after}"
        );

        assert!(
            placement_backfill_warning(&sibling_layout_worktrees(&repo_root, &[])).is_none(),
            "no relocation warning when the repo has no worktrees"
        );
    }

    // --- Idempotency ---

    #[test]
    fn idempotent_gitignore() {
        let dir = setup_repo();
        ensure_gitignore_entry(dir.path()).unwrap();
        let first = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        ensure_gitignore_entry(dir.path()).unwrap();
        let second = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert_eq!(first, second);
    }

    // --- package installation ---

    /// Returns `true` if `path` exists and carries the Unix executable bit.
    /// Non-Unix targets only assert existence (mode bits are Unix-only).
    fn is_executable(path: &Path) -> bool {
        if !path.exists() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path).unwrap().permissions().mode();
            mode & 0o111 == 0o111
        }
        #[cfg(not(unix))]
        {
            true
        }
    }

    fn render_inputs() -> crate::skills::RenderInputs<'static> {
        crate::skills::RenderInputs {
            branch: "feat/x",
            root: false,
            broker_url: "http://127.0.0.1:9119",
            project: "proj",
            gates: crate::skills::GateCommands::default(),
            backends: &[],
            family: crate::agent_cli::CliFamily::Generic,
            ..crate::skills::test_support::render_inputs()
        }
    }

    /// Provisions the packages a worktree with these inputs selects.
    fn provision(worktree: &Path, broker: bool, docs: bool) -> Result<(), PawError> {
        let empty = TempDir::new().unwrap();
        let packages = crate::skills::resolve_worktree_packages(
            crate::skills::WorktreeInputs {
                broker_enabled: broker,
                docs_base_url_configured: docs,
                ..Default::default()
            },
            empty.path(),
        )
        .unwrap();
        provision_worktree_helpers(worktree, &packages, &render_inputs())
    }

    fn refresh(root: &Path) -> Vec<(String, WriteOutcome)> {
        refresh_root_scripts(root, &config::PawConfig::default()).unwrap()
    }

    /// A committed symlink at `.git-paw/skills` would redirect the installs
    /// outside the repository; the refresh refuses and writes nothing there.
    #[cfg(unix)]
    #[test]
    fn install_refuses_a_symlinked_skills_directory() {
        let repo = TempDir::new().unwrap();
        let elsewhere = TempDir::new().unwrap();
        fs::create_dir_all(repo.path().join(".git-paw")).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), repo.path().join(".git-paw/skills")).unwrap();

        let result = refresh_root_scripts(repo.path(), &config::PawConfig::default());
        assert!(
            result.is_err(),
            "a symlinked skills directory must be refused"
        );
        assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    }

    // skill-packages / Scenario: A symlink at an install target is refused —
    // the write names the path and leaves the link's target untouched (and
    // un-chmod-ed).
    #[cfg(unix)]
    #[test]
    fn a_symlink_at_an_install_target_is_refused() {
        use std::os::unix::fs::PermissionsExt;

        let worktree = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let victim = outside.path().join("victim.txt");
        fs::write(&victim, "untouched").unwrap();
        fs::set_permissions(&victim, fs::Permissions::from_mode(0o600)).unwrap();

        let scripts = worktree.path().join(".git-paw").join("scripts");
        fs::create_dir_all(&scripts).unwrap();
        std::os::unix::fs::symlink(&victim, scripts.join("broker.sh")).unwrap();

        for result in [
            provision(worktree.path(), true, false),
            refresh_root_scripts(worktree.path(), &config::PawConfig::default()).map(|_| ()),
        ] {
            let msg = result
                .expect_err("the install must refuse to write through a symlink")
                .to_string();
            assert!(
                msg.contains("symlink") && msg.contains(".git-paw/scripts/broker.sh"),
                "the error must name the refusal and the path; got: {msg}"
            );
        }
        assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");
        assert_eq!(
            fs::metadata(&victim).unwrap().permissions().mode() & 0o777,
            0o600,
            "the symlink target must not be chmod-ed"
        );
    }

    // skill-packages / Scenario: A reader of the old script is not cut off by
    // a refresh — an open handle keeps reading the complete stale bytes, and
    // the path then holds the complete bundled script, already executable.
    #[test]
    fn a_reader_of_the_old_script_is_not_cut_off_by_a_refresh() {
        use std::io::Read as _;

        let dir = TempDir::new().unwrap();
        refresh(dir.path());
        let sweep = dir
            .path()
            .join(".git-paw/skills/orchestrator/scripts/sweep.sh");
        let stale = format!("#!/usr/bin/env bash\n# stale\n{}\n", "x".repeat(64 * 1024));
        fs::write(&sweep, &stale).unwrap();
        let mut reader = fs::File::open(&sweep).unwrap();

        refresh(dir.path());

        let mut seen = String::new();
        reader.read_to_string(&mut seen).unwrap();
        assert_eq!(seen, stale, "the open handle must read the whole old file");
        assert_eq!(
            fs::read_to_string(&sweep).unwrap(),
            bundled_script("sweep.sh")
        );
        assert!(is_executable(&sweep));
    }

    // skill-packages / Scenario: No temporary file is left behind.
    #[test]
    fn no_temporary_file_is_left_behind() {
        let dir = TempDir::new().unwrap();
        let installed: Vec<String> = refresh(dir.path()).into_iter().map(|(r, _)| r).collect();
        // A second pass over stale files exercises the replace path too.
        fs::write(dir.path().join(".git-paw/scripts/sweep.sh"), "stale").unwrap();
        refresh(dir.path());

        let mut dirs = vec![dir.path().join(COMPAT_SCRIPTS_DIR)];
        for package in crate::skills::bundled_packages() {
            let root = dir.path().join(SKILLS_DIR).join(package.name);
            dirs.push(root.join("scripts"));
            dirs.push(root);
        }
        for d in dirs.into_iter().filter(|d| d.is_dir()) {
            for entry in fs::read_dir(&d).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    continue;
                }
                let rel = path
                    .strip_prefix(dir.path())
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                assert!(installed.contains(&rel), "unexpected file {rel}");
            }
        }
    }

    // skill-packages / Scenario: Init installs every package at the root (the
    // refresh `run_init` calls) — every registered package's SKILL.md, its
    // helpers executable under `scripts/`, and no `assets/`.
    #[test]
    fn the_root_refresh_installs_every_package() {
        let dir = TempDir::new().unwrap();
        refresh(dir.path());
        for package in crate::skills::bundled_packages() {
            let root = dir.path().join(SKILLS_DIR).join(package.name);
            assert!(root.join("SKILL.md").is_file(), "{}", package.name);
            assert!(!root.join("assets").exists(), "{}", package.name);
            for script in package.scripts {
                let path = root.join(script.path);
                assert!(is_executable(&path), "{}", path.display());
                assert_eq!(fs::read_to_string(&path).unwrap(), script.content);
            }
        }
    }

    // skill-packages / Scenario: The compatibility copy matches the package
    // copy — byte-identical, same executable mode.
    #[test]
    fn the_compatibility_copy_matches_the_package_copy() {
        let dir = TempDir::new().unwrap();
        refresh(dir.path());
        for package in crate::skills::bundled_packages() {
            for script in package.scripts {
                let package_copy = dir
                    .path()
                    .join(SKILLS_DIR)
                    .join(package.name)
                    .join(script.path);
                let compat = dir.path().join(COMPAT_SCRIPTS_DIR).join(script.file_name());
                assert_eq!(fs::read(&compat).unwrap(), fs::read(&package_copy).unwrap());
                assert!(is_executable(&compat), "{}", compat.display());
            }
        }
    }

    // skill-packages / Scenario: The worktree's SKILL.md is rendered for that
    // agent.
    #[test]
    fn the_worktree_skill_md_is_rendered_for_that_agent() {
        let dir = TempDir::new().unwrap();
        provision(dir.path(), true, false).unwrap();
        let skill =
            fs::read_to_string(dir.path().join(".git-paw/skills/coordination/SKILL.md")).unwrap();
        assert!(skill.starts_with("---\nname: coordination\n"), "{skill}");
        assert!(skill.contains("feat-x"), "{skill}");
        for placeholder in [
            "{{BRANCH_ID}}",
            "{{GIT_PAW_BROKER_URL}}",
            "{{PROJECT_NAME}}",
        ] {
            assert!(
                !skill.contains(placeholder),
                "{placeholder} left in {skill}"
            );
        }
    }

    // broker-agent-helper / Scenario: start provisions the broker helper into
    // each worktree — executable, matching the embedded asset, with its
    // byte-identical compatibility copy.
    #[test]
    fn provision_writes_executable_broker_helper_when_broker_enabled() {
        let dir = TempDir::new().unwrap();
        provision(dir.path(), true, false).unwrap();
        let broker = dir
            .path()
            .join(".git-paw/skills/coordination/scripts/broker.sh");
        assert!(is_executable(&broker), "broker.sh must be executable");
        assert_eq!(
            fs::read_to_string(&broker).unwrap(),
            bundled_script("broker.sh")
        );
        let compat = dir.path().join(".git-paw/scripts/broker.sh");
        assert!(is_executable(&compat));
        assert_eq!(fs::read(&compat).unwrap(), fs::read(&broker).unwrap());
        assert!(!dir.path().join(".git-paw/skills/orchestrator").exists());
    }

    // broker-agent-helper / Scenario: docs-fetch helper provisioned only when
    // configured.
    #[test]
    fn provision_writes_docs_fetch_only_when_configured() {
        let unset = TempDir::new().unwrap();
        provision(unset.path(), true, false).unwrap();
        assert!(!unset.path().join(".git-paw/skills/docs-fetch").exists());
        assert!(!unset.path().join(".git-paw/scripts/docs-fetch.sh").exists());

        let set = TempDir::new().unwrap();
        provision(set.path(), true, true).unwrap();
        let docs_fetch = set
            .path()
            .join(".git-paw/skills/docs-fetch/scripts/docs-fetch.sh");
        assert!(is_executable(&docs_fetch));
        assert_eq!(
            fs::read_to_string(&docs_fetch).unwrap(),
            bundled_script("docs-fetch.sh")
        );
        assert!(is_executable(
            &set.path().join(".git-paw/scripts/docs-fetch.sh")
        ));
        assert!(is_executable(
            &set.path()
                .join(".git-paw/skills/coordination/scripts/broker.sh")
        ));
    }

    // Broker disabled → no coordination package (mirrors the docs-fetch gate
    // for the broker side of the requirement).
    #[test]
    fn provision_skips_broker_helper_when_broker_disabled() {
        let dir = TempDir::new().unwrap();
        provision(dir.path(), false, false).unwrap();
        assert!(!dir.path().join(".git-paw/skills/coordination").exists());
        assert!(!dir.path().join(".git-paw/scripts/broker.sh").exists());
    }

    // broker-agent-helper / Scenario: provisioning is idempotent and
    // version-matched — re-attaching refreshes a stale helper and its
    // compatibility copy without error.
    #[test]
    fn provision_is_idempotent_and_refreshes_stale_helper() {
        let dir = TempDir::new().unwrap();
        provision(dir.path(), true, true).unwrap();
        let broker = dir
            .path()
            .join(".git-paw/skills/coordination/scripts/broker.sh");
        let compat = dir.path().join(".git-paw/scripts/broker.sh");
        fs::write(&broker, "#!/usr/bin/env bash\n# stale\n").unwrap();
        fs::write(&compat, "#!/usr/bin/env bash\n# stale\n").unwrap();

        provision(dir.path(), true, true).unwrap();
        for path in [&broker, &compat] {
            assert!(is_executable(path));
            assert_eq!(
                fs::read_to_string(path).unwrap(),
                bundled_script("broker.sh")
            );
        }
    }

    // supervisor-launch / Scenario: A stale sweep.sh is replaced on a
    // supervised launch (the refresh the launch calls) — at the package path
    // and in its compatibility copy.
    #[test]
    fn refresh_root_scripts_replaces_a_stale_script() {
        let dir = TempDir::new().unwrap();
        refresh(dir.path());
        let package_copy = dir
            .path()
            .join(".git-paw/skills/orchestrator/scripts/sweep.sh");
        let compat = dir.path().join(".git-paw/scripts/sweep.sh");
        for path in [&package_copy, &compat] {
            fs::write(path, "#!/usr/bin/env bash\n# v0.18 sweep\n").unwrap();
        }

        let outcomes = refresh(dir.path());

        for path in [&package_copy, &compat] {
            assert_eq!(
                fs::read_to_string(path).unwrap(),
                bundled_script("sweep.sh")
            );
            assert!(is_executable(path));
        }
        let changed: Vec<&str> = outcomes
            .iter()
            .filter(|(_, o)| o.changed())
            .map(|(rel, _)| rel.as_str())
            .collect();
        assert_eq!(
            changed,
            [
                ".git-paw/skills/orchestrator/scripts/sweep.sh",
                ".git-paw/scripts/sweep.sh"
            ]
        );
    }

    // supervisor-launch / Scenario: An up-to-date script is not rewritten —
    // every package file and compatibility copy keeps its mtime.
    #[test]
    fn refresh_root_scripts_leaves_current_scripts_untouched() {
        let dir = TempDir::new().unwrap();
        let first = refresh(dir.path());
        assert!(first.iter().all(|(_, o)| *o == WriteOutcome::Created));
        assert!(
            first
                .iter()
                .any(|(rel, _)| rel == ".git-paw/scripts/sweep.sh")
        );

        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        for (rel, _) in &first {
            fs::File::options()
                .write(true)
                .open(dir.path().join(rel))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }

        let second = refresh(dir.path());

        assert_eq!(second.len(), first.len());
        for (rel, outcome) in &second {
            assert_eq!(*outcome, WriteOutcome::Unchanged, "{rel}");
            let mtime = fs::metadata(dir.path().join(rel))
                .unwrap()
                .modified()
                .unwrap();
            assert_eq!(mtime, old, "{rel} was rewritten");
        }
    }

    #[test]
    fn root_packages_render_the_pinned_or_derived_broker_url() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let coordination = |config: &config::PawConfig| {
            render_root_packages(root, config)
                .unwrap()
                .into_iter()
                .find(|(p, _)| p.name == "coordination")
                .map(|(_, files)| files[0].content.clone())
                .unwrap()
        };
        let unpinned = config::PawConfig::default();
        let derived = unpinned.broker.effective_port(root);
        assert!(
            coordination(&unpinned).contains(&format!("http://127.0.0.1:{derived}")),
            "the root skill names the per-repository default, not a session's port"
        );
        let mut pinned = config::PawConfig::default();
        pinned.broker.port = Some(9200);
        assert!(coordination(&pinned).contains("http://127.0.0.1:9200"));
    }

    // The root packages render the orchestrator's reserved id, never the
    // current branch: a branch switch leaves them current, and the root
    // coordination skill never names a branch as its agent.
    #[test]
    fn root_packages_render_the_supervisor_id_whatever_the_branch() {
        let dir = TempDir::new().unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q", "-b", "feat/one"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        let config = config::PawConfig::default();
        let render = |root: &Path| {
            render_root_packages(root, &config)
                .unwrap()
                .into_iter()
                .find(|(p, _)| p.name == "coordination")
                .map(|(_, files)| files[0].content.clone())
                .unwrap()
        };
        let first = render(dir.path());
        assert!(first.contains("--agent orchestrator "), "{first}");
        assert!(!first.contains("feat-one"), "{first}");
        assert!(
            std::process::Command::new("git")
                .args(["checkout", "-q", "-b", "feat/two"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(render(dir.path()), first, "a branch switch changes nothing");
    }

    // skill-packages / Scenario: A gate command configured after init reaches
    // the root skill on the next start — the refresh compares with a fresh
    // render of the current config.
    #[test]
    fn the_root_refresh_renders_from_the_current_config() {
        let dir = TempDir::new().unwrap();
        refresh(dir.path());
        let skill = dir.path().join(".git-paw/skills/orchestrator/SKILL.md");
        assert!(
            fs::read_to_string(&skill)
                .unwrap()
                .contains("(not configured)")
        );

        let mut config = config::PawConfig::default();
        config.supervisor = Some(config::SupervisorConfig {
            test_command: Some("make test".to_string()),
            ..config::SupervisorConfig::default()
        });
        let outcomes = refresh_root_scripts(dir.path(), &config).unwrap();

        assert!(fs::read_to_string(&skill).unwrap().contains("make test"));
        assert!(outcomes.iter().any(|(rel, o)| {
            rel == ".git-paw/skills/orchestrator/SKILL.md" && *o == WriteOutcome::Updated
        }));
    }

    // --- tracked_generated_files ---

    fn git(root: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A repository with `files` written and force-added to the index.
    fn repo_tracking(files: &[&str]) -> TempDir {
        let dir = TempDir::new().unwrap();
        git(dir.path(), &["init", "-q"]);
        for rel in files {
            let path = dir.path().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "x\n").unwrap();
            git(dir.path(), &["add", "-f", rel]);
        }
        dir
    }

    fn tracked(root: &Path) -> Vec<TrackedGenerated> {
        tracked_generated_files(&crate::command_runner::RealCommandRunner, root)
            .expect("git query succeeds")
    }

    // preflight-diagnostics / Scenario: Committed helper copies are flagged.
    #[test]
    fn tracked_helper_copies_are_found_under_their_entry() {
        let dir = repo_tracking(&[".git-paw/scripts/broker.sh", ".git-paw/scripts/sweep.sh"]);
        assert_eq!(
            tracked(dir.path()),
            vec![TrackedGenerated {
                entry: ".git-paw/scripts/",
                files: vec![
                    ".git-paw/scripts/broker.sh".to_string(),
                    ".git-paw/scripts/sweep.sh".to_string(),
                ],
            }]
        );
    }

    // preflight-diagnostics / Scenario: A tracked config is not flagged.
    #[test]
    fn a_tracked_config_is_never_listed() {
        let dir = repo_tracking(&[".git-paw/config.toml"]);
        assert_eq!(tracked(dir.path()), Vec::new());
    }

    #[test]
    fn an_untracked_generated_file_is_not_listed() {
        let dir = repo_tracking(&[]);
        let path = dir.path().join(".git-paw/scripts/broker.sh");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "x\n").unwrap();
        assert_eq!(tracked(dir.path()), Vec::new());
    }

    #[test]
    fn a_tracked_file_entry_matches_only_itself() {
        let dir = repo_tracking(&[
            ".git-paw/session-summary.md",
            ".git-paw/session-summary.md.bak",
        ]);
        assert_eq!(
            tracked(dir.path()),
            vec![TrackedGenerated {
                entry: ".git-paw/session-summary.md",
                files: vec![".git-paw/session-summary.md".to_string()],
            }]
        );
    }

    #[test]
    fn outside_a_repository_the_query_reports_nothing() {
        let dir = TempDir::new().unwrap();
        assert_eq!(
            tracked_generated_files(&crate::command_runner::RealCommandRunner, dir.path()),
            None
        );
    }

    #[test]
    fn the_remedy_names_each_entry_once() {
        let tracked = vec![
            TrackedGenerated {
                entry: ".git-paw/scripts/",
                files: vec![
                    ".git-paw/scripts/broker.sh".to_string(),
                    ".git-paw/scripts/sweep.sh".to_string(),
                ],
            },
            TrackedGenerated {
                entry: ".git-paw/session-summary.md",
                files: vec![".git-paw/session-summary.md".to_string()],
            },
        ];
        assert_eq!(
            tracked_generated_detail(&tracked),
            "3 generated files are tracked in the index: .git-paw/scripts/broker.sh, \
             .git-paw/scripts/sweep.sh, .git-paw/session-summary.md"
        );
        assert!(
            tracked_generated_remedy(&tracked)
                .contains("`git rm -r --cached .git-paw/scripts/ .git-paw/session-summary.md`")
        );
    }

    // --- root packages rendered from the embedded skills only ---

    /// `render_root_packages` for `root`, resolving every skill from the
    /// embedded defaults so no user override changes what a test sees.
    fn embedded_root_packages(
        root: &Path,
        config: &config::PawConfig,
    ) -> Vec<(
        &'static crate::skills::BundledPackage,
        Vec<crate::skills::RenderedFile>,
    )> {
        render_root_packages_with(root, config, |name| {
            crate::skills::resolve_from(name, &crate::skills::SkillRoots::default())
        })
        .unwrap()
    }

    /// The rendered orchestrator `SKILL.md` followed by its spec-audit
    /// reference: content requirements are satisfied package-wide.
    fn orchestrator_package_text(config: &config::PawConfig) -> String {
        let dir = TempDir::new().unwrap();
        let rendered = embedded_root_packages(dir.path(), config);
        let (_, files) = rendered
            .iter()
            .find(|(p, _)| p.name == "orchestrator")
            .unwrap();
        let file = |path: &str| {
            files
                .iter()
                .find(|f| f.path == path)
                .unwrap_or_else(|| panic!("orchestrator renders {path}"))
                .content
                .clone()
        };
        format!(
            "{}\n{}",
            file("SKILL.md"),
            file("references/gates/spec-audit.md")
        )
    }

    // core-init / Scenario: Init renders without a session
    #[test]
    fn the_root_orchestrator_renders_without_a_session() {
        let mut config = config::PawConfig::default();
        config.specs = Some(config::SpecsConfig {
            dir: None,
            spec_type: Some("openspec".to_string()),
            wave: None,
        });
        let md = orchestrator_package_text(&config);
        let doctrine = include_str!("../assets/spec-path-doctrine/openspec.md");
        assert!(md.contains(doctrine.trim()), "OpenSpec doctrine rendered");
        assert!(!md.contains("{{GIT_PAW_BROKER_URL}}"));
        assert!(!md.contains("http://"));
        assert!(!md.contains("paw-"), "no session name");
        assert!(md.contains("{{CHANGE_ID}}"));
        assert_eq!(
            md.matches("{{").count(),
            md.matches("{{CHANGE_ID}}").count(),
            "no other placeholder may remain"
        );
    }

    // core-init / Scenario: No spec system renders the doctrine sentinel
    #[test]
    fn without_a_spec_system_the_root_orchestrator_renders_the_sentinel() {
        let md = orchestrator_package_text(&config::PawConfig::default());
        assert!(md.contains("no spec backend resolved for this session"));
    }

    // skill-packages / Scenario: The root-only skill exports come from the
    // registry (superseded by *Init installs every package at the root*);
    // skill-standardized / Scenario: Exported cli-setup skill passes
    // standardized validation; skill-agent / Scenario: A headless hand-off
    // that reads SKILL.md reaches the gates; core-init / Scenario: Skill
    // directory is gitignored, and the exports stay out of `git add -A` even
    // when the root `.gitignore` lacks that entry.
    #[test]
    fn the_root_install_holds_exactly_the_registered_packages_and_stays_untracked() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]);
        install_packages(
            root,
            &embedded_root_packages(root, &config::PawConfig::default()),
        )
        .unwrap();

        let mut expected: Vec<&str> = crate::skills::bundled_packages()
            .iter()
            .map(|p| p.name)
            .collect();
        let mut installed: Vec<String> = fs::read_dir(root.join(SKILLS_DIR))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.path().join("SKILL.md").is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        installed.sort();
        expected.sort_unstable();
        assert_eq!(installed, expected);

        let orchestrator =
            crate::skills::validate_skill_dir(&root.join(SKILLS_DIR).join("orchestrator"))
                .expect("the installed orchestrator skill validates");
        assert_eq!(orchestrator.name, "orchestrator");
        let cli_setup = crate::skills::validate_skill_dir(&root.join(SKILLS_DIR).join("cli-setup"))
            .expect("the installed cli-setup skill validates");
        assert_eq!(cli_setup.name, "cli-setup");
        let resolved =
            crate::skills::resolve_from("cli-setup", &crate::skills::SkillRoots::default())
                .unwrap();
        assert_eq!(
            cli_setup.description,
            resolved.metadata.expect("frontmatter").description
        );
        let exported =
            fs::read_to_string(root.join(SKILLS_DIR).join("cli-setup/SKILL.md")).unwrap();
        let body = exported
            .splitn(3, "---\n")
            .nth(2)
            .expect("body after frontmatter");
        assert_eq!(
            body.trim_end(),
            resolved.content.trim_end(),
            "the export carries the resolved skill body"
        );

        // Every reference path the installed SKILL.md names exists, the three
        // gates among them.
        let prefix = ".git-paw/skills/orchestrator/references/";
        let md = fs::read_to_string(root.join(SKILLS_DIR).join("orchestrator/SKILL.md")).unwrap();
        let mut named: Vec<&str> = md
            .match_indices(prefix)
            .map(|(at, _)| {
                let rest = &md[at..];
                let end = rest
                    .find(|c: char| c == '`' || c.is_whitespace() || c == ')')
                    .unwrap_or(rest.len());
                &rest[..end]
            })
            .collect();
        named.sort_unstable();
        named.dedup();
        for gate in ["spec-audit", "doc-audit", "security-audit"] {
            let path = format!("{prefix}gates/{gate}.md");
            assert!(
                named.contains(&path.as_str()),
                "SKILL.md names `{path}`; it names {named:?}"
            );
        }
        for path in named {
            // A path ending in `/` names the references directory itself.
            let exists = if path.ends_with('/') {
                root.join(path).is_dir()
            } else {
                root.join(path).is_file()
            };
            assert!(exists, "`{path}`, named by the installed SKILL.md, exists");
        }

        // No root `.gitignore` yet: the skills directory ignores itself.
        let status = std::process::Command::new("git")
            .args(["status", "--porcelain", "--untracked-files=all"])
            .current_dir(root)
            .output()
            .unwrap();
        let listing = String::from_utf8_lossy(&status.stdout);
        assert!(
            !listing.contains(".git-paw/skills"),
            "exported skills must stay untracked:\n{listing}"
        );
        assert!(ensure_gitignore_entry(root).unwrap());
        let gitignore = fs::read_to_string(root.join(".gitignore")).unwrap();
        assert!(gitignore.lines().any(|l| l.trim() == ".git-paw/skills/"));
    }
}
