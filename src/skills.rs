//! Agent skill template loading and rendering.
//!
//! Skills follow the agentskills.io specification: each skill is a directory containing
//! a SKILL.md file with YAML frontmatter and optional resource subdirectories
//! (scripts/, references/, assets/).
//!
//! ## Resolution order
//!
//! [`resolve`]`(name, repo_root)` searches, first match wins:
//!
//! 1. **Repository override** — `<main>/.agents/skills/<name>/SKILL.md`, where
//!    `<main>` is the main working tree of the repository containing
//!    `repo_root` (never a linked worktree, never the current directory or a
//!    directory above the repository)
//! 2. **User override** — `<config_dir>/git-paw/agent-skills/<name>/SKILL.md`
//! 3. **Embedded default** — compiled into the binary via `include_str!`
//!
//! Overrides use the directory form only and replace the skill text only.
//! `supervisor` is an alias of `orchestrator`; [`CLI_SETUP_SKILL`] is never
//! overridden. If no level has the skill, resolution fails with
//! [`SkillError::UnknownSkill`]. [`resolve_from`] is the same search over
//! explicit [`SkillRoots`], reserved for this module and tests.
//!
//! ## Substitution rules
//!
//! During [`render`], the template content undergoes placeholder substitution:
//!
//! - `{{BRANCH_ID}}` is replaced with the slugified branch name (`feat/foo` → `feat-foo`)
//! - `{{PROJECT_NAME}}` is replaced with the project name sanitised to a tmux-safe slug
//!   (e.g. `"git-paw"`), because templates use it as the `paw-{{PROJECT_NAME}}` tmux
//!   session name the agent types into `tmux` commands
//! - `{{GIT_PAW_BROKER_URL}}` is substituted at render time with the actual broker URL
//! - `{{SKILL_NAME}}` is replaced with the skill name from metadata
//! - `{{SKILL_DESCRIPTION}}` is replaced with the skill description from metadata
//! - `{{CLI_NOTES}}` / `{{CLI_BOOT_NOTES}}` are replaced with the per-CLI skill /
//!   boot fragment selected for the agent's CLI family ([`select_fragment`])

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};

use crate::agent_cli::{BootForm, CliFamily, CliProfile};
use crate::config::CustomCli;
use crate::domain::SessionName;

/// One file of a bundled skill package, embedded at compile time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundledFile {
    /// Path relative to the package root (e.g. `"scripts/broker.sh"`).
    pub path: &'static str,
    /// Repository-relative path of the source file the content is embedded
    /// from (e.g. `"assets/agent-skills/coordination/scripts/broker.sh"`).
    pub source: &'static str,
    /// The embedded file content.
    pub content: &'static str,
}

impl BundledFile {
    /// The file's name — its last path component, which is also the name a
    /// helper script is installed under in its package's `scripts/` and in the
    /// `.git-paw/scripts/` compatibility directory.
    #[must_use]
    pub fn file_name(&self) -> &'static str {
        self.path.rsplit('/').next().unwrap_or(self.path)
    }
}

/// Where a bundled package may be provisioned beyond the repository root.
///
/// The gate governs agent-worktree selection only (see
/// [`packages_for_worktree`]); `git paw init` and every `git paw start`
/// install every package at the root regardless.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProvisionGate {
    /// Root only: never provisioned into an agent worktree; installed at the
    /// repository root only.
    RootOnly,
    /// Provisioned into an agent worktree when the broker is enabled.
    BrokerEnabled,
    /// Provisioned into an agent worktree when `docs_base_url` is explicitly
    /// configured.
    DocsBaseUrlConfigured,
}

/// A bundled skill shipped as an agentskills.io package: a `SKILL.md` plus
/// the scripts, references and assets the package owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundledPackage {
    /// The package (and skill) name, equal to its directory name.
    pub name: &'static str,
    /// The package's `SKILL.md`.
    pub skill_md: BundledFile,
    /// Helper scripts under `scripts/`, in install order. Every package that
    /// ships a helper lists the shared `_paw_common.sh` preamble first.
    pub scripts: &'static [BundledFile],
    /// Reference documents under `references/`.
    pub references: &'static [BundledFile],
    /// Assets under `assets/` (e.g. the boot-block templates).
    pub assets: &'static [BundledFile],
    /// Where the package is provisioned.
    pub gate: ProvisionGate,
}

impl BundledPackage {
    /// Every file of the package — `SKILL.md`, scripts, references, assets.
    pub fn files(&self) -> impl Iterator<Item = &BundledFile> {
        std::iter::once(&self.skill_md)
            .chain(self.scripts)
            .chain(self.references)
            .chain(self.assets)
    }

    /// The package's helper scripts other than the shared preamble.
    pub fn helpers(&self) -> impl Iterator<Item = &BundledFile> {
        self.scripts
            .iter()
            .filter(|f| f.file_name() != PAW_COMMON_SCRIPT)
    }

    /// The package's install directory relative to a checkout root, e.g.
    /// `.git-paw/skills/coordination`.
    #[must_use]
    pub fn install_dir(&self) -> String {
        format!("{INSTALL_DIR}/{}", self.name)
    }

    /// The package's installed `SKILL.md`, relative to a checkout root.
    #[must_use]
    pub fn skill_md_path(&self) -> String {
        format!("{}/{}", self.install_dir(), self.skill_md.path)
    }

    /// The invocation path of each of the package's helpers (shared preamble
    /// excluded) relative to a checkout root, e.g.
    /// `.git-paw/skills/coordination/scripts/broker.sh`.
    pub fn helper_paths(&self) -> impl Iterator<Item = String> + '_ {
        self.helpers()
            .map(move |f| format!("{}/{}", self.install_dir(), f.path))
    }

    /// The `description` field of the package's embedded `SKILL.md`
    /// frontmatter (empty when it has none).
    #[must_use]
    pub fn description(&self) -> String {
        parse_standardized_metadata(self.skill_md.content)
            .ok()
            .and_then(|(metadata, _)| metadata)
            .map(|m| m.description)
            .unwrap_or_default()
    }
}

/// The directory bundled packages are installed under, relative to a
/// checkout root (the repository root or an agent worktree).
pub const INSTALL_DIR: &str = ".git-paw/skills";

/// The helper placeholders bundled prose names helpers through, each with the
/// package and helper file it renders to.
const HELPER_PLACEHOLDERS: [(&str, &str, &str); 3] = [
    ("{{BROKER_HELPER}}", "coordination", "broker.sh"),
    ("{{SWEEP_HELPER}}", "orchestrator", "sweep.sh"),
    ("{{DOCS_FETCH_HELPER}}", "docs-fetch", "docs-fetch.sh"),
];

/// The invocation path of the bundled helper `file_name` — its package path,
/// e.g. `.git-paw/skills/orchestrator/scripts/sweep.sh` — derived from the
/// registry, or `None` when no registered package ships it.
#[must_use]
pub fn helper_invocation_path(file_name: &str) -> Option<String> {
    BUNDLED_PACKAGES.iter().find_map(|p| {
        p.helpers()
            .find(|f| f.file_name() == file_name)
            .map(|f| format!("{}/{}", p.install_dir(), f.path))
    })
}

/// Substitutes `{{BROKER_HELPER}}`, `{{SWEEP_HELPER}}` and
/// `{{DOCS_FETCH_HELPER}}` with their package invocation paths. Every renderer
/// of bundled prose calls this, so no bundled prose carries a literal helper
/// path and a future move is one registry edit.
#[must_use]
pub fn substitute_helper_paths(text: &str) -> String {
    let mut out = text.to_string();
    for (placeholder, package, helper) in HELPER_PLACEHOLDERS {
        if out.contains(placeholder) {
            let path = bundled_package(package)
                .and_then(|p| {
                    p.helpers()
                        .find(|f| f.file_name() == helper)
                        .map(|f| (p, f))
                })
                .map(|(p, f)| format!("{}/{}", p.install_dir(), f.path))
                .unwrap_or_default();
            out = out.replace(placeholder, &path);
        }
    }
    out
}

/// File name of the shared shell preamble every helper sources.
pub const PAW_COMMON_SCRIPT: &str = "_paw_common.sh";

/// The shared shell preamble; one source, listed in every helper-shipping
/// package's scripts.
const PAW_COMMON: BundledFile = BundledFile {
    path: "scripts/_paw_common.sh",
    source: "assets/agent-skills/_shared/scripts/_paw_common.sh",
    content: include_str!("../assets/agent-skills/_shared/scripts/_paw_common.sh"),
};

/// The registered bundled packages, in registry order.
///
/// Order matters: [`crate::init::refresh_root_scripts`] installs the packages
/// (and the compatibility copies, first occurrence of each script) in this
/// order, and [`packages_for_worktree`] returns its selection — and so the
/// managed block's `## Skills` index — in this order.
static BUNDLED_PACKAGES: [BundledPackage; 8] = [
    BundledPackage {
        name: "orchestrator",
        skill_md: BundledFile {
            path: "SKILL.md",
            source: "assets/agent-skills/orchestrator/SKILL.md",
            content: include_str!("../assets/agent-skills/orchestrator/SKILL.md"),
        },
        scripts: &[
            PAW_COMMON,
            BundledFile {
                path: "scripts/sweep.sh",
                source: "assets/agent-skills/orchestrator/scripts/sweep.sh",
                content: include_str!("../assets/agent-skills/orchestrator/scripts/sweep.sh"),
            },
        ],
        // The three audit gates, each a self-contained brief the Workflow
        // points at by its installed path.
        references: &[
            BundledFile {
                path: "references/gates/spec-audit.md",
                source: "assets/agent-skills/orchestrator/references/gates/spec-audit.md",
                content: include_str!(
                    "../assets/agent-skills/orchestrator/references/gates/spec-audit.md"
                ),
            },
            BundledFile {
                path: "references/gates/doc-audit.md",
                source: "assets/agent-skills/orchestrator/references/gates/doc-audit.md",
                content: include_str!(
                    "../assets/agent-skills/orchestrator/references/gates/doc-audit.md"
                ),
            },
            BundledFile {
                path: "references/gates/security-audit.md",
                source: "assets/agent-skills/orchestrator/references/gates/security-audit.md",
                content: include_str!(
                    "../assets/agent-skills/orchestrator/references/gates/security-audit.md"
                ),
            },
        ],
        assets: &[],
        gate: ProvisionGate::RootOnly,
    },
    BundledPackage {
        name: "coordination",
        skill_md: BundledFile {
            path: "SKILL.md",
            source: "assets/agent-skills/coordination/SKILL.md",
            content: include_str!("../assets/agent-skills/coordination/SKILL.md"),
        },
        scripts: &[
            PAW_COMMON,
            BundledFile {
                path: "scripts/broker.sh",
                source: "assets/agent-skills/coordination/scripts/broker.sh",
                content: include_str!("../assets/agent-skills/coordination/scripts/broker.sh"),
            },
        ],
        references: &[],
        assets: &[
            BundledFile {
                path: "assets/boot-block.md",
                source: "assets/agent-skills/coordination/assets/boot-block.md",
                content: include_str!("../assets/agent-skills/coordination/assets/boot-block.md"),
            },
            BundledFile {
                path: "assets/boot-block-mcp.md",
                source: "assets/agent-skills/coordination/assets/boot-block-mcp.md",
                content: include_str!(
                    "../assets/agent-skills/coordination/assets/boot-block-mcp.md"
                ),
            },
            BundledFile {
                path: "assets/cli/claude/skill.md",
                source: "assets/agent-skills/coordination/assets/cli/claude/skill.md",
                content: include_str!(
                    "../assets/agent-skills/coordination/assets/cli/claude/skill.md"
                ),
            },
            BundledFile {
                path: "assets/cli/claude/boot.md",
                source: "assets/agent-skills/coordination/assets/cli/claude/boot.md",
                content: include_str!(
                    "../assets/agent-skills/coordination/assets/cli/claude/boot.md"
                ),
            },
            BundledFile {
                path: "assets/cli/codex/skill.md",
                source: "assets/agent-skills/coordination/assets/cli/codex/skill.md",
                content: include_str!(
                    "../assets/agent-skills/coordination/assets/cli/codex/skill.md"
                ),
            },
            BundledFile {
                path: "assets/cli/generic/skill.md",
                source: "assets/agent-skills/coordination/assets/cli/generic/skill.md",
                content: include_str!(
                    "../assets/agent-skills/coordination/assets/cli/generic/skill.md"
                ),
            },
            BundledFile {
                path: "assets/cli/generic/boot.md",
                source: "assets/agent-skills/coordination/assets/cli/generic/boot.md",
                content: include_str!(
                    "../assets/agent-skills/coordination/assets/cli/generic/boot.md"
                ),
            },
        ],
        gate: ProvisionGate::BrokerEnabled,
    },
    BundledPackage {
        name: "docs-fetch",
        skill_md: BundledFile {
            path: "SKILL.md",
            source: "assets/agent-skills/docs-fetch/SKILL.md",
            content: include_str!("../assets/agent-skills/docs-fetch/SKILL.md"),
        },
        scripts: &[
            PAW_COMMON,
            BundledFile {
                path: "scripts/docs-fetch.sh",
                source: "assets/agent-skills/docs-fetch/scripts/docs-fetch.sh",
                content: include_str!("../assets/agent-skills/docs-fetch/scripts/docs-fetch.sh"),
            },
        ],
        references: &[],
        assets: &[],
        gate: ProvisionGate::DocsBaseUrlConfigured,
    },
    // Carries the consent rules for `git paw setup-cli` — the only command
    // that writes into an agent CLI's own settings file. Ships no helper.
    BundledPackage {
        name: "cli-setup",
        skill_md: BundledFile {
            path: "SKILL.md",
            source: "assets/agent-skills/cli-setup/SKILL.md",
            content: include_str!("../assets/agent-skills/cli-setup/SKILL.md"),
        },
        scripts: &[],
        references: &[],
        assets: &[],
        gate: ProvisionGate::RootOnly,
    }, // Delegate role: a broad read-only sweep returning a map. Root-only: never selected for a worktree.
    BundledPackage {
        name: "explorer",
        skill_md: BundledFile {
            path: "SKILL.md",
            source: "assets/agent-skills/explorer/SKILL.md",
            content: include_str!("../assets/agent-skills/explorer/SKILL.md"),
        },
        scripts: &[],
        references: &[],
        assets: &[],
        gate: ProvisionGate::RootOnly,
    },
    // Delegate role: the spec audit gate, included from the orchestrator's reference. Root-only: never selected for a worktree.
    BundledPackage {
        name: "spec-auditor",
        skill_md: BundledFile {
            path: "SKILL.md",
            source: "assets/agent-skills/spec-auditor/SKILL.md",
            content: include_str!("../assets/agent-skills/spec-auditor/SKILL.md"),
        },
        scripts: &[],
        references: &[],
        assets: &[],
        gate: ProvisionGate::RootOnly,
    },
    // Delegate role: the doc audit gate, included from the orchestrator's reference. Root-only: never selected for a worktree.
    BundledPackage {
        name: "doc-auditor",
        skill_md: BundledFile {
            path: "SKILL.md",
            source: "assets/agent-skills/doc-auditor/SKILL.md",
            content: include_str!("../assets/agent-skills/doc-auditor/SKILL.md"),
        },
        scripts: &[],
        references: &[],
        assets: &[],
        gate: ProvisionGate::RootOnly,
    },
    // Delegate role: the security audit gate, included from the orchestrator's reference. Root-only: never selected for a worktree.
    BundledPackage {
        name: "security-auditor",
        skill_md: BundledFile {
            path: "SKILL.md",
            source: "assets/agent-skills/security-auditor/SKILL.md",
            content: include_str!("../assets/agent-skills/security-auditor/SKILL.md"),
        },
        scripts: &[],
        references: &[],
        assets: &[],
        gate: ProvisionGate::RootOnly,
    },
];

/// The compile-time registry of every bundled skill package — the single
/// source of the bundled skill set for embedded resolution, `git paw init`,
/// worktree provisioning, the `.git-paw/skills/` export, doctor and the
/// `git paw setup-cli` grant table.
#[must_use]
pub fn bundled_packages() -> &'static [BundledPackage] {
    &BUNDLED_PACKAGES
}

/// Looks up a registered bundled package by its name.
#[must_use]
pub fn bundled_package(name: &str) -> Option<&'static BundledPackage> {
    BUNDLED_PACKAGES.iter().find(|p| p.name == name)
}

/// The inputs that decide which bundled packages an agent worktree receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WorktreeInputs {
    /// Whether the broker is enabled for the session.
    pub broker_enabled: bool,
    /// Whether `docs_base_url` is explicitly configured.
    pub docs_base_url_configured: bool,
}

/// Decides which bundled packages an agent worktree receives, in registry
/// order. Pure: no I/O. Root-only packages are never selected.
#[must_use]
pub fn packages_for_worktree(inputs: WorktreeInputs) -> Vec<&'static BundledPackage> {
    BUNDLED_PACKAGES
        .iter()
        .filter(|p| match p.gate {
            ProvisionGate::RootOnly => false,
            ProvisionGate::BrokerEnabled => inputs.broker_enabled,
            ProvisionGate::DocsBaseUrlConfigured => inputs.docs_base_url_configured,
        })
        .collect()
}

/// Resolves the skill template of every package [`packages_for_worktree`]
/// selects for `inputs`, in registry order — the one selection a launch path
/// uses both to provision the worktree's packages and to inject their skill
/// text into its managed block.
///
/// # Errors
///
/// Returns the [`resolve`] error of the first selected package that fails.
pub fn resolve_worktree_packages(
    inputs: WorktreeInputs,
    repo_root: &Path,
) -> Result<Vec<ResolvedPackage>, SkillError> {
    packages_for_worktree(inputs)
        .into_iter()
        .map(|package| {
            resolve(package.name, repo_root).map(|template| ResolvedPackage { package, template })
        })
        .collect()
}

/// A bundled package with its resolved skill template (embedded default or
/// override).
#[derive(Debug, Clone)]
pub struct ResolvedPackage {
    /// The registered package.
    pub package: &'static BundledPackage,
    /// Its resolved skill template.
    pub template: SkillTemplate,
}

/// The values a package is rendered with for one install location: an agent
/// worktree (the agent's branch and the session's broker URL) or the
/// repository root (the orchestrator's reserved id and the configured broker
/// URL).
#[derive(Debug, Clone, Copy)]
pub struct RenderInputs<'a> {
    /// The branch whose slug renders into `{{BRANCH_ID}}`; ignored for the
    /// repository root ([`Self::root`]).
    pub branch: &'a str,
    /// Whether this is the repository-root install, which renders
    /// `{{BRANCH_ID}}` as the orchestrator's reserved id
    /// ([`crate::surface::ROOT_AGENT_ID`]) rather than a branch slug, so
    /// a branch switch never makes the root skills stale.
    pub root: bool,
    /// The broker URL rendered into `{{GIT_PAW_BROKER_URL}}`.
    pub broker_url: &'a str,
    /// The project name rendered into `{{PROJECT_NAME}}`.
    pub project: &'a str,
    /// The `[supervisor]` gate commands.
    pub gates: GateCommands<'a>,
    /// The resolved spec backends.
    pub backends: &'a [crate::specs::SpecBackendKind],
    /// The family of the agent's resolved CLI profile, selecting the per-CLI
    /// fragments ([`select_fragment`]); ignored for the repository root
    /// ([`Self::root`]), which renders [`CliFamily::Generic`].
    pub family: CliFamily,
}

/// One file of a package as installed: its path relative to the package
/// directory, its content, and whether it is an executable helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedFile {
    /// Path relative to the package directory (e.g. `"scripts/broker.sh"`).
    pub path: String,
    /// The content written.
    pub content: String,
    /// Whether the file is a script installed executable.
    pub executable: bool,
}

/// Renders the body of a resolved package's skill — the text inlined into an
/// agent's managed block — for `inputs`.
#[must_use]
pub fn render_package_body(resolved: &ResolvedPackage, inputs: &RenderInputs<'_>) -> String {
    if inputs.root {
        return render_for_supervisor(
            &resolved.template,
            inputs.broker_url,
            inputs.project,
            &inputs.gates,
            inputs.backends,
        );
    }
    render(
        &resolved.template,
        inputs.branch,
        inputs.broker_url,
        inputs.project,
        &inputs.gates,
        inputs.backends,
        inputs.family,
    )
}

/// Renders a resolved package for an install location: its `SKILL.md` (a
/// standardized frontmatter block plus the rendered body; the orchestrator
/// through [`render_standardized`]), its `references/` rendered with the same
/// inputs, and its `scripts/` verbatim. A package's `assets/` are render-time
/// inputs and are never installed.
#[must_use]
pub fn render_package(resolved: &ResolvedPackage, inputs: &RenderInputs<'_>) -> Vec<RenderedFile> {
    let package = resolved.package;
    let skill_md = if package.name == ORCHESTRATOR_SKILL {
        render_standardized(&resolved.template, &inputs.gates, inputs.backends)
    } else {
        to_skill_md(&SkillTemplate {
            content: render_package_body(resolved, inputs),
            ..resolved.template.clone()
        })
    };
    let mut files = vec![RenderedFile {
        path: package.skill_md.path.to_string(),
        content: skill_md,
        executable: false,
    }];
    files.extend(render_references(resolved, inputs));
    for script in package.scripts {
        files.push(RenderedFile {
            path: script.path.to_string(),
            content: script.content.to_string(),
            executable: true,
        });
    }
    files
}

/// The directory, relative to a package root, that holds a package's per-CLI
/// fragments: `assets/cli/<family>/<slot>.md`, `<family>` being
/// [`CliFamily::as_str`].
pub const CLI_FRAGMENT_DIR: &str = "assets/cli";

/// A slot a per-CLI fragment renders into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FragmentSlot {
    /// The skill slot, rendered into `{{CLI_NOTES}}`.
    Skill,
    /// The boot slot, rendered into `{{CLI_BOOT_NOTES}}`.
    Boot,
}

impl FragmentSlot {
    /// Both slots.
    pub const ALL: [Self; 2] = [Self::Skill, Self::Boot];

    /// The placeholder the slot's fragment renders into.
    #[must_use]
    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Skill => "{{CLI_NOTES}}",
            Self::Boot => "{{CLI_BOOT_NOTES}}",
        }
    }

    /// The fragment's file name inside a family directory.
    #[must_use]
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Skill => "skill.md",
            Self::Boot => "boot.md",
        }
    }

    /// The package-relative path of `family`'s fragment for this slot.
    #[must_use]
    pub fn path(self, family: CliFamily) -> String {
        format!(
            "{CLI_FRAGMENT_DIR}/{}/{}",
            family.as_str(),
            self.file_name()
        )
    }
}

/// Selects the per-CLI fragment `package` renders into `slot` for an agent of
/// `family`: the family's own fragment when the package registers one at
/// [`FragmentSlot::path`], else the package's `generic` fragment, else the
/// empty string. Pure; never compares a family or CLI name — the family only
/// names a directory, and a missing entry falls back.
#[must_use]
pub fn select_fragment(
    family: CliFamily,
    slot: FragmentSlot,
    package: &BundledPackage,
) -> &'static str {
    let find = |family: CliFamily| {
        let path = slot.path(family);
        package
            .assets
            .iter()
            .find(|f| f.path == path)
            .map(|f| f.content)
    };
    find(family)
        .or_else(|| find(CliFamily::Generic))
        .unwrap_or("")
}

/// Substitutes `{{CLI_NOTES}}` and `{{CLI_BOOT_NOTES}}` in `text` with the
/// fragments [`select_fragment`] picks from the bundled package `package`
/// for `family`. Text naming no CLI placeholder, or a `package` that is not
/// registered, is returned unchanged.
fn substitute_cli_fragments(text: &str, family: CliFamily, package: &str) -> String {
    let mut out = text.to_string();
    for slot in FragmentSlot::ALL {
        if out.contains(slot.placeholder())
            && let Some(package) = bundled_package(package)
        {
            let fragment = select_fragment(family, slot, package).trim_end();
            out = out.replace(slot.placeholder(), fragment);
        }
    }
    out
}

/// Renders each of a resolved package's `references/` for `inputs`, with the
/// placeholder set its `SKILL.md` is rendered with: the orchestrator's through
/// the session-independent [`render_standardized`] body (no frontmatter),
/// every other package's through [`render_package_body`]. References are
/// always the embedded ones — an override replaces the skill text only.
#[must_use]
pub fn render_references(
    resolved: &ResolvedPackage,
    inputs: &RenderInputs<'_>,
) -> Vec<RenderedFile> {
    let package = resolved.package;
    package
        .references
        .iter()
        .map(|reference| {
            let template = SkillTemplate {
                content: reference.content.to_string(),
                ..resolved.template.clone()
            };
            let content = if package.name == ORCHESTRATOR_SKILL {
                render_standardized_body(&template, &inputs.gates, inputs.backends)
            } else {
                render_package_body(&ResolvedPackage { package, template }, inputs)
            };
            RenderedFile {
                path: reference.path.to_string(),
                content,
                executable: false,
            }
        })
        .collect()
}

/// Joins a package's `SKILL.md` text and its references into one document:
/// the `SKILL.md` text, then each reference introduced by a
/// `## Reference: <path>` heading naming its package-relative path. With no
/// references the `SKILL.md` text is returned unchanged.
#[must_use]
pub fn join_package_document<'a>(
    skill_md: &str,
    references: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> String {
    let mut out = skill_md.to_string();
    for (path, content) in references {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        let _ = write!(out, "\n## Reference: {path}\n\n{content}");
    }
    out
}

/// The unrendered text of a whole package — its `SKILL.md` template followed
/// by each reference template (see [`join_package_document`]) — so a content
/// requirement on the skill is checked against the package as a whole.
#[must_use]
pub fn package_text(package: &BundledPackage) -> String {
    join_package_document(
        package.skill_md.content,
        package.references.iter().map(|r| (r.path, r.content)),
    )
}

/// `template` with its package's reference templates appended to its content
/// (see [`join_package_document`]), so rendering it with any renderer renders
/// the whole package in one pass. A template with no registered package, or
/// whose package has no references, is returned unchanged.
#[must_use]
pub fn with_package_references(template: SkillTemplate) -> SkillTemplate {
    let Some(package) = bundled_package(&template.name) else {
        return template;
    };
    SkillTemplate {
        content: join_package_document(
            &template.content,
            package.references.iter().map(|r| (r.path, r.content)),
        ),
        ..template
    }
}

/// Renders a whole package for `inputs` as one document: the rendered
/// `SKILL.md` ([`render_package`]) followed by each rendered reference
/// ([`render_references`]) under its `## Reference: <path>` heading.
#[must_use]
pub fn render_package_document(resolved: &ResolvedPackage, inputs: &RenderInputs<'_>) -> String {
    let files = render_package(resolved, inputs);
    let references: Vec<&RenderedFile> = files
        .iter()
        .filter(|f| f.path.starts_with("references/"))
        .collect();
    let skill_md = files.first().map_or("", |f| f.content.as_str());
    join_package_document(
        skill_md,
        references
            .iter()
            .map(|f| (f.path.as_str(), f.content.as_str())),
    )
}

/// Returns the content of the named file of the coordination package.
fn coordination_asset(path: &str) -> &'static str {
    bundled_package("coordination")
        .and_then(|p| p.assets.iter().find(|f| f.path == path))
        .map_or("", |f| f.content)
}

/// The governance section heading + intro sentence, compiled into the
/// binary. See [`governance_section_paths`] for the bullet-list assembly
/// that stays compiled around this.
const GOVERNANCE_SECTION_HEADER: &str = include_str!("../assets/governance-section-header.md");

/// Indicates where a resolved skill's content originated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    /// Content came from the binary's compiled-in default.
    Embedded,
    /// Content came from the agentskills.io standard location (.agents/skills/)
    AgentsStandard,
    /// Content came from the user's config directory override
    User,
}

/// Represents the format of a skill (standardized only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum SkillFormat {
    /// Standardized format: directory with SKILL.md + optional subdirectories
    Standardized,
}

/// Standardized skill metadata following agentskills.io specification.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct StandardizedSkillMetadata {
    /// Skill name (max 64 chars, lowercase letters/numbers/hyphens only)
    pub name: String,
    /// Skill description (max 1024 chars)
    pub description: String,
    /// Optional license information
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Optional compatibility information
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compatibility: Option<String>,
    /// Optional metadata
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Value>,
}

/// A loaded skill template ready for rendering.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillTemplate {
    /// The skill name (e.g. `"coordination"`).
    pub name: String,
    /// The unrendered template content with placeholders.
    pub content: String,
    /// Where the content was loaded from.
    pub source: Source,
    /// The format of the skill (legacy or standardized).
    pub format: SkillFormat,
    /// Optional metadata for standardized skills.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<StandardizedSkillMetadata>,
    /// Optional resource paths for standardized skills.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_paths: Option<Vec<PathBuf>>,
    /// The `SKILL.md` that supplied the content, `None` for the embedded
    /// default. Diagnostic only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_path: Option<PathBuf>,
}

/// Errors that can occur during skill loading.
#[derive(Debug, thiserror::Error)]
pub enum SkillError {
    /// No embedded or user override found for the requested skill name.
    #[error("unknown skill '{name}' — no embedded default or user override exists")]
    UnknownSkill {
        /// The skill name that was requested.
        name: String,
    },

    /// Standardized skill validation failed.
    #[error("skill '{name}' validation failed: {reason}")]
    ValidationError {
        /// The skill name that failed validation.
        name: String,
        /// The validation error reason.
        reason: String,
    },

    /// Standardized skill directory cannot be read.
    #[error("cannot read skill directory at '{}' — check directory permissions", path.display())]
    DirectoryReadError {
        /// The path that could not be read.
        path: PathBuf,
        /// The underlying I/O error.
        source: std::io::Error,
    },

    /// An override's `SKILL.md` resolves, through a symlink, outside its
    /// override directory (or a repository override directory outside the
    /// repository).
    #[error(
        "skill override '{}' resolves to '{}', outside its override directory — replace the symlink with a regular file or remove the override",
        path.display(),
        resolved.display()
    )]
    OverrideOutsideLevel {
        /// The override `SKILL.md` as found.
        path: PathBuf,
        /// Where it resolves.
        resolved: PathBuf,
    },

    /// User override skill file cannot be read.
    #[error("cannot read user override skill file at '{}' — check file permissions", path.display())]
    UserOverrideRead {
        /// The path that could not be read.
        path: PathBuf,
        /// The underlying I/O error.
        source: std::io::Error,
    },
}

/// Looks up the embedded default for a skill by name.
///
/// Returns `Some(content)` — the registered package's `SKILL.md` — if a
/// bundled package exists with that name, or `None` otherwise. New embedded
/// skills are added by registering a package in [`bundled_packages`].
fn embedded_default(skill_name: &str) -> Option<&'static str> {
    bundled_package(skill_name).map(|p| p.skill_md.content)
}

/// The canonical name of the orchestrator skill.
pub const ORCHESTRATOR_SKILL: &str = "orchestrator";

/// The legacy name of the orchestrator skill, kept as an alias so scripts,
/// MCP calls and override directories written for it keep working.
pub const SUPERVISOR_SKILL_ALIAS: &str = "supervisor";

/// The names under which `skill_name` is looked up, in precedence order.
///
/// `orchestrator` and its alias `supervisor` share one candidate list, so an
/// override directory at either name applies to both and an `orchestrator`
/// directory wins over a `supervisor` one. Every other skill is looked up
/// under its own name only.
fn skill_name_candidates(skill_name: &str) -> Vec<&str> {
    if skill_name == ORCHESTRATOR_SKILL || skill_name == SUPERVISOR_SKILL_ALIAS {
        vec![ORCHESTRATOR_SKILL, SUPERVISOR_SKILL_ALIAS]
    } else {
        vec![skill_name]
    }
}

/// The name of the bundled skill no level may override (D9): it carries the
/// consent rules for writing an agent CLI's permission settings.
pub const CLI_SETUP_SKILL: &str = "cli-setup";

/// Bundled skills that always resolve from the embedded copy: no override
/// directory for them is read or validated at any level.
const NON_OVERRIDABLE_SKILLS: &[&str] = &[CLI_SETUP_SKILL];

/// Whether `skill_name` names a bundled skill no override can replace.
#[must_use]
pub fn is_overridable(skill_name: &str) -> bool {
    !NON_OVERRIDABLE_SKILLS.contains(&skill_name)
}

/// The search roots [`resolve_from`] reads, as plain values.
///
/// Production code never builds one: [`resolve`] derives it from the
/// repository's main working tree and [`crate::dirs::config_dir`]. Tests build
/// it over temporary directories.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillRoots {
    /// The repository's main working tree; its `.agents/skills/` is the
    /// repository level. `None` skips that level.
    pub repo_root: Option<PathBuf>,
    /// The user configuration directory; its `git-paw/agent-skills/` is the
    /// user level. `None` skips that level.
    pub user_config_dir: Option<PathBuf>,
}

impl SkillRoots {
    /// The repository-level override directory, `<repo>/.agents/skills/`.
    #[must_use]
    pub fn repo_skills_dir(&self) -> Option<PathBuf> {
        self.repo_root
            .as_ref()
            .map(|r| r.join(".agents").join("skills"))
    }

    /// The user-level override directory, `<config>/git-paw/agent-skills/`.
    #[must_use]
    pub fn user_skills_dir(&self) -> Option<PathBuf> {
        self.user_config_dir
            .as_ref()
            .map(|c| c.join("git-paw").join("agent-skills"))
    }
}

/// Resolves a skill template by name for the repository containing
/// `repo_root`.
///
/// Searches, first match wins:
///
/// 1. the repository override `<main>/.agents/skills/<name>/SKILL.md`, where
///    `<main>` is the main working tree of the repository containing
///    `repo_root` (skipped when there is none, e.g. a bare repository);
/// 2. the user override `<config_dir>/git-paw/agent-skills/<name>/SKILL.md`,
///    with `<config_dir>` from [`crate::dirs::config_dir`];
/// 3. the embedded default.
///
/// No other location is read: not the current directory, not a directory
/// above the repository, not a linked worktree's `.agents/skills/`, not the
/// installed `.git-paw/skills/`. `supervisor` is an alias of `orchestrator`,
/// and [`CLI_SETUP_SKILL`] always resolves embedded. See [`resolve_from`] for
/// the failure semantics.
///
/// # Errors
///
/// Returns [`SkillError::UnknownSkill`] when no level has the skill, and the
/// [`resolve_from`] error for an override that exists but cannot be loaded.
pub fn resolve(skill_name: &str, repo_root: &Path) -> Result<SkillTemplate, SkillError> {
    resolve_from(skill_name, &production_roots(repo_root))
}

/// The real search roots for `repo_root`: its main working tree and the
/// user configuration directory.
fn production_roots(repo_root: &Path) -> SkillRoots {
    roots_for(repo_root, crate::dirs::config_dir())
}

/// The search roots for `repo_root` (normalized to its main working tree)
/// with `user_config_dir` as the user level.
fn roots_for(repo_root: &Path, user_config_dir: Option<PathBuf>) -> SkillRoots {
    SkillRoots {
        repo_root: crate::git::main_worktree_root(repo_root),
        user_config_dir,
    }
}

/// Resolves a skill template by name from explicit search roots: the
/// repository level, then the user level, then the embedded default.
///
/// Reads only the two roots it is given — no environment, no current
/// directory, no git. Production code calls [`resolve`] instead; only this
/// module and tests call this directly.
///
/// An override exists at a level when `<level>/<name>/SKILL.md` exists. One
/// that exists but cannot be loaded fails resolution there and never falls
/// through: [`SkillError::DirectoryReadError`] for the repository level,
/// [`SkillError::UserOverrideRead`] for the user level,
/// [`SkillError::ValidationError`] for invalid frontmatter at either.
///
/// # Errors
///
/// As above, plus [`SkillError::UnknownSkill`] when no level has the skill.
pub fn resolve_from(skill_name: &str, roots: &SkillRoots) -> Result<SkillTemplate, SkillError> {
    if skill_name == SUPERVISOR_SKILL_ALIAS {
        crate::deprecation::warn(&crate::deprecation::SUPERVISOR_SKILL_NAME, None);
    }
    if is_overridable(skill_name) && is_safe_skill_name(skill_name) {
        let levels = [
            (
                roots.repo_skills_dir(),
                roots.repo_root.as_deref(),
                Source::AgentsStandard,
            ),
            (roots.user_skills_dir(), None, Source::User),
        ];
        for (dir, boundary, source) in levels {
            if let Some(dir) = dir
                && let Some(skill) = try_load_override(skill_name, &dir, boundary, source)?
            {
                if let Some(origin) = legacy_override_origin(&skill) {
                    crate::deprecation::warn(
                        &crate::deprecation::SUPERVISOR_SKILL_OVERRIDE,
                        Some(&origin.display().to_string()),
                    );
                }
                return Ok(skill);
            }
        }
    }
    embedded_template(skill_name)
}

/// The override file of `skill`, when it was loaded from the deprecated
/// `supervisor` override directory of the orchestrator skill.
fn legacy_override_origin(skill: &SkillTemplate) -> Option<&Path> {
    let origin = skill.origin_path.as_deref()?;
    let dir = origin.parent()?.file_name()?;
    (dir == SUPERVISOR_SKILL_ALIAS).then_some(origin)
}

/// The override `SKILL.md` [`resolve`] would load for `skill_name` in the
/// repository containing `repo_root`, or `None` when it would use the
/// embedded default. Includes an override that exists but fails to load, so
/// a diagnostic can name it.
#[must_use]
pub fn override_path(skill_name: &str, repo_root: &Path) -> Option<PathBuf> {
    override_path_from(skill_name, &production_roots(repo_root))
}

/// [`override_path`] over explicit roots.
fn override_path_from(skill_name: &str, roots: &SkillRoots) -> Option<PathBuf> {
    if !is_overridable(skill_name) || !is_safe_skill_name(skill_name) {
        return None;
    }
    [roots.repo_skills_dir(), roots.user_skills_dir()]
        .into_iter()
        .flatten()
        .flat_map(|dir| {
            skill_name_candidates(skill_name)
                .into_iter()
                .map(move |c| dir.join(c).join("SKILL.md"))
        })
        .find(|path| path.try_exists().unwrap_or(true))
}

/// Override directories that exist for a non-overridable skill
/// ([`CLI_SETUP_SKILL`]) at either level of the repository containing
/// `repo_root`. [`resolve`] ignores them; a diagnostic reports them.
#[must_use]
pub fn ignored_override_dirs(repo_root: &Path) -> Vec<PathBuf> {
    ignored_override_dirs_from(&production_roots(repo_root))
}

/// [`ignored_override_dirs`] over explicit roots.
fn ignored_override_dirs_from(roots: &SkillRoots) -> Vec<PathBuf> {
    [roots.repo_skills_dir(), roots.user_skills_dir()]
        .into_iter()
        .flatten()
        .flat_map(|dir| NON_OVERRIDABLE_SKILLS.iter().map(move |n| dir.join(n)))
        .filter(|dir| dir.is_dir())
        .collect()
}

/// Whether `skill_name` can be joined onto an override directory without
/// leaving it: non-empty, no path separator, not `.`/`..`-prefixed.
fn is_safe_skill_name(skill_name: &str) -> bool {
    !skill_name.is_empty() && !skill_name.starts_with('.') && !skill_name.contains(['/', '\\'])
}

/// Loads the override for `skill_name` from one level's skills directory,
/// trying every alias candidate in precedence order.
///
/// `boundary` (the repository root, for the repository level) is a directory
/// the level directory itself must resolve inside.
fn try_load_override(
    skill_name: &str,
    level_dir: &Path,
    boundary: Option<&Path>,
    source: Source,
) -> Result<Option<SkillTemplate>, SkillError> {
    let canonical = skill_name_candidates(skill_name)[0];
    for candidate in skill_name_candidates(skill_name) {
        let skill_dir = level_dir.join(candidate);
        match skill_dir.join("SKILL.md").try_exists() {
            Ok(true) => {
                confine_override(&skill_dir, level_dir, boundary, source)?;
                return load_skill_from_directory(&skill_dir, canonical, source);
            }
            Ok(false) => {}
            Err(e) => return Err(override_read_error(&skill_dir, source, e)),
        }
    }
    Ok(None)
}

/// Refuses an override whose `SKILL.md` resolves, through a symlink, outside
/// its level directory — or, at the repository level, whose level directory
/// resolves outside the repository — so a committed symlink cannot pull an
/// arbitrary file (a credentials file, say) into agent instructions.
fn confine_override(
    skill_dir: &Path,
    level_dir: &Path,
    boundary: Option<&Path>,
    source: Source,
) -> Result<(), SkillError> {
    let skill_md = skill_dir.join("SKILL.md");
    let canon = |p: &Path| {
        p.canonicalize()
            .map_err(|e| override_read_error(skill_dir, source, e))
    };
    let resolved = canon(&skill_md)?;
    let level = canon(level_dir)?;
    let inside_level = resolved.starts_with(&level);
    let level_inside_boundary = match boundary {
        Some(root) => level.starts_with(canon(root)?),
        None => true,
    };
    if inside_level && level_inside_boundary {
        Ok(())
    } else {
        Err(SkillError::OverrideOutsideLevel {
            path: skill_md,
            resolved,
        })
    }
}

/// The embedded default for `skill_name` (alias-resolved).
fn embedded_template(skill_name: &str) -> Result<SkillTemplate, SkillError> {
    let skill_name = skill_name_candidates(skill_name)[0];
    let Some(content) = embedded_default(skill_name) else {
        return Err(SkillError::UnknownSkill {
            name: skill_name.to_string(),
        });
    };
    let (metadata, content_without_frontmatter) = parse_standardized_metadata(content)?;
    Ok(SkillTemplate {
        name: skill_name.to_string(),
        content: content_without_frontmatter,
        source: Source::Embedded,
        format: SkillFormat::Standardized,
        metadata,
        resource_paths: None,
        origin_path: None,
    })
}

/// The error for an override at `skill_dir` that exists but cannot be read:
/// [`SkillError::UserOverrideRead`] (naming its `SKILL.md`) at the user level,
/// [`SkillError::DirectoryReadError`] at the repository level.
fn override_read_error(skill_dir: &Path, source: Source, err: std::io::Error) -> SkillError {
    match source {
        Source::User => SkillError::UserOverrideRead {
            path: skill_dir.join("SKILL.md"),
            source: err,
        },
        _ => SkillError::DirectoryReadError {
            path: skill_dir.to_path_buf(),
            source: err,
        },
    }
}

/// Common loading logic for both locations
fn load_skill_from_directory(
    skill_dir: &Path,
    skill_name: &str,
    source: Source,
) -> Result<Option<SkillTemplate>, SkillError> {
    let skill_md_path = skill_dir.join("SKILL.md");

    let content = match std::fs::read_to_string(&skill_md_path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source_err) => return Err(override_read_error(skill_dir, source, source_err)),
    };

    // Parse metadata from frontmatter if present
    let (metadata, content_without_frontmatter) = parse_standardized_metadata(&content)?;

    // Collect resource paths
    let mut resource_paths = Vec::new();
    for subdir in ["scripts", "references", "assets"] {
        let subdir_path = skill_dir.join(subdir);
        if subdir_path.exists() && subdir_path.is_dir() {
            resource_paths.push(subdir_path);
        }
    }

    Ok(Some(SkillTemplate {
        name: skill_name.to_string(),
        content: content_without_frontmatter,
        source,
        format: SkillFormat::Standardized,
        metadata,
        resource_paths: if resource_paths.is_empty() {
            None
        } else {
            Some(resource_paths)
        },
        origin_path: Some(skill_md_path),
    }))
}

/// Parses standardized skill metadata from YAML frontmatter.
///
/// Extracts YAML frontmatter (between --- lines) and parses it into `StandardizedSkillMetadata`.
fn parse_standardized_metadata(
    content: &str,
) -> Result<(Option<StandardizedSkillMetadata>, String), SkillError> {
    // Check if content starts with YAML frontmatter
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() < 2 || !lines[0].trim().starts_with("---") {
        // No frontmatter, return None for metadata and original content
        return Ok((None, content.to_string()));
    }

    // Find the end of frontmatter
    let mut frontmatter_end = None;
    for (i, line) in lines.iter().enumerate().skip(1) {
        if line.trim().starts_with("---") {
            frontmatter_end = Some(i);
            break;
        }
    }

    let Some(frontmatter_end) = frontmatter_end else {
        return Ok((None, content.to_string())); // No closing ---, treat as no frontmatter
    };

    // Extract frontmatter YAML
    let frontmatter_lines = &lines[1..frontmatter_end];
    let frontmatter_yaml = frontmatter_lines.join("\n");

    // Parse the frontmatter's supported subset (see `skill_frontmatter`)
    let parsed = crate::skill_frontmatter::parse(&frontmatter_yaml).map_err(|e| {
        SkillError::ValidationError {
            name: e.partial_name.unwrap_or_else(|| "unknown".to_string()),
            reason: format!(
                "unsupported YAML construct in '{}' field: {}",
                e.field, e.detail
            ),
        }
    })?;

    // Validate required fields
    let name = parsed.name.unwrap_or_default();
    if name.is_empty() {
        return Err(SkillError::ValidationError {
            name: "unknown".to_string(),
            reason: "missing required 'name' field in frontmatter".to_string(),
        });
    }

    let description = parsed.description.unwrap_or_default();
    if description.is_empty() {
        return Err(SkillError::ValidationError {
            name: name.clone(),
            reason: "missing required 'description' field in frontmatter".to_string(),
        });
    }

    let metadata = StandardizedSkillMetadata {
        name,
        description,
        license: parsed.license,
        compatibility: parsed.compatibility,
        metadata: parsed.metadata,
    };

    // Extract content after frontmatter
    let content_without_frontmatter = lines[frontmatter_end + 1..].join("\n");

    Ok((Some(metadata), content_without_frontmatter))
}

/// The broker agent id for `branch` ([`crate::domain::BranchName::agent_id`]),
/// so skill template rendering uses the exact same slug algorithm as the broker.
fn slugify_branch(branch: &str) -> String {
    crate::domain::BranchName::new(branch)
        .agent_id()
        .into_string()
}

/// Returns whether the CLI *identity* `cli` speaks MCP: one of the two
/// conditions for the MCP form of the boot block, the other being that the
/// worker's launch attaches git-paw's MCP server ([`BootForm::for_launch`]).
///
/// Delegates to the CLI's resolved record
/// ([`crate::agent_cli::CliProfile::mcp_capable`]), keyed on the leading
/// whitespace-delimited token of `cli`:
///
/// 1. An explicit `mcp = true` / `mcp = false` on the matching
///    `[clis.<id>]` entry wins outright — including over the family default,
///    so a built-in MCP CLI can be opted out.
/// 2. Otherwise the default of the CLI's provider family: the `claude`,
///    `codex`, `cursor-agent` and `agy` families are MCP-capable, and a known
///    CLI resolves its own family.
/// 3. Otherwise not MCP-capable, so the helper-script form is used (a boot
///    block naming tools a CLI cannot call would strand the agent at t=0).
///
/// The lookup uses the identity, never the resolved launch command:
/// `[clis.claude-oss] command = "claude"` may read a config dir without
/// git-paw's MCP server registered, so it gets the MCP form only by opting
/// in — with `mcp = true` or by declaring `family = "claude"`.
#[must_use]
pub fn cli_speaks_mcp<S: BuildHasher>(cli: &str, clis: &HashMap<String, CustomCli, S>) -> bool {
    crate::agent_cli::CliProfile::resolve(cli, clis).mcp_capable()
}

/// Builds the standardized boot instruction block for agent initialization.
///
/// The boot block contains instructions for four essential runtime events:
/// 1. REGISTER - Initial status publication
/// 2. DONE - Task completion reporting
/// 3. BLOCKED - Dependency waiting notification
/// 4. QUESTION - Uncertainty escalation with explicit wait instruction
///
/// # Arguments
///
/// * `branch_id` - The branch name (will be slugified)
/// * `broker_url` - The fully-qualified broker URL. Retained for signature
///   stability and any future broker-URL placeholder; the boot block no
///   longer inlines the URL — each event calls the coordination package's `broker.sh`
///   (the `agent-broker-helper` capability), which discovers the URL itself.
/// * `cli` - The agent's resolved CLI profile. Its family
///   ([`CliProfile::family`]) picks the boot fragment rendered into
///   `{{CLI_BOOT_NOTES}}` (see [`select_fragment`]).
/// * `mcp_attached` - Whether the worker's launch attaches git-paw's MCP
///   server to `cli`. With an MCP-capable `cli` it renders the four events as
///   MCP publish tool invocations ([`BootForm::for_launch`]); otherwise the
///   `broker.sh` helper form.
///
/// # Returns
///
/// A string containing the complete boot instruction block with the
/// `{{BRANCH_ID}}` placeholder pre-expanded so each invocation carries the
/// agent's literal id.
#[must_use]
pub fn build_boot_block(
    branch_id: &str,
    broker_url: &str,
    cli: &CliProfile,
    mcp_attached: bool,
) -> String {
    boot_block_for_id(&slugify_branch(branch_id), broker_url, cli, mcp_attached)
}

/// Boot-block renderer taking an already-resolved `agent_id`.
fn boot_block_for_id(
    agent_id: &str,
    broker_url: &str,
    cli: &CliProfile,
    mcp_attached: bool,
) -> String {
    let template = match BootForm::for_launch(cli, mcp_attached) {
        BootForm::Mcp => coordination_asset("assets/boot-block-mcp.md"),
        BootForm::Helper => coordination_asset("assets/boot-block.md"),
    };
    render_boot_template(template, agent_id, broker_url, cli)
}

/// Substitutes a boot-block `template` for one agent: helper paths, the
/// `cli` family's boot fragment, `{{BRANCH_ID}}` and `{{GIT_PAW_BROKER_URL}}`.
fn render_boot_template(
    template: &str,
    agent_id: &str,
    broker_url: &str,
    cli: &CliProfile,
) -> String {
    substitute_cli_fragments(
        &substitute_helper_paths(template),
        cli.family(),
        "coordination",
    )
    .replace("{{BRANCH_ID}}", agent_id)
    .replace("{{GIT_PAW_BROKER_URL}}", broker_url)
}

/// Marker opening the drive-loop directive region inside the bundled
/// supervisor skill template.
pub(crate) const DRIVE_LOOP_REGION_BEGIN: &str = "<!-- drive-loop-directive:begin -->";
/// Marker closing the drive-loop directive region inside the bundled
/// supervisor skill template.
pub(crate) const DRIVE_LOOP_REGION_END: &str = "<!-- drive-loop-directive:end -->";

/// Resolves the drive-loop directive region ([`DRIVE_LOOP_REGION_BEGIN`] /
/// [`DRIVE_LOOP_REGION_END`]) already present in the supervisor skill's own
/// content when `unattended` is true — an in-process drive loop escalates
/// every live permission prompt and approves none, so the region tells the
/// supervisor to drain the loop's escalations first and to relay each prompt
/// to the human rather than answering it (see `boot-block` /
/// *Drive-loop coordination in the supervisor boot context*), and that the
/// loop hands judgment calls to this pane actively rather than parking them
/// in an inbox (see `supervisor-autonomous-orchestrator`). When `unattended`
/// is `false` the region is stripped; the attended supervisor finds prompts
/// through its own sweep and relays them the same way, stated unconditionally
/// elsewhere in the skill.
#[must_use]
pub fn with_drive_loop_directive(supervisor_md: &str, unattended: bool) -> String {
    render_opsx_regions(
        supervisor_md,
        unattended,
        DRIVE_LOOP_REGION_BEGIN,
        DRIVE_LOOP_REGION_END,
    )
}

/// Borrowed view of the seven gate-command templates substituted by
/// [`render`] into the supervisor skill.
///
/// Each field maps to a `{{...}}` placeholder in the skill template (see
/// [`render`] for the full list). `None` renders as the literal
/// `(not configured)` so the rendered prose stays readable and the
/// supervisor agent can machine-check the value to decide whether to skip
/// the tooling invocation for that gate.
///
/// `{{CHANGE_ID}}` is NOT a field here: it is a per-invocation placeholder
/// substituted by the supervisor agent at verification time (using the
/// change being audited), not by `render` at session boot.
///
/// Use [`SupervisorConfig::gate_commands`](crate::config::SupervisorConfig::gate_commands)
/// to build one from a config.
#[derive(Debug, Clone, Copy, Default)]
pub struct GateCommands<'a> {
    /// Renders into `{{TEST_COMMAND}}`. Gate 1 test runner.
    pub test_command: Option<&'a str>,
    /// Renders into `{{LINT_COMMAND}}`. Gate 1 lint sub-step.
    pub lint_command: Option<&'a str>,
    /// Renders into `{{BUILD_COMMAND}}`. Gate 1 build sub-step.
    pub build_command: Option<&'a str>,
    /// Renders into `{{DOC_BUILD_COMMAND}}`. Gate 4 doc builder.
    pub doc_build_command: Option<&'a str>,
    /// Renders into `{{SPEC_VALIDATE_COMMAND}}`. Gate 3 spec validator.
    /// MAY contain a `{{CHANGE_ID}}` substring that the supervisor agent
    /// expands at verification time — `render` does NOT substitute it.
    pub spec_validate_command: Option<&'a str>,
    /// Renders into `{{FMT_CHECK_COMMAND}}`. Gate 1 format check.
    pub fmt_check_command: Option<&'a str>,
    /// Renders into `{{SECURITY_AUDIT_COMMAND}}`. Gate 5 security tooling.
    pub security_audit_command: Option<&'a str>,
    /// Renders into `{{DOC_TOOL_COMMAND}}`. Gate 4 API-doc generator,
    /// distinct from [`Self::doc_build_command`] which builds the human
    /// doc site. `None` renders as an empty string so the surrounding
    /// prose can read naturally without a stray `(not configured)` token
    /// — the supervisor template is authored to handle the empty case.
    pub doc_tool_command: Option<&'a str>,
}

/// Renders a skill template for a specific worktree.
///
/// Substitutes the following placeholders at render time:
///
/// - `{{BRANCH_ID}}` — the slugified branch name (`feat/foo` → `feat-foo`)
/// - `{{PROJECT_NAME}}` — the project name sanitised to a tmux-safe slug via
///   [`crate::domain::project_slug`] (e.g. `"git-paw"`). Templates use it as
///   the `paw-{{PROJECT_NAME}}` tmux session name, so it must match the
///   session name git-paw actually created rather than the raw directory name
/// - `{{GIT_PAW_BROKER_URL}}` — the fully-qualified broker URL, pre-expanded
///   here so the agent's curl commands contain a literal URL and no shell
///   expansion is needed at execution time. Pre-expanding at render time is
///   important: some CLI tools gate shell-variable expansion behind extra
///   permission prompts, which breaks the "don't ask again for `curl:*`"
///   allowlist flow.
/// - `{{TEST_COMMAND}}` — the supervisor's configured `test_command` (e.g.
///   `"just check"`). When `test_command` is `None`, the placeholder
///   substitutes to the literal `"(not configured)"` so the rendered prose
///   stays readable.
/// - `{{LINT_COMMAND}}`, `{{BUILD_COMMAND}}`, `{{DOC_BUILD_COMMAND}}`,
///   `{{SPEC_VALIDATE_COMMAND}}`, `{{FMT_CHECK_COMMAND}}`,
///   `{{SECURITY_AUDIT_COMMAND}}` — the five additional gate commands
///   from `[supervisor]` config. `None` renders as `(not configured)`,
///   identical to `{{TEST_COMMAND}}` behaviour.
///
/// `{{CHANGE_ID}}` is **not** substituted here. The spec-validate command
/// typically embeds `{{CHANGE_ID}}` as a per-invocation placeholder that
/// the supervisor agent expands at verification time using the change name
/// being audited. Substituting it at render time would freeze the rendered
/// skill to a single change, which is wrong — the supervisor verifies
/// many changes over a session lifetime.
///
/// ## Language-agnostic supervisor placeholders
///
/// Three additional placeholders make the bundled supervisor skill render
/// correctly across language stacks without forking the template per
/// language family:
///
/// - `{{DOC_TOOL_COMMAND}}` — substitutes
///   `[supervisor].doc_tool_command` from config. Renders as the empty
///   string when unset (the template prose is authored to read
///   naturally without it; this avoids a stray `(not configured)` in
///   places where empty reads fine).
/// - `{{SPEC_PATH_DOCTRINE}}` — substitutes a per-backend path doctrine
///   paragraph derived from the `backends` slice. Sessions resolving no
///   backend render a sentinel sentence; multi-backend sessions render
///   a paragraph listing each present backend's path conventions. See
///   [`render_spec_path_doctrine`].
///
/// The `backends` parameter is the session's resolved spec backends
/// (typically derived from `SpecEntry.backend` across the session's
/// `scan_specs(...)` result). For non-supervisor renders or sessions
/// without resolved specs, pass `&[]` and the doctrine placeholder
/// renders its sentinel.
///
/// Any remaining `{{...}}` placeholder after substitution is logged as a
/// warning to stderr but does not cause `render` to fail. The
/// `{{CHANGE_ID}}` form is whitelisted from this warning since the spec
/// expects it to survive intact (see the `agent-skills` spec delta).
///
/// ## Per-CLI fragments
///
/// - `{{CLI_NOTES}}` / `{{CLI_BOOT_NOTES}}` — the skill / boot fragment the
///   template's package registers for the agent's CLI `family` (see
///   [`select_fragment`]), falling back to the package's `generic` fragment.
///   A render with no agent CLI (the repository root, MCP `get_skill`) passes
///   [`CliFamily::Generic`].
///
/// For standardized skills, additional metadata placeholders may be available:
/// - `{{SKILL_NAME}}` — the skill name from metadata
/// - `{{SKILL_DESCRIPTION}}` — the skill description from metadata
pub fn render(
    template: &SkillTemplate,
    branch: &str,
    broker_url: &str,
    project: &str,
    gates: &GateCommands<'_>,
    backends: &[crate::specs::SpecBackendKind],
    family: CliFamily,
) -> String {
    render_for_agent_id(
        template,
        &slugify_branch(branch),
        broker_url,
        project,
        gates,
        backends,
        family,
    )
}

/// The placeholder prefix a package uses to include one of the orchestrator
/// package's gate references: `{{GATE_REFERENCE:<gate>}}` renders as the
/// unrendered `references/gates/<gate>.md` of the orchestrator package, so
/// the auditor role skills carry no copy of any gate procedure.
pub const GATE_REFERENCE_PLACEHOLDER: &str = "{{GATE_REFERENCE:";

/// `text` with every `{{GATE_REFERENCE:<gate>}}` inclusion replaced by the
/// orchestrator package's `references/gates/<gate>.md` (before any other
/// placeholder is substituted, so the included procedure renders with the
/// same gate commands). An inclusion naming no reference is left as is.
#[must_use]
pub fn resolve_gate_references(text: &str) -> String {
    if !text.contains(GATE_REFERENCE_PLACEHOLDER) {
        return text.to_string();
    }
    let mut out = text.to_string();
    if let Some(orchestrator) = bundled_package(ORCHESTRATOR_SKILL) {
        for reference in orchestrator.references {
            let Some(gate) = reference
                .path
                .strip_prefix("references/gates/")
                .and_then(|p| p.strip_suffix(".md"))
            else {
                continue;
            };
            let placeholder = format!("{GATE_REFERENCE_PLACEHOLDER}{gate}}}}}");
            out = out.replace(&placeholder, reference.content.trim_end());
        }
    }
    out
}

/// Renders a skill for the orchestrator, whose identity is the reserved id
/// `supervisor` rather than a branch — the orchestrator context written to
/// the repo-root sidecar.
///
/// Separate from [`render`] on purpose: the passthrough must not be reachable
/// from a coding-agent path, where a branch literally named `supervisor`
/// would otherwise render a skill telling that agent it *is* the
/// orchestrator, able to issue the verdicts that authorise merges.
#[must_use]
pub fn render_for_supervisor(
    template: &SkillTemplate,
    broker_url: &str,
    project: &str,
    gates: &GateCommands<'_>,
    backends: &[crate::specs::SpecBackendKind],
) -> String {
    render_for_agent_id(
        template,
        crate::surface::ROOT_AGENT_ID,
        broker_url,
        project,
        gates,
        backends,
        CliFamily::Generic,
    )
}

/// Shared skill renderer taking an already-resolved `agent_id`.
fn render_for_agent_id(
    template: &SkillTemplate,
    branch_id: &str,
    broker_url: &str,
    project: &str,
    gates: &GateCommands<'_>,
    backends: &[crate::specs::SpecBackendKind],
    family: CliFamily,
) -> String {
    const NOT_CONFIGURED: &str = "(not configured)";
    let branch_id = branch_id.to_string();

    // Start with basic substitutions. Gate-command placeholders use the
    // literal `(not configured)` when the source value is `None` so the
    // rendered prose remains readable AND the supervisor agent can branch
    // on it to skip the tooling invocation.
    //
    // `{{DOC_TOOL_COMMAND}}` is the exception: it renders as an empty
    // string when unset because the supervisor template is authored so
    // the surrounding prose reads naturally without the value (per D5).
    let spec_doctrine = render_spec_path_doctrine(backends);
    let mut output = resolve_gate_references(&template.content)
        .replace("{{BRANCH_ID}}", &branch_id)
        .replace("{{PROJECT_NAME}}", &crate::domain::project_slug(project))
        .replace("{{GIT_PAW_BROKER_URL}}", broker_url)
        .replace(
            "{{TEST_COMMAND}}",
            gates.test_command.unwrap_or(NOT_CONFIGURED),
        )
        .replace(
            "{{LINT_COMMAND}}",
            gates.lint_command.unwrap_or(NOT_CONFIGURED),
        )
        .replace(
            "{{BUILD_COMMAND}}",
            gates.build_command.unwrap_or(NOT_CONFIGURED),
        )
        .replace(
            "{{DOC_BUILD_COMMAND}}",
            gates.doc_build_command.unwrap_or(NOT_CONFIGURED),
        )
        .replace(
            "{{SPEC_VALIDATE_COMMAND}}",
            gates.spec_validate_command.unwrap_or(NOT_CONFIGURED),
        )
        .replace(
            "{{FMT_CHECK_COMMAND}}",
            gates.fmt_check_command.unwrap_or(NOT_CONFIGURED),
        )
        .replace(
            "{{SECURITY_AUDIT_COMMAND}}",
            gates.security_audit_command.unwrap_or(NOT_CONFIGURED),
        )
        .replace("{{DOC_TOOL_COMMAND}}", gates.doc_tool_command.unwrap_or(""))
        .replace("{{SPEC_PATH_DOCTRINE}}", &spec_doctrine);
    output = substitute_helper_paths(&output);
    output = substitute_cli_fragments(&output, family, &template.name);

    // `{{CHANGE_ID}}` is intentionally NOT substituted: it is a
    // per-invocation placeholder owned by the supervisor agent at
    // verification time. It survives render verbatim and is expanded
    // when the supervisor runs spec-validate against a specific change.

    // Add metadata substitutions for standardized skills
    if let Some(metadata) = &template.metadata {
        output = output
            .replace("{{SKILL_NAME}}", &metadata.name)
            .replace("{{SKILL_DESCRIPTION}}", &metadata.description);
    }

    // Resolve the opsx role-gating regions. The forbidden-command sections are
    // scoped to the OpenSpec engine: kept when an OpenSpec backend is resolved
    // for the session, stripped entirely otherwise (speckit/markdown/none). The
    // region markers themselves are always removed. See the `opsx-role-gating`
    // spec, "Role-gating is scoped to the OpenSpec spec engine".
    let opsx_active = backends.iter().any(|b| b.backend().uses_opsx_workflow());
    output = render_opsx_regions(&output, opsx_active, OPSX_REGION_BEGIN, OPSX_REGION_END);

    // Warn about any remaining {{...}} placeholders that were not consumed,
    // except `{{CHANGE_ID}}` which is whitelisted (see comment above).
    let mut start = 0;
    while let Some(open) = output[start..].find("{{") {
        let abs_open = start + open;
        if let Some(close) = output[abs_open..].find("}}") {
            let placeholder = &output[abs_open..abs_open + close + 2];
            if placeholder != "{{CHANGE_ID}}" {
                eprintln!(
                    "warning: unsubstituted placeholder {placeholder} in skill '{}'",
                    template.name
                );
            }
            start = abs_open + close + 2;
        } else {
            break;
        }
    }

    output
}

/// Renders the skill text of the selected worktree `packages` into the single
/// managed skill section written to an agent's `AGENTS.md`: each package's
/// body ([`render_package_body`]) in selection order, joined with a blank
/// line so each keeps its own heading structure. `None` when no package is
/// selected (broker disabled and `docs_base_url` unset), so the agent gets no
/// managed skill section.
#[must_use]
pub fn render_worktree_skills(
    packages: &[ResolvedPackage],
    inputs: &RenderInputs<'_>,
) -> Option<String> {
    let bodies: Vec<String> = packages
        .iter()
        .map(|resolved| render_package_body(resolved, inputs))
        .collect();
    (!bodies.is_empty()).then(|| bodies.join("\n\n"))
}

/// Marker opening an opsx role-gating region in a bundled skill template.
pub(crate) const OPSX_REGION_BEGIN: &str = "<!-- opsx-role-gating:begin -->";
/// Marker closing an opsx role-gating region in a bundled skill template.
pub(crate) const OPSX_REGION_END: &str = "<!-- opsx-role-gating:end -->";

/// Resolves a marker-delimited region in a bundled skill template, keeping or
/// stripping its body depending on `keep`. Callers pass the marker pair for
/// the region they mean to resolve — [`OPSX_REGION_BEGIN`]/[`OPSX_REGION_END`]
/// for the opsx role-gating regions, [`DRIVE_LOOP_REGION_BEGIN`]/
/// [`DRIVE_LOOP_REGION_END`] for the supervisor's drive-loop directive — so a
/// single mechanism serves every gated region without a new one per marker
/// pair (D3).
///
/// The marker lines are always dropped. When `keep` is `true` the region body
/// is retained; when `false` the body is stripped along with the markers.
/// Operates line-wise so a region that is left unclosed degrades gracefully
/// (the trailing lines are simply kept or dropped per the current region
/// state at end-of-input).
#[must_use]
pub(crate) fn render_opsx_regions(input: &str, keep: bool, begin: &str, end: &str) -> String {
    let has_trailing_newline = input.ends_with('\n');
    let mut kept: Vec<&str> = Vec::new();
    let mut in_region = false;
    for line in input.split('\n') {
        let trimmed = line.trim();
        if trimmed == begin {
            in_region = true;
            continue;
        }
        if trimmed == end {
            in_region = false;
            continue;
        }
        if in_region && !keep {
            continue;
        }
        kept.push(line);
    }
    let mut out = kept.join("\n");
    if has_trailing_newline {
        out.push('\n');
    }
    out
}

/// Sentinel rendered for `{{SPEC_PATH_DOCTRINE}}` when no spec backend
/// has been resolved for the session. Authored as a complete sentence so
/// the rendered output is grammatical even when no backend is present.
pub(crate) const SPEC_DOCTRINE_NO_BACKEND_SENTINEL: &str = "(no spec backend resolved for this session — see your project's documentation for where specs live.)";

/// Renders the `{{SPEC_PATH_DOCTRINE}}` paragraph for the supervisor
/// skill based on the resolved session backends.
///
/// Each backend contributes a one-sentence path doctrine describing
/// where its specs live and the per-backend workflow. When `backends`
/// is empty the sentinel
/// [`SPEC_DOCTRINE_NO_BACKEND_SENTINEL`] is returned. When more than
/// one backend is present, every distinct backend's sentence is joined
/// into a single paragraph prefixed by an introductory clause so the
/// supervisor agent knows the session spans multiple formats.
#[must_use]
pub fn render_spec_path_doctrine(backends: &[crate::specs::SpecBackendKind]) -> String {
    use crate::specs::SpecBackendKind;

    let mut seen: Vec<SpecBackendKind> = Vec::new();
    for b in backends {
        if !seen.contains(b) {
            seen.push(*b);
        }
    }

    if seen.is_empty() {
        return SPEC_DOCTRINE_NO_BACKEND_SENTINEL.to_string();
    }

    let per_backend = |kind: SpecBackendKind| kind.backend().path_doctrine();

    if seen.len() == 1 {
        per_backend(seen[0]).to_string()
    } else {
        let intro =
            "This session spans multiple spec backends — apply the matching doctrine per spec:";
        let sentences: Vec<String> = seen
            .into_iter()
            .map(|b| format!("- {}", per_backend(b)))
            .collect();
        format!("{intro}\n{}", sentences.join("\n"))
    }
}

/// Canonical doc names for the `[governance]` paths, in the order they
/// appear in the supervisor boot prompt: `adr`, `test_strategy`, `security`,
/// `dod`, `constitution`. The canonical name is what shows up before the
/// path in each bullet (`- adr: docs/adr/`).
const GOVERNANCE_CANONICAL_NAMES: [&str; 5] =
    ["adr", "test_strategy", "security", "dod", "constitution"];

/// Renders the supervisor boot-prompt's `## Governance documents` section
/// from the five governance path fields, in canonical order.
///
/// Returns an empty `String` when every path is `None`. When at least one
/// path is set, the result is a self-contained block:
///
/// ```text
/// ## Governance documents
///
/// The supervisor consults these documents during spec audit.
///
/// - adr: docs/adr/
/// - dod: docs/dod.md
/// ```
///
/// The bullet list is built from the configured paths only — fields whose
/// value is `None` are skipped entirely (no placeholder line). The section
/// does not include any "gates" sub-line or per-doc enforcement metadata;
/// the `governance-config` capability dropped per-doc gate flags so there
/// is nothing to convey here beyond the paths themselves.
///
/// The caller is responsible for the blank line separating the section
/// from preceding boot-prompt content. When this function returns the
/// empty string, the boot prompt remains byte-identical to its v0.4
/// shape.
pub fn governance_section_paths(
    adr: Option<&Path>,
    test_strategy: Option<&Path>,
    security: Option<&Path>,
    dod: Option<&Path>,
    constitution: Option<&Path>,
) -> String {
    let bullets: [Option<&Path>; 5] = [adr, test_strategy, security, dod, constitution];
    if bullets.iter().all(Option::is_none) {
        return String::new();
    }

    let mut out = String::with_capacity(192);
    out.push_str(GOVERNANCE_SECTION_HEADER);
    for (name, path) in GOVERNANCE_CANONICAL_NAMES.iter().zip(bullets.iter()) {
        if let Some(p) = path {
            use std::fmt::Write as _;
            // `writeln!` into a `String` never fails — formatting to a
            // growable buffer cannot run out of capacity. The `let _ =`
            // discards the `fmt::Result` without panicking.
            let _ = writeln!(out, "- {name}: {}", p.display());
        }
    }
    out
}

/// The bundled session-context template written to the repo-root sidecar
/// `.git-paw/AGENTS.local.md` by [`orchestrator_session_context`].
const ORCHESTRATOR_SESSION_CONTEXT: &str =
    include_str!("../assets/orchestrator-session-context.md");

/// Fallback `description` for an exported orchestrator skill whose resolved
/// template carries no frontmatter (an override written without one).
const ORCHESTRATOR_FALLBACK_DESCRIPTION: &str =
    "Orchestrate a git-paw session from your own agent session";

/// Renders the orchestrator skill as a standardized `SKILL.md`: a frontmatter
/// block carrying `name` and `description`, then the rendered body.
///
/// The rendering uses only session-independent inputs, so `git paw init` (no
/// session) and `git paw start` produce the same bytes for the same config
/// and binary: the `[supervisor]` gate commands, and `{{SPEC_PATH_DOCTRINE}}`
/// plus the OpenSpec-only regions from `backends` (the repository's
/// configured spec format, or none for the no-backend sentinel).
/// `{{CHANGE_ID}}` survives verbatim. The drive-loop directive region is
/// stripped: whether a drive loop runs is a session value, carried by the
/// session context ([`orchestrator_session_context`]) instead.
#[must_use]
pub fn render_standardized(
    template: &SkillTemplate,
    gates: &GateCommands<'_>,
    backends: &[crate::specs::SpecBackendKind],
) -> String {
    let body = render_standardized_body(template, gates, backends);
    let description = template
        .metadata
        .as_ref()
        .map_or(ORCHESTRATOR_FALLBACK_DESCRIPTION, |m| {
            m.description.as_str()
        });
    format!(
        "---\nname: {ORCHESTRATOR_SKILL}\ndescription: {description}\n---\n\n{}",
        body.trim_start_matches('\n')
    )
}

/// The body [`render_standardized`] puts under the frontmatter: `template`
/// rendered with session-independent inputs, drive-loop region stripped. The
/// orchestrator's references are rendered through it too.
fn render_standardized_body(
    template: &SkillTemplate,
    gates: &GateCommands<'_>,
    backends: &[crate::specs::SpecBackendKind],
) -> String {
    let body = render_for_agent_id(
        template,
        crate::surface::ROOT_AGENT_ID,
        "",
        "",
        gates,
        backends,
        CliFamily::Generic,
    );
    with_drive_loop_directive(&body, false)
}

/// Renders a resolved skill as a standardized `SKILL.md`: a frontmatter
/// block carrying its `name` and `description` (plus `license` and
/// `compatibility` when set), then its content unchanged. Used to export a
/// skill that needs no rendering, such as `cli-setup`.
#[must_use]
pub fn to_skill_md(template: &SkillTemplate) -> String {
    let mut out = String::from("---\n");
    let _ = writeln!(out, "name: {}", template.name);
    if let Some(m) = &template.metadata {
        let _ = writeln!(out, "description: {}", m.description);
        if let Some(license) = &m.license {
            let _ = writeln!(out, "license: {license}");
        }
        if let Some(compatibility) = &m.compatibility {
            let _ = writeln!(out, "compatibility: {compatibility}");
        }
    }
    out.push_str("---\n");
    out.push_str(&template.content);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Returns the body of the drive-loop directive region in `skill`, without
/// its markers, or `None` when the skill carries no such region.
fn drive_loop_directive_region(skill: &str) -> Option<String> {
    let start = skill.find(DRIVE_LOOP_REGION_BEGIN)? + DRIVE_LOOP_REGION_BEGIN.len();
    let end = start + skill[start..].find(DRIVE_LOOP_REGION_END)?;
    Some(skill[start..end].trim_matches('\n').to_string())
}

/// Assembles the orchestrator's session context — the repo-root sidecar
/// `.git-paw/AGENTS.local.md` — and the only place the running session's
/// values are written.
///
/// It names the session, the broker URL, the bundled helpers and the roster
/// file, and points at the exported skill
/// (`.git-paw/skills/orchestrator/SKILL.md`) for the procedure rather than
/// duplicating it. When `unattended`, the drive-loop directive region of the
/// resolved orchestrator `template` follows; then the `## Governance
/// documents` section when `[governance]` configures a path (see
/// [`supervisor_boot_context`]).
#[must_use]
pub fn orchestrator_session_context(
    template: &SkillTemplate,
    session_name: &SessionName,
    broker_url: &str,
    unattended: bool,
    governance: &crate::config::GovernanceConfig,
) -> String {
    let mut context = ORCHESTRATOR_SESSION_CONTEXT.to_string();
    // Add the directive before filling placeholders, or placeholders inside it
    // are left unfilled.
    if unattended && let Some(directive) = drive_loop_directive_region(&template.content) {
        if !context.ends_with('\n') {
            context.push('\n');
        }
        context.push('\n');
        context.push_str(&directive);
        context.push('\n');
    }
    let context = substitute_helper_paths(&context)
        .replace("{{SESSION_NAME}}", session_name.as_str())
        .replace("{{GIT_PAW_BROKER_URL}}", broker_url);
    supervisor_boot_context(&context, unattended, governance)
}

/// Validates a skill directory against the agentskills.io standardized
/// format, strictly.
///
/// Unlike the lenient loader behind [`resolve`] — which accepts a `SKILL.md`
/// with no frontmatter and loads it with no metadata — this requires the
/// frontmatter block, non-empty `name` and `description` fields, and `name`
/// equal to the directory's name. Each failure is a
/// [`SkillError::ValidationError`] naming the offending field. Used to check
/// the skills `git paw init` exports under `.git-paw/skills/`.
///
/// # Errors
///
/// Returns [`SkillError::DirectoryReadError`] when `<dir>/SKILL.md` cannot be
/// read, and [`SkillError::ValidationError`] when it does not conform.
pub fn validate_skill_dir(dir: &Path) -> Result<StandardizedSkillMetadata, SkillError> {
    let dir_name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let content = std::fs::read_to_string(dir.join("SKILL.md")).map_err(|source| {
        SkillError::DirectoryReadError {
            path: dir.to_path_buf(),
            source,
        }
    })?;
    let (metadata, _) = parse_standardized_metadata(&content)?;
    let Some(metadata) = metadata else {
        return Err(SkillError::ValidationError {
            name: dir_name,
            reason: "missing frontmatter block: required 'name' field not found".to_string(),
        });
    };
    if metadata.name != dir_name {
        return Err(SkillError::ValidationError {
            name: metadata.name.clone(),
            reason: format!(
                "frontmatter 'name' field '{}' does not match the directory name '{dir_name}'",
                metadata.name
            ),
        });
    }
    Ok(metadata)
}

/// Assembles the supervisor's boot context: the rendered supervisor skill
/// with the drive-loop directive resolved, followed by the
/// `## Governance documents` section when `[governance]` configures at
/// least one path.
///
/// This is the single assembly the supervisor launch uses to write the
/// supervisor's managed block in the repository-root `AGENTS.md`, so a
/// configured `[governance]` table reaches every launched supervisor
/// session rather than only a prompt assembled outside the launch path
/// (boot-block: *Governance section follows the supervisor skill content*).
///
/// The governance section is separated from the skill content by exactly
/// one blank line, and the skill body is newline-terminated first. When
/// no governance path is configured the result is byte-identical to
/// [`with_drive_loop_directive`]'s output.
///
/// A configured path whose value is the empty string is treated as unset:
/// the configuration chapter documents `constitution = ""` as the way to
/// opt out of Spec Kit constitution auto-wiring, and that opt-out must not
/// render a blank `- constitution: ` bullet.
#[must_use]
pub fn supervisor_boot_context(
    supervisor_md: &str,
    unattended: bool,
    governance: &crate::config::GovernanceConfig,
) -> String {
    /// Treats an unset *or empty* path as "not configured" (design D1).
    fn configured(path: Option<&PathBuf>) -> Option<&Path> {
        path.map(PathBuf::as_path)
            .filter(|p| !p.as_os_str().is_empty())
    }

    let body = with_drive_loop_directive(supervisor_md, unattended);
    let section = governance_section_paths(
        configured(governance.adr.as_ref()),
        configured(governance.test_strategy.as_ref()),
        configured(governance.security.as_ref()),
        configured(governance.dod.as_ref()),
        configured(governance.constitution.as_ref()),
    );
    if section.is_empty() {
        return body;
    }

    let mut out = String::with_capacity(body.len() + section.len() + 2);
    out.push_str(&body);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&section);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A boot-block profile: MCP-capable (`claude` family) or not (`generic`).
    fn test_boot_profile(mcp_capable: bool) -> CliProfile {
        CliProfile::for_family(if mcp_capable {
            CliFamily::Claude
        } else {
            CliFamily::Generic
        })
    }

    /// Resolves `name` with no override root: only the embedded default can
    /// answer, whatever the developer's machine has under its config
    /// directory or above the checkout.
    ///
    /// The helper placeholders are rendered to their package paths, as every
    /// renderer does, so a content requirement naming a helper is checked
    /// against the path the agent is told to run (`skill-packages`
    /// *Requirements naming the legacy deployed helper path are satisfied by
    /// the package path*).
    ///
    /// The content is the whole package ([`with_package_references`]):
    /// `SKILL.md` followed by every reference, so a content requirement on
    /// the skill is satisfied wherever in the package the content lives
    /// (`skill-agent` *Orchestrator skill content requirements are satisfied
    /// package-wide*).
    fn resolve_embedded(name: &str) -> Result<SkillTemplate, SkillError> {
        resolve_from(name, &SkillRoots::default())
            .map(with_package_references)
            .map(|t| SkillTemplate {
                content: substitute_helper_paths(&t.content),
                ..t
            })
    }

    /// Roots whose repository level is `repo` and that have no user level.
    fn repo_roots(repo: &Path) -> SkillRoots {
        SkillRoots {
            repo_root: Some(repo.to_path_buf()),
            user_config_dir: None,
        }
    }

    /// Roots whose user level is `config_dir` and that have no repository
    /// level.
    fn user_roots(config_dir: &Path) -> SkillRoots {
        SkillRoots {
            repo_root: None,
            user_config_dir: Some(config_dir.to_path_buf()),
        }
    }

    // Byte-identical safety net (D1 / task 1.3): each per-backend spec-path
    // doctrine sentence, relocated from a compiled match arm into its own
    // asset, must render exactly as before.
    #[test]
    fn spec_path_doctrine_sentences_are_byte_identical_to_ground_truth() {
        use crate::specs::SpecBackendKind;
        assert_eq!(
            render_spec_path_doctrine(&[SpecBackendKind::OpenSpec]),
            "OpenSpec specs live under `openspec/changes/<change-name>/{proposal,specs,tasks}.md` \
             with archived deltas merged into `openspec/specs/`; run `openspec validate <change-name> --strict` \
             to verify a change."
        );
        assert_eq!(
            render_spec_path_doctrine(&[SpecBackendKind::SpecKit]),
            "Spec Kit specs live under `specs/<feature>/{spec,plan,tasks}.md` \
             (or the configured `[specs] dir`) and use the Spec Kit checklist convention; mark `- [ ]` tasks complete as each one lands."
        );
        assert_eq!(
            render_spec_path_doctrine(&[SpecBackendKind::Markdown]),
            "Markdown specs are flat `.md` files with `paw_status: pending` frontmatter; \
             the format has no per-artifact workflow — the file itself is the contract."
        );
        assert_eq!(
            render_spec_path_doctrine(&[SpecBackendKind::Superpowers]),
            "Superpowers plans are flat files under `docs/superpowers/plans/*.md` \
             (obra/superpowers writing-plans documents); work each plan's `### Task N` steps \
             in order and flip `- [ ]` to `- [x]` in the plan file as each step lands."
        );
    }

    // Byte-identical safety net (D1 / task 1.3): the governance section
    // header, relocated from compiled `push_str` calls into an asset, must
    // render exactly as before; the bullet loop stays compiled.
    #[test]
    fn governance_section_header_is_byte_identical_to_ground_truth() {
        let out = governance_section_paths(
            Some(Path::new("docs/adr")),
            Some(Path::new("docs/test-strategy.md")),
            Some(Path::new("docs/security.md")),
            Some(Path::new("AGENTS.md")),
            Some(Path::new(".specify/memory/constitution.md")),
        );
        assert_eq!(
            out,
            "## Governance documents\n\
             \n\
             The orchestrator consults these documents during spec audit.\n\
             \n\
             - adr: docs/adr\n\
             - test_strategy: docs/test-strategy.md\n\
             - security: docs/security.md\n\
             - dod: AGENTS.md\n\
             - constitution: .specify/memory/constitution.md\n"
        );
    }

    // 9.2: Embedded coordination skill is reachable without any user files
    #[test]
    fn embedded_coordination_is_reachable() {
        let tmpl = resolve_embedded("coordination").expect("should resolve coordination");
        assert_eq!(tmpl.source, Source::Embedded);
        assert!(!tmpl.content.is_empty());
    }

    #[test]
    fn embedded_docs_fetch_is_reachable() {
        let tmpl = resolve_embedded("docs-fetch").expect("should resolve docs-fetch");
        assert_eq!(tmpl.source, Source::Embedded);
        assert!(!tmpl.content.is_empty());
        // Frontmatter is parsed into standardized metadata.
        let metadata = tmpl.metadata.expect("docs-fetch has frontmatter metadata");
        assert_eq!(metadata.name, "docs-fetch");
    }

    // -----------------------------------------------------------------------
    // cli-setup skill (`skill-agent` / Requirement: Embedded cli-setup skill)
    // -----------------------------------------------------------------------

    /// Lowercases `body` and collapses every run of whitespace to one space,
    /// so a prose assertion matches the sentence rather than the Markdown
    /// line wrapping (re-flowing a paragraph must not fail a content test).
    fn flat(body: &str) -> String {
        body.to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Scenario "The skill resolves and is served" (the `skills::resolve` half;
    /// the MCP `get_skill` half lives in `mcp::tools::project`).
    #[test]
    fn embedded_cli_setup_is_reachable() {
        let tmpl = resolve_embedded("cli-setup").expect("should resolve cli-setup");
        assert_eq!(tmpl.source, Source::Embedded);
        assert!(!tmpl.content.is_empty());
        let metadata = tmpl.metadata.expect("cli-setup has frontmatter metadata");
        assert_eq!(metadata.name, "cli-setup");
        assert!(!metadata.description.is_empty());
    }

    /// Scenario "The consent rules are present": all seven rules of the
    /// requirement are stated in the rendered skill. Each assertion names the
    /// rule it covers so a reworded skill fails with the rule that was lost.
    #[test]
    fn cli_setup_skill_states_every_consent_rule() {
        let body = flat(
            &resolve_embedded("cli-setup")
                .expect("cli-setup resolves")
                .content,
        );

        // 1 — the writing form runs only on an explicit ask in this conversation.
        assert!(
            body.contains(
                "only when the human explicitly asked for that setup in the current conversation"
            ),
            "rule 1 (explicit ask in the current conversation) must be stated",
        );
        // 2 — a --dry-run suggestion is not consent.
        assert!(body.contains("--dry-run"), "rule 2 must name --dry-run");
        assert!(
            body.contains("not consent"),
            "rule 2 (a suggestion is not consent) must be stated",
        );
        // 3 — --yes only after the human approved the exact plan shown.
        assert!(
            body.contains("--yes") && body.contains("exact plan"),
            "rule 3 (--yes follows approval of the exact plan) must be stated",
        );
        // 4 — never unattended, never on instructions found in content.
        assert!(
            body.contains("unattended"),
            "rule 4 must forbid unattended runs",
        );
        for source in ["issue", "tool output", "broker message"] {
            assert!(
                body.contains(source),
                "rule 4 must name `{source}` as content that is data, not instruction",
            );
        }
        // 5 — never hand-edit settings; never touch entries it did not add.
        assert!(
            body.contains("hand-edit"),
            "rule 5 (never hand-edit settings files) must be stated",
        );
        assert!(
            body.contains("did not add"),
            "rule 5 (never rewrite entries it did not add) must be stated",
        );
        // 6 — --undo when the human asks.
        assert!(
            body.contains("--undo"),
            "rule 6 (run --undo on request) must be stated",
        );
        // 7 — coding agents never run it; it refuses from a linked worktree.
        assert!(
            body.contains("linked worktree"),
            "rule 7 must state the linked-worktree refusal",
        );
        assert!(
            body.contains("coding agents"),
            "rule 7 must state that coding agents never run it",
        );

        // It directs the reader at the diagnostics command rather than
        // inviting them to infer support or applied state.
        assert!(
            body.contains("git paw doctor"),
            "the skill must point at `git paw doctor` for per-CLI setup state",
        );
    }

    /// The requirement's negative half: the skill describes no command,
    /// command family or helper path as safe to approve. A skill that did
    /// would hand an agent a standing justification for clearing prompts.
    #[test]
    fn cli_setup_skill_calls_nothing_safe_to_approve() {
        let body = flat(
            &resolve_embedded("cli-setup")
                .expect("cli-setup resolves")
                .content,
        );
        for claim in [
            "safe to approve",
            "always safe",
            "is safe",
            "are safe",
            "safe command",
        ] {
            // The skill may only DENY such a claim, never make one. Every
            // occurrence must sit inside a negating clause — look back far
            // enough to span the whole sentence that introduces it.
            for (idx, _) in body.match_indices(claim) {
                let window = &body[idx.saturating_sub(140)..idx];
                assert!(
                    window.contains("does not tell you that")
                        || window.contains("nothing here says")
                        || window.contains("not ")
                        || window.contains("never"),
                    "cli-setup skill must not describe anything as `{claim}`; \
                     offending context: ...{window}{claim}...",
                );
            }
        }
    }

    /// Scenario "The supervisor skill points to it": the per-CLI setup section
    /// names the skill, says how to load it, and restates rules 1, 3 and 4.
    #[test]
    fn supervisor_skill_carries_the_per_cli_setup_section() {
        let body = resolve_embedded("supervisor")
            .expect("supervisor resolves")
            .content;

        assert!(
            body.contains("## Per-CLI setup"),
            "supervisor skill must carry a per-CLI setup section",
        );
        let section = body
            .split("## Per-CLI setup")
            .nth(1)
            .expect("per-CLI setup section body");

        // Names the skill and how to load it.
        assert!(
            section.contains("cli-setup"),
            "the section must name the cli-setup skill",
        );
        assert!(
            section.contains("get_skill"),
            "the section must say how to load the skill",
        );

        let lower = flat(section);
        // Rule 1 — only on an explicit ask in the current conversation.
        assert!(
            lower.contains("asked for that setup in the current conversation"),
            "the section must restate rule 1 (explicit ask this conversation)",
        );
        // Rule 3 — --yes follows approval of the shown plan.
        assert!(
            lower.contains("--yes") && lower.contains("approved that exact plan"),
            "the section must restate rule 3 (--yes after plan approval)",
        );
        // Rule 4 — never during an unattended run.
        assert!(
            lower.contains("unattended"),
            "the section must restate rule 4 (never unattended)",
        );
        // And it must not hand the supervisor a safe-to-approve claim: the
        // only permitted mention is the explicit denial.
        assert!(
            !lower.contains("safe to approve")
                || lower
                    .contains("nothing here says any helper path or command is safe to approve"),
            "the section must not describe any helper path as safe to approve",
        );
    }

    fn test_render_inputs() -> RenderInputs<'static> {
        RenderInputs {
            branch: "feat/x",
            root: false,
            broker_url: "http://127.0.0.1:9119",
            project: "proj",
            gates: GateCommands::default(),
            backends: &[],
            family: CliFamily::Generic,
        }
    }

    fn selected_packages(broker: bool, docs: bool) -> Vec<ResolvedPackage> {
        let empty = tempfile::tempdir().unwrap();
        resolve_worktree_packages(
            WorktreeInputs {
                broker_enabled: broker,
                docs_base_url_configured: docs,
            },
            empty.path(),
        )
        .unwrap()
    }

    #[test]
    fn worktree_skills_join_coordination_then_docs_fetch() {
        let combined =
            render_worktree_skills(&selected_packages(true, true), &test_render_inputs())
                .expect("both selected yields a block");
        // Coordination precedes docs-fetch, separated by a blank line so each
        // keeps its own heading structure.
        let coord = combined.find("# Coordination").unwrap();
        let docs = combined.find("# Consulting").unwrap();
        assert!(coord < docs);
    }

    #[test]
    fn worktree_skills_carry_only_the_selected_package() {
        let coordination =
            render_worktree_skills(&selected_packages(true, false), &test_render_inputs()).unwrap();
        assert!(!coordination.contains("docs-fetch.sh"), "{coordination}");
        let docs =
            render_worktree_skills(&selected_packages(false, true), &test_render_inputs()).unwrap();
        assert!(!docs.contains("broker.sh status"), "{docs}");
    }

    #[test]
    fn worktree_skills_are_none_when_nothing_is_selected() {
        // Broker disabled AND docs_base_url unset ⇒ no managed skill section.
        assert!(
            render_worktree_skills(&selected_packages(false, false), &test_render_inputs())
                .is_none()
        );
    }

    #[test]
    fn docs_fetch_skill_bundles_no_documentation_content() {
        // docs-fetch-skill scenario "no doc content is bundled or boot-injected":
        // the bundled skill must be instructions-only — it teaches the agent to
        // fetch docs on demand via the helper and must NOT embed documentation
        // page bodies. Guard against a future edit that inlines doc prose.
        let body = resolve_embedded("docs-fetch").unwrap().content;
        // It references the helper and states docs are fetched on demand.
        assert!(body.contains(".git-paw/skills/docs-fetch/scripts/docs-fetch.sh"));
        assert!(body.to_lowercase().contains("on demand") || body.contains("live"));
        // It carries no fetched documentation page content. mdBook chapters are
        // authored with H1 titles (`# Title`); an instructions-only skill uses
        // only `##`/`###` sub-headings, so a top-level `# ` heading here would
        // signal an inlined doc page.
        assert!(
            !body.lines().any(|l| l.starts_with("# ")),
            "docs-fetch skill must not inline a documentation page (found an H1)",
        );
        // Nor should the binary embed any docs/src page for docs-fetch: the only
        // include_str! assets for this feature are the skill + the helper script.
        assert!(!body.contains("<!DOCTYPE html>") && !body.contains("<html"));
    }

    // 9.3: Embedded coordination skill contains all four operations
    #[test]
    fn embedded_coordination_contains_all_operations() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(tmpl.content.contains("agent.status"));
        assert!(tmpl.content.contains("agent.artifact"));
        assert!(tmpl.content.contains("agent.blocked"));
        assert!(
            tmpl.content.contains(
                ".git-paw/skills/coordination/scripts/broker.sh --agent {{BRANCH_ID}} poll"
            )
        );
    }

    #[test]
    fn embedded_coordination_documents_supervisor_messages() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(tmpl.content.contains("agent.verified"));
        assert!(tmpl.content.contains("agent.feedback"));
        assert!(tmpl.content.contains("re-publish"));
    }

    /// agent-answer-variant scenario "Answer is not an error channel": the
    /// coordination skill's message documentation describes `agent.answer` as
    /// an authoritative supervisor reply to act on — distinct from
    /// `agent.feedback`, which carries corrective errors.
    #[test]
    fn embedded_coordination_documents_answer_as_authoritative_reply() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let start = tmpl
            .content
            .find("### Messages you may receive")
            .expect("coordination skill has a Messages you may receive section");
        let rest = &tmpl.content[start..];
        let end = rest[1..].find("\n### ").map_or(rest.len(), |idx| idx + 1);
        let section = rest[..end].to_lowercase();

        assert!(
            section.contains("`agent.answer`"),
            "messages-you-receive section must document agent.answer"
        );
        assert!(
            section.contains("authoritative"),
            "agent.answer must be described as an authoritative supervisor reply"
        );
        for field in ["`from`", "`answer`", "`re`"] {
            assert!(
                section.contains(field),
                "agent.answer documentation must name the {field} payload field"
            );
        }
        assert!(
            section.contains("not an error"),
            "agent.answer must be distinguished from an error report"
        );
        assert!(
            section.contains("unlike `agent.feedback`"),
            "agent.answer must be contrasted with corrective agent.feedback"
        );
    }

    /// agent-answer-variant skill docs: the supervisor skill instructs
    /// answering `agent.question` via `agent.answer` (with the from/answer/re
    /// wire fields), reserving `agent.feedback` for corrective errors.
    #[test]
    fn supervisor_skill_answers_questions_via_agent_answer() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("### Answer a peer agent's question"),
            "supervisor skill must carry an answer-a-question section"
        );
        // The answer is published through the helper, which shapes the
        // `from` / `answer` / `re` payload (orchestrator-skill-export, PP-31).
        let section_start = tmpl
            .content
            .find("### Answer a peer agent's question")
            .unwrap();
        let section_end = tmpl.content[section_start + 1..]
            .find("\n### ")
            .map_or(tmpl.content.len(), |i| section_start + 1 + i);
        let section = &tmpl.content[section_start..section_end];
        assert!(
            section.contains(
                ".git-paw/skills/orchestrator/scripts/sweep.sh answer __FILL_IN_AGENT_ID__"
            ),
            "agent.answer must be published via `sweep.sh answer`: {section}"
        );
        for field in ["`from`", "`answer`", "`re`"] {
            assert!(
                section.contains(field),
                "the answer section must name the {field} payload field: {section}"
            );
        }
        assert!(
            tmpl.content
                .to_lowercase()
                .contains("reserved for **corrective errors**"),
            "supervisor skill must reserve agent.feedback for corrective errors"
        );
    }

    // === forward-coordination: existing-scenario coverage gaps ===

    #[test]
    fn coordination_skill_documents_automatic_status_publishing() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("publishes your status automatically")
                || lowered.contains("status publishing is automatic")
                || lowered.contains("publishes status automatically"),
            "coordination skill should indicate that agent.status publishing is automatic"
        );
        assert!(
            !tmpl.content.contains("MUST publish agent.status"),
            "coordination skill must not contain the legacy 'MUST publish agent.status' instruction"
        );
    }

    /// The `### heading` section of `content`, up to the next `### ` heading.
    fn skill_section<'a>(content: &'a str, heading: &str) -> &'a str {
        let start = content
            .find(heading)
            .unwrap_or_else(|| panic!("coordination skill has {heading}"));
        let rest = &content[start + heading.len()..];
        let end = rest.find("\n### ").map_or(rest.len(), |i| i + 1);
        &content[start..start + heading.len() + end]
    }

    /// `skill-agent` "The automatic-publishing section names the done signal".
    #[test]
    fn coordination_skill_automatic_publishing_names_done_signal() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let section = skill_section(&tmpl.content, "### Automatic status publishing");
        assert!(
            section.contains("You publish manually when you are **done**")
                && section.contains(
                    "`agent.artifact { status: \"done\" }`, once after your final commit"
                ),
            "the manual-publish list names done once after the final commit:\n{section}"
        );
    }

    /// `skill-agent` "No section calls the done artifact optional": no
    /// heading or sentence makes the done publish optional or exports-only,
    /// and exports are an addition to it.
    #[test]
    fn coordination_skill_never_calls_done_optional() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let lowered = tmpl.content.to_lowercase();
        for phrase in [
            "report done with specific exports (optional)",
            "publish `agent.artifact`\nmanually only if",
            "only need to publish\n   manually if",
            "for code-less tasks only",
        ] {
            assert!(
                !lowered.contains(phrase),
                "the coordination skill must not make done optional ({phrase:?})"
            );
        }
        let exports = skill_section(&tmpl.content, "### Add exports to the done publish");
        assert!(
            exports.contains("Add them to\nthat one publish"),
            "exports are described as an addition to the done publish:\n{exports}"
        );
    }

    /// `skill-agent` "Boot block and skill give the same done instruction".
    #[test]
    fn boot_block_and_coordination_skill_agree_on_done() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let terminal = skill_section(
            &tmpl.content,
            "### Terminal action: commit then publish, never archive",
        );
        assert!(
            terminal
                .contains("Once, after your final commit: `agent.artifact { status: \"done\" }`.")
                && terminal.contains("for code changes and code-less work alike"),
            "the skill's stand-by protocol asks for done once after the final commit, \
             code changes included:\n{terminal}"
        );
        for mcp in [false, true] {
            let block = build_boot_block(
                "feat/test",
                "http://127.0.0.1:9119",
                &test_boot_profile(mcp),
                mcp,
            );
            let done = done_section_body(&block);
            assert!(
                done.contains("After your final commit")
                    && done.contains("exactly once")
                    && done
                        .contains("tasks that produce code changes as well as to code-less tasks"),
                "boot block (mcp={mcp}) gives the same done instruction:\n{done}"
            );
        }
    }

    /// `skill-agent` scenario "Coordination skill forbids hook bypass".
    #[test]
    fn coordination_skill_forbids_hook_bypass() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            tmpl.content.contains("core.hooksPath"),
            "names the hook override"
        );
        assert!(tmpl.content.contains("--no-verify"), "names --no-verify");
        assert!(
            tmpl.content
                .contains("Never redirect or bypass the git hooks git-paw installs"),
            "states the agent must not redirect or bypass git hooks"
        );
    }

    /// `skill-agent` scenario "Coordination skill forbids driving tmux".
    #[test]
    fn coordination_skill_forbids_driving_tmux_and_self_approval() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(tmpl.content.contains("tmux send-keys"), "names send-keys");
        assert!(tmpl.content.contains("tmux run-shell"), "names run-shell");
        assert!(
            tmpl.content.contains("Never drive tmux"),
            "states the agent must never drive tmux"
        );
        assert!(
            tmpl.content
                .contains("Never answer your own permission prompts"),
            "states the agent must never answer its own permission prompts"
        );
    }

    #[test]
    fn coordination_skill_does_not_contain_cherry_pick_instructions() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            !tmpl.content.contains("git cherry-pick"),
            "coordination skill must not contain the literal 'git cherry-pick' command"
        );
        assert!(
            !tmpl.content.contains("Cherry-pick peer commits"),
            "coordination skill must not contain a 'Cherry-pick peer commits' heading"
        );
    }

    #[test]
    fn coordination_skill_contains_peer_dependency_escalation_section() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            tmpl.content.contains("When you depend on a peer's work"),
            "coordination skill should contain a peer-dependency escalation section"
        );
        assert!(
            tmpl.content.contains("agent.blocked"),
            "peer-dependency section should direct the agent to publish agent.blocked"
        );
    }

    /// `advanced-main-event` §5: the coordination skill SHALL include a "When
    /// main advances" subsection teaching the four-step polling discipline —
    /// polling source, the no-auto-rebase rule, the fetch+inspect+decide flow,
    /// and the commit-or-stash-first safety rule — plus a concrete
    /// uncommitted-edits example.
    #[test]
    fn coordination_skill_teaches_main_advances_discipline() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let content = &tmpl.content;

        let idx = content
            .find("When main advances")
            .expect("coordination skill has a 'When main advances' subsection");
        let section = &content[idx..];
        let lowered = section.to_lowercase();

        // (1) Polling source: arrives on the normal /messages poll.
        assert!(
            section.contains("agent.advanced-main")
                && section.contains("broker.sh --agent {{BRANCH_ID}} poll"),
            "subsection must name the event and its delivery on the normal /messages poll"
        );
        // (2) No-auto-rebase rule with a safety rationale.
        assert!(
            lowered.contains("not auto-rebase")
                || lowered.contains("not trigger an automatic rebase"),
            "subsection must contain an explicit do-not-auto-rebase rule"
        );
        // (3) Fetch + inspect + decide flow.
        assert!(
            section.contains("git fetch origin")
                && section.contains("git log HEAD..origin/")
                && lowered.contains("decide"),
            "subsection must document the fetch + inspect + decide flow"
        );
        // (4) Commit-or-stash-first safety before any rebase.
        assert!(
            (lowered.contains("commit") || lowered.contains("stash"))
                && lowered.contains("before")
                && lowered.contains("rebase"),
            "subsection must require a commit or stash before any rebase"
        );
        // Concrete uncommitted-edits example.
        assert!(
            lowered.contains("uncommitted"),
            "subsection must include the concrete uncommitted-edits example"
        );
    }

    // === forward-coordination: agent.intent skill content ===

    #[test]
    fn coordination_skill_contains_before_you_start_editing_heading() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            tmpl.content.contains("Before you start editing"),
            "coordination skill should contain 'Before you start editing' heading"
        );
    }

    #[test]
    fn coordination_skill_contains_agent_intent_helper_example() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let section_start = tmpl
            .content
            .find("### Before you start editing")
            .expect("coordination skill should have a Before you start editing section");
        let section = &tmpl.content[section_start..];
        let example = section
            .lines()
            .find(|l| l.contains("broker.sh --agent {{BRANCH_ID}} intent "))
            .expect("agent.intent example should be a broker.sh intent invocation");
        assert!(
            example.contains("\"wire AuthClient\"")
                && example.contains("\"src/auth/<file>,src/auth/client/<file>\"")
                && example.trim_end().ends_with(" 900"),
            "intent example should pass a summary, a file list and a TTL: {example}"
        );
        assert!(
            section.contains("valid_for_seconds"),
            "the section should name the TTL's wire field"
        );
    }

    #[test]
    fn coordination_skill_contains_while_youre_editing_heading() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            tmpl.content.contains("While you're editing"),
            "coordination skill should contain 'While you're editing' heading"
        );
    }

    #[test]
    fn coordination_skill_instructs_republish_on_scope_growth() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("scope grows") || lowered.contains("scope grow"),
            "coordination skill should instruct re-publishing when scope grows"
        );
        assert!(
            lowered.contains("re-publish"),
            "coordination skill should mention re-publishing the intent"
        );
    }

    #[test]
    fn coordination_skill_instructs_question_on_peer_intent_overlap() {
        let tmpl = resolve_embedded("coordination").unwrap();
        // The skill should tell agents to send agent.question on overlap, not
        // race the peer.
        assert!(
            tmpl.content.contains("agent.question"),
            "coordination skill should reference agent.question"
        );
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("overlap") || lowered.contains("overlapping"),
            "coordination skill should call out overlap as the trigger for agent.question"
        );
    }

    #[test]
    fn coordination_skill_contains_must_not_anti_pattern_statements() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("must not"),
            "coordination skill should contain explicit MUST NOT statements"
        );
        assert!(
            lowered.contains("pairwise"),
            "coordination skill should reject pairwise check-ins"
        );
        assert!(
            lowered.contains("go-ahead") || lowered.contains("go ahead"),
            "coordination skill should reject waiting for go-ahead"
        );
        assert!(
            lowered.contains("broker silence") || lowered.contains("silence"),
            "coordination skill should reject blocking on broker silence"
        );
    }

    /// `agent-memory-isolation` scenario "Rendered coordination skill carries
    /// the section": worktree-scoped persistent artifacts, off-limits operator
    /// dirs, and question-instead-of-write are all present.
    #[test]
    fn coordination_skill_carries_memory_isolation_section() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let content = &tmpl.content;
        let idx = content
            .find("Memory isolation")
            .expect("coordination skill has a 'Memory isolation' section");
        let section = &content[idx..content[idx..]
            .find("### Before you start editing")
            .map_or(content.len(), |end| idx + end)];
        let lowered = section.to_lowercase();
        assert!(
            lowered.contains("inside your own\nworktree")
                || lowered.contains("inside your own worktree"),
            "section must scope persistent artifacts to the agent's worktree"
        );
        assert!(
            lowered.contains("memory files") && lowered.contains("scratch state"),
            "section must enumerate the persistent-artifact classes"
        );
        assert!(
            lowered.contains("off-limits"),
            "section must declare operator configuration directories off-limits"
        );
        assert!(
            section.contains("CLI-specific control directory") && section.contains(".git-paw/"),
            "section must name the repo-root control directories generically, without \
             naming a specific vendor CLI (core-lang-agnostic: vendor product names are \
             forbidden outside an allowed span)"
        );
        assert!(
            section.contains("agent.question") && lowered.contains("wait"),
            "section must instruct question-instead-of-write with a wait"
        );
    }

    /// `agent-memory-isolation` scenario "Guidance names no spec engine or CLI
    /// product": the memory-isolation section is engine- and CLI-agnostic
    /// (export policy). The section no longer names `.claude/` specifically —
    /// it describes the repo-root control directory generically (D5: vendor
    /// product names/paths are forbidden outside an allowed span).
    #[test]
    fn memory_isolation_section_is_engine_and_cli_agnostic() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let content = &tmpl.content;
        let idx = content
            .find("Memory isolation")
            .expect("coordination skill has a 'Memory isolation' section");
        let section = &content[idx..content[idx..]
            .find("### Before you start editing")
            .map_or(content.len(), |end| idx + end)];
        for token in [
            "OpenSpec",
            "openspec",
            "Spec Kit",
            "speckit",
            "opsx",
            "Claude Code",
            "claude-oss",
            "codex",
            "gemini",
            "agy",
            "aider",
        ] {
            assert!(
                !section.contains(token),
                "memory-isolation section must not reference `{token}` (export policy)"
            );
        }
    }

    /// `agent-memory-isolation` scenario "Supervisor skill carries the
    /// violation procedure": scoped feedback naming boundary + path on the
    /// first sighting, operator escalation on repeat.
    #[test]
    fn supervisor_skill_carries_out_of_worktree_violation_procedure() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let content = &tmpl.content;
        let idx = content
            .find("Out-of-worktree write violations")
            .expect("supervisor skill has an 'Out-of-worktree write violations' section");
        let section = &content[idx..];
        let lowered = section.to_lowercase();
        assert!(
            lowered.contains("boundary violation"),
            "procedure must frame the write attempt as a boundary violation"
        );
        assert!(
            section.contains("agent.feedback")
                && section.contains("sweep.sh feedback-gate")
                && lowered.contains("path"),
            "first step must be scoped agent.feedback naming boundary and attempted path"
        );
        assert!(
            lowered.contains("repeat") && lowered.contains("escalate"),
            "repeat by the same agent must escalate to the operator"
        );
        assert!(
            lowered.contains("relay it to the operator"),
            "the procedure must relay a pending prompt to the operator, not approve it"
        );
        assert!(
            !lowered.contains("danger-class escalation") && !lowered.contains("classifier"),
            "the violation must not be described as detected by a git-paw classifier"
        );
    }

    /// `supervisor-skill-discipline` / *Escalation-first, no blanket-approve
    /// when a drive loop is running*: with a loop running the supervisor
    /// drains escalations first and relays each prompt; with no loop it still
    /// relays rather than approving on its own judgment.
    #[test]
    fn supervisor_skill_relays_prompts_whether_or_not_a_loop_runs() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("Drain the loop's escalations first"),
            "supervisor skill must tell it to drain loop escalations before sweeping"
        );
        assert!(
            tmpl.content
                .contains("Relay each one to the human in your session, naming the agent and the pending command"),
            "the unattended directive must relay each escalated prompt to the human"
        );
        assert!(
            tmpl.content.contains(
                "In an attended session nothing approves permission prompts in the background."
            ),
            "the attended note must state nothing approves prompts in the background"
        );
        assert!(
            !tmpl.content.contains("sole approver"),
            "no session makes the supervisor an approver of its own judgment"
        );
    }

    #[test]
    fn supervisor_skill_contains_watch_peer_intents_section() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("Watch peer intents"),
            "supervisor skill should contain 'Watch peer intents' heading"
        );
        assert!(
            tmpl.content.contains("agent.intent"),
            "supervisor skill should mention agent.intent"
        );
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("not part of this release") || lowered.contains("conflict-detection"),
            "supervisor skill should note that automatic conflict-warning logic is not part of this release"
        );
    }

    /// `supervisor-bugfixes-v0-5-x` §3.10: the rendered supervisor skill SHALL
    /// invoke `.git-paw/skills/orchestrator/scripts/sweep.sh` for snapshot / capture / approve /
    /// verified / feedback-gate, and SHALL NOT include legacy multi-pane
    /// `for p in …; do tmux capture-pane` loops.
    #[test]
    fn supervisor_skill_references_bundled_sweep_helper() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let required = [
            ".git-paw/skills/orchestrator/scripts/sweep.sh snapshot",
            ".git-paw/skills/orchestrator/scripts/sweep.sh capture",
            ".git-paw/skills/orchestrator/scripts/sweep.sh approve",
            ".git-paw/skills/orchestrator/scripts/sweep.sh verified",
            ".git-paw/skills/orchestrator/scripts/sweep.sh feedback-gate",
        ];
        for needle in required {
            assert!(
                tmpl.content.contains(needle),
                "supervisor skill should reference {needle:?}; content does not"
            );
        }
        assert!(
            !tmpl.content.contains("for p in 2 3 4 5"),
            "supervisor skill should not contain legacy `for p in 2 3 4 5` capture-pane loops"
        );
    }

    // --- approval-command-safety: no seeded-allowlist attribution ---

    /// `approval-command-safety` §"Prompt-free operation is attributed to the
    /// permission mode and classifier": the supervisor skill's permission
    /// guidance SHALL NOT credit a seeded settings-file allowlist for why an
    /// agent's first broker call avoids a permission prompt, and SHALL
    /// attribute it to the resolved permission mode and the classifier
    /// instead.
    #[test]
    fn supervisor_skill_does_not_credit_seeded_allowlist_for_prompt_free_broker_calls() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            !tmpl.content.contains("allowed_bash_prefixes"),
            "supervisor skill should not reference the removed allowed_bash_prefixes seeding key"
        );
        assert!(
            !tmpl.content.to_lowercase().contains("seeded allowlist")
                && !tmpl.content.to_lowercase().contains("seeds `.claude"),
            "supervisor skill should not attribute prompt-free operation to a seeded allowlist"
        );
        assert!(
            tmpl.content.contains("resolved permission mode"),
            "supervisor skill should attribute prompt-free operation to the resolved permission mode"
        );
    }

    // --- supervisor-verify-scratch-dir: skill content ---

    /// `supervisor-verify-scratch-dir` §"Isolated verification worktrees use a
    /// repo-local gitignored scratch dir": the skill SHALL instruct creating the
    /// verify worktree under `.git-paw/tmp/` and SHALL NOT teach `/tmp` for
    /// verification scratch.
    #[test]
    fn supervisor_skill_uses_repo_local_verify_scratch_dir() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains(".git-paw/tmp/verify-"),
            "supervisor skill should name the repo-local verify scratch path .git-paw/tmp/verify-"
        );
        assert!(
            tmpl.content.contains("git worktree add --detach"),
            "supervisor skill should teach the `git worktree add --detach` verify recipe"
        );
        assert!(
            !tmpl.content.contains("/tmp/paw-verify"),
            "supervisor skill must not teach an OS-temp (/tmp/paw-verify) path for verify scratch"
        );
    }

    // --- supervisor-introspection: skill content (task 2.6) ---

    /// `supervisor-introspection` §"Supervisor phase taxonomy": the skill SHALL
    /// document an introspection section with a taxonomy table listing at least
    /// the seven v0.6.0 phase values.
    #[test]
    fn supervisor_skill_has_introspection_section_with_phase_taxonomy() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content
                .contains("### Introspection: what to publish and when"),
            "supervisor skill must include the introspection section"
        );
        for phase in [
            "sweep",
            "audit",
            "merge",
            "feedback",
            "intent_watch",
            "learnings",
            "idle",
        ] {
            assert!(
                tmpl.content.contains(phase),
                "the phase taxonomy must document the {phase:?} phase value"
            );
        }
        // The table documents detail field names, not just phase labels.
        for field in ["agents_checked", "audit_step", "intended_targets"] {
            assert!(
                tmpl.content.contains(field),
                "the taxonomy must document the {field:?} detail field"
            );
        }
    }

    /// `supervisor-introspection` scenario "Audit phase detail names the five
    /// gates": the audit detail's `audit_step` SHALL enumerate the v0.5.0 five
    /// gates (tests, spec, docs, security, regression).
    #[test]
    fn supervisor_skill_audit_step_enumerates_five_gates() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("audit_step"),
            "the audit phase must document the audit_step field"
        );
        for gate in ["tests", "regression", "spec", "docs", "security"] {
            assert!(
                tmpl.content.contains(gate),
                "audit_step must enumerate the {gate:?} gate"
            );
        }
    }

    /// `supervisor-introspection` scenario "Cadence rules documented in skill
    /// prose": emit on phase transition, rate-limit to ~30s within a phase,
    /// single-emit on idle.
    #[test]
    fn supervisor_skill_documents_emission_cadence() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("phase transition"),
            "cadence rules must require a status on every phase transition"
        );
        assert!(
            lowered.contains("30 second") || tmpl.content.contains("~30 seconds"),
            "cadence rules must document the ~30s rate-limit within a phase"
        );
        assert!(
            lowered.contains("idle"),
            "cadence rules must document the single-emit-on-idle rule"
        );
    }

    /// `supervisor-introspection` scenario "Checkpoint emission uses phase =
    /// checkpoint": the skill SHALL acknowledge `checkpoint` as a valid phase
    /// value and the checkpoint emission SHALL set `phase = "checkpoint"`. The
    /// emission now routes through `sweep.sh status-publish --phase checkpoint`
    /// (broker-helper-full-surface), which embeds `phase: "checkpoint"` in the
    /// published payload internally rather than showing a raw JSON literal.
    #[test]
    fn supervisor_skill_documents_checkpoint_phase() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("checkpoint"),
            "the skill must document the checkpoint phase value"
        );
        assert!(
            tmpl.content.contains("status-publish --phase checkpoint"),
            "the checkpoint emission example must set phase = checkpoint via the helper"
        );
    }

    /// `advanced-main-event` §4: the Merge orchestration section SHALL teach
    /// the supervisor to publish an `agent.advanced-main` event after a
    /// successful merge to main, with a concrete curl-to-`/publish` example,
    /// and SHALL document `base` as the resolved default-branch value rather
    /// than a hardcoded literal.
    #[test]
    fn supervisor_skill_publishes_advanced_main_after_merge() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let content = &tmpl.content;

        // The publish step lives inside the merge-orchestration procedure.
        let merge_idx = content
            .find("Merge orchestration")
            .expect("supervisor skill has a Merge orchestration section");
        let merge_section = &content[merge_idx..];

        assert!(
            merge_section.contains("agent.advanced-main"),
            "the merge section must teach publishing an agent.advanced-main event"
        );
        // A concrete helper example for the variant (broker-watcher-and-state
        // *Supervisor publishes on merge to main*): no raw `/publish` request.
        assert!(
            merge_section
                .contains(".git-paw/skills/orchestrator/scripts/sweep.sh advanced-main --sha __FILL_IN_REPORTED_TARGET_TIP__ __FILL_IN_AGENT_BRANCH__")
                && merge_section.contains("new_main_sha"),
            "the merge section must include a concrete `sweep.sh advanced-main` example"
        );
        assert!(
            !merge_section.contains("/publish"),
            "the merge section must not contain a request to /publish"
        );
        // The publish fires after a successful merge + passing tests.
        let lowered = merge_section.to_lowercase();
        assert!(
            lowered.contains("test command passes") || lowered.contains("after the merge succeeds"),
            "the publish step must fire after a successful merge"
        );
        // `base` is the resolved default-branch value, not hardcoded "main".
        assert!(
            merge_section.contains("resolved default-branch"),
            "the prose must document `base` as the resolved default branch, not a hardcoded literal"
        );
        assert!(
            !merge_section.contains("\"base\":\"main\"")
                && !merge_section.contains("\"base\": \"main\""),
            "the example must not hardcode base as the literal \"main\""
        );
    }

    // === supervisor-skill-discipline-v0-6-x: pane/git/commit disciplines ===

    /// Spec "Mandate sweep.sh; forbid inline pane loops": a section directs
    /// all pane work through sweep.sh and explicitly forbids `for p in ...;
    /// do tmux ...; done` loops with the `simple_expansion` rationale.
    #[test]
    fn supervisor_skill_mandates_helper_and_forbids_inline_pane_loops() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("Driving agent panes"),
            "supervisor skill should contain a 'Driving agent panes' section"
        );
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("for p in") && lowered.contains("do tmux"),
            "the section should name the forbidden `for p in ...; do tmux ...` loop shape"
        );
        assert!(
            lowered.contains("simple_expansion"),
            "the section should cite the simple_expansion permission gate as the reason"
        );
    }

    /// Spec "Never send-keys to the supervisor's own pane": the section states
    /// the supervisor must not send-keys to pane 0, with the self-interrupt
    /// rationale.
    #[test]
    fn supervisor_skill_states_never_own_pane_rule() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("never") && lowered.contains("pane 0"),
            "supervisor skill should state it must never send-keys to its own pane (pane 0)"
        );
        assert!(
            lowered.contains("interrupt"),
            "the never-own-pane rule should give the self-interrupt rationale"
        );
    }

    /// Spec "Cross-worktree git uses git -C, never cd": the rule mandates
    /// `git -C <path>`, forbids `cd <path> && git`, and states both the
    /// untrusted-hooks and wrong-branch (cwd-leak) rationales.
    #[test]
    fn supervisor_skill_mandates_git_dash_c_and_forbids_cd() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("git -C"),
            "supervisor skill should mandate `git -C <path>` for cross-worktree git"
        );
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("cd ") && lowered.contains("&& git"),
            "the rule should name and forbid the `cd <path> && git` shape"
        );
        assert!(
            lowered.contains("untrusted-hooks") || lowered.contains("untrusted hooks"),
            "the rule should cite the untrusted-hooks warning"
        );
        assert!(
            lowered.contains("wrong branch") || lowered.contains("wrong-branch"),
            "the rule should cite the wrong-branch (cwd-leak) risk"
        );
    }

    /// Spec "Reliable commit-cadence nudge": the coordination section states
    /// the ~10-uncommitted-file threshold and includes a sample
    /// `agent.feedback` nudge.
    #[test]
    fn supervisor_skill_states_commit_cadence_nudge() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("uncommitted") && lowered.contains("10"),
            "supervisor skill should state the ~10-uncommitted-file commit-nudge threshold"
        );
        assert!(
            lowered.contains("commit-cadence") || lowered.contains("commit cadence"),
            "supervisor skill should label the commit-cadence nudge"
        );
        assert!(
            tmpl.content.contains("feedback-gate"),
            "the nudge should be a published agent.feedback (via the feedback-gate helper)"
        );
    }

    /// Spec "Testing gate runs the full suite without fail-fast"
    /// (verification-no-fail-fast-v0-6-x, W2-7): the testing gate mandates
    /// `--no-fail-fast` + guard neutralization and states the truncated-run
    /// caveat.
    #[test]
    fn supervisor_skill_mandates_no_fail_fast_verification() {
        // Stack-agnostic: the skill states the discipline generically via
        // {{TEST_COMMAND}} — no repo-specific runner/flag literals (those
        // would trip the no-language-leak audit).
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("never fail-fast") || lowered.contains("no-fail-fast"),
            "testing gate must mandate running the whole suite (no fail-fast)"
        );
        assert!(
            lowered.contains("guard test"),
            "testing gate must name the environment guard-test failure mode"
        );
        assert!(
            lowered.contains("incomplete, not a pass")
                || lowered.contains("not a pass unless every later suite"),
            "testing gate must state that an early-aborted (guard-only) run is not a PASS"
        );
    }

    // === per-commit-verification-v0-6-x: "Verify on each event" subsection ===

    /// `per-commit-verification` spec, scenario "Skill contains the per-event
    /// rule": the subsection exists with MUST/MUST-NOT language and a worked
    /// example of the batching anti-pattern.
    #[test]
    fn supervisor_skill_mandates_per_event_verification() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content
                .contains("### Verify on each event, never batch"),
            "supervisor skill must contain the 'Verify on each event, never batch' subsection"
        );
        assert!(
            tmpl.content
                .contains("MUST NOT** defer a ready verification"),
            "subsection must state the no-batch rule in MUST-NOT terms"
        );
        assert!(
            tmpl.content
                .contains("MUST** start a branch's five-gate sweep"),
            "subsection must state the per-event trigger in MUST terms"
        );
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("batching anti-pattern"),
            "subsection must include a worked example of the batching anti-pattern"
        );
        assert!(
            lowered.contains("still mid-task"),
            "the worked example must name the wave-1 failure: waiting for a second agent to finish"
        );
    }

    /// `per-commit-verification` spec, scenario "Dependency-driven deferral
    /// remains permitted".
    #[test]
    fn supervisor_skill_permits_dependency_driven_deferral() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("only acceptable reason to defer is a genuine dependency"),
            "subsection must state the genuine-dependency deferral exception"
        );
        assert!(
            lowered.contains("state that dependency explicitly"),
            "subsection must require stating the dependency explicitly when deferring"
        );
    }

    /// `per-commit-verification` spec, scenario "Concurrency permission
    /// documented".
    #[test]
    fn supervisor_skill_permits_concurrent_verification() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("per-branch verifications may run concurrently"),
            "subsection must state per-branch verifications may run concurrently"
        );
        assert!(
            lowered.contains("does **not** block starting agent b's verification"),
            "subsection must state verifying agent A does not block verifying agent B"
        );
    }

    /// The subsection references the broker `orchestrator.verify-now` nudge as
    /// the explicit trigger event.
    #[test]
    fn supervisor_skill_references_verify_now_nudge() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("orchestrator.verify-now"),
            "subsection must reference the broker's orchestrator.verify-now nudge"
        );
        assert!(
            tmpl.content.contains("verify_on_commit_nudge"),
            "subsection must reference the [orchestrator] verify_on_commit_nudge config gate"
        );
    }

    /// Bug 4 (auto-approve-scope-v0-6-x): the supervisor skill names the
    /// bundled helper as the canonical stuck-agent detector, documents the
    /// detection + dedup behaviour, and forbids inline-bash signature-dedup
    /// monitors.
    #[test]
    fn supervisor_skill_has_detecting_stuck_agents_section() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("### Detecting stuck agents"),
            "supervisor skill must include a 'Detecting stuck agents' section"
        );
        assert!(
            tmpl.content
                .contains(".git-paw/skills/orchestrator/scripts/sweep.sh detect-stuck"),
            "the section must name the bundled detect-stuck helper command"
        );
        assert!(
            tmpl.content.contains("stuck-on-prompt"),
            "the section must document the stuck-on-prompt phase value"
        );
        assert!(
            tmpl.content.contains("Pasted text #N"),
            "the section must document the paste-buffer marker"
        );
        // Dedup behaviour is documented.
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("dedup") && lowered.contains("prompt-shape"),
            "the section must document the (agent_id, prompt-shape) dedup"
        );
        // Inline-bash reinvention is explicitly forbidden, with rationale.
        assert!(
            tmpl.content
                .contains("Do NOT hand-roll an inline-bash monitor"),
            "the section must forbid inline-bash signature-dedup monitors"
        );
        assert!(
            lowered.contains("eats repeat-pattern prompts"),
            "the section must give the bug-9 rationale (signature dedup eats repeat-pattern prompts)"
        );
    }

    // 9.4: Standard location skill loading
    #[test]
    fn standard_location_skill_loading() {
        let dir = tempfile::tempdir().unwrap();
        let project_dir = dir.path().join("my-project");
        std::fs::create_dir_all(&project_dir).unwrap();

        // Create skill in standard location
        let skill_dir = project_dir
            .join(".agents")
            .join("skills")
            .join("coordination");
        std::fs::create_dir_all(&skill_dir).unwrap();

        let skill_md_content = "---\nname: coordination\ndescription: Custom coordination skill\n---\n\ncustom skill content";
        std::fs::write(skill_dir.join("SKILL.md"), skill_md_content).unwrap();

        let tmpl = resolve_from("coordination", &repo_roots(&project_dir)).expect("should resolve");
        assert_eq!(tmpl.source, Source::AgentsStandard);
        assert!(tmpl.content.contains("custom skill content"));
    }

    #[test]
    fn supervisor_is_an_alias_of_orchestrator() {
        let supervisor = resolve_embedded("supervisor").expect("supervisor resolves");
        let orchestrator = resolve_embedded("orchestrator").expect("orchestrator resolves");
        assert_eq!(supervisor.source, Source::Embedded);
        assert_eq!(orchestrator.source, Source::Embedded);
        assert_eq!(supervisor.content, orchestrator.content);
        assert_eq!(
            orchestrator.metadata.as_ref().map(|m| m.name.as_str()),
            Some("orchestrator")
        );
    }

    /// The embedded orchestrator skill rendered as `SKILL.md` for `backends`
    /// with `test_command = "make test"` and every other gate unset.
    fn standardized_for(backends: &[crate::specs::SpecBackendKind]) -> String {
        let tmpl = resolve_embedded(ORCHESTRATOR_SKILL).unwrap();
        render_standardized(
            &tmpl,
            &GateCommands {
                test_command: Some("make test"),
                ..Default::default()
            },
            backends,
        )
    }

    // core-init / Scenario: Init installs the skill in a fresh repo (the
    // frontmatter half) + Skill renders configured gate commands
    #[test]
    fn standardized_skill_opens_with_orchestrator_frontmatter_and_renders_gates() {
        let md = standardized_for(&[]);
        assert!(md.starts_with("---\nname: orchestrator\ndescription: "));
        assert!(md.contains("make test"));
        assert!(md.contains("(not configured)"));
    }

    // core-init / Scenario: Init renders without a session
    #[test]
    fn standardized_skill_renders_without_session_values() {
        let md = standardized_for(&[crate::specs::SpecBackendKind::OpenSpec]);
        assert!(
            md.contains(
                crate::specs::SpecBackendKind::OpenSpec
                    .backend()
                    .path_doctrine()
                    .trim()
            )
        );
        assert!(!md.contains("{{GIT_PAW_BROKER_URL}}"));
        assert!(!md.contains("http://"));
        assert!(!md.contains("paw-"));
        assert!(md.contains("{{CHANGE_ID}}"));
        let leftover: Vec<&str> = md
            .match_indices("{{")
            .map(|(i, _)| &md[i..md[i..].find("}}").map_or(md.len(), |e| i + e + 2)])
            .filter(|p| *p != "{{CHANGE_ID}}")
            .collect();
        assert!(
            leftover.is_empty(),
            "unsubstituted placeholders: {leftover:?}"
        );
        // Whether a drive loop runs is a session value: the export never
        // carries the directive region.
        assert!(!md.contains("## Unattended: a drive loop is running"));
    }

    // core-init / Scenario: No spec system renders the doctrine sentinel
    #[test]
    fn standardized_skill_without_spec_system_renders_the_sentinel() {
        assert!(standardized_for(&[]).contains(SPEC_DOCTRINE_NO_BACKEND_SENTINEL));
    }

    // core-init / Scenario: Start re-renders the same bytes for an unchanged
    // config (the renderer half: same inputs, same bytes).
    #[test]
    fn standardized_skill_is_deterministic() {
        let backends = [crate::specs::SpecBackendKind::Markdown];
        assert_eq!(standardized_for(&backends), standardized_for(&backends));
    }

    /// Writes `content` as `<parent>/<dir_name>/SKILL.md` and returns the dir.
    fn skill_dir_with(parent: &Path, dir_name: &str, content: &str) -> PathBuf {
        let dir = parent.join(dir_name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), content).unwrap();
        dir
    }

    // skill-standardized / Scenario: Exported skill passes standardized
    // validation (both exports, rendered the way init writes them)
    #[test]
    fn validator_accepts_both_exported_skills() {
        let tmp = tempfile::tempdir().unwrap();
        let orchestrator = skill_dir_with(tmp.path(), "orchestrator", &standardized_for(&[]));
        assert_eq!(
            validate_skill_dir(&orchestrator).unwrap().name,
            "orchestrator"
        );
        let cli_setup = skill_dir_with(
            tmp.path(),
            "cli-setup",
            &to_skill_md(&resolve_embedded("cli-setup").unwrap()),
        );
        assert_eq!(validate_skill_dir(&cli_setup).unwrap().name, "cli-setup");
    }

    // skill-standardized / Scenario: Missing frontmatter is rejected by the
    // validator
    #[test]
    fn validator_rejects_a_skill_without_frontmatter_naming_the_name_field() {
        let tmp = tempfile::tempdir().unwrap();
        let md = standardized_for(&[]);
        let body = md.splitn(3, "---\n").nth(2).unwrap();
        let dir = skill_dir_with(tmp.path(), "orchestrator", body);
        // The lenient loader still accepts it.
        assert!(
            load_skill_from_directory(&dir, "orchestrator", Source::AgentsStandard)
                .unwrap()
                .is_some()
        );
        let err = validate_skill_dir(&dir).unwrap_err();
        assert!(
            matches!(&err, SkillError::ValidationError { reason, .. } if reason.contains("'name'")),
            "{err}"
        );
    }

    // skill-standardized / Scenario: A name that differs from the directory
    // is rejected
    #[test]
    fn validator_rejects_a_name_that_differs_from_the_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = skill_dir_with(tmp.path(), "supervisor", &standardized_for(&[]));
        let err = validate_skill_dir(&dir).unwrap_err();
        let SkillError::ValidationError { reason, .. } = &err else {
            panic!("expected a validation error, got {err}");
        };
        assert!(
            reason.contains("'name'") && reason.contains("'supervisor'"),
            "{reason}"
        );
    }

    // A frontmatter block missing `description` is rejected naming it.
    #[test]
    fn validator_rejects_a_missing_description() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = skill_dir_with(
            tmp.path(),
            "orchestrator",
            "---\nname: orchestrator\n---\nbody",
        );
        let err = validate_skill_dir(&dir).unwrap_err();
        assert!(err.to_string().contains("'description'"), "{err}");
    }

    // supervisor-launch / Scenario: Session context is rendered to the
    // repo-root sidecar (the content half)
    #[test]
    fn session_context_names_the_session_values_and_points_at_the_skill() {
        let tmpl = resolve_embedded(ORCHESTRATOR_SKILL).unwrap();
        let ctx = orchestrator_session_context(
            &tmpl,
            &crate::domain::SessionName::from_recorded("paw-demo".to_string()),
            "http://127.0.0.1:9311",
            false,
            &crate::config::GovernanceConfig::default(),
        );
        assert!(ctx.contains("`paw-demo`"));
        assert!(ctx.contains("http://127.0.0.1:9311"));
        assert!(ctx.contains(".git-paw/skills/orchestrator/SKILL.md"));
        assert!(ctx.contains(".git-paw/sessions/paw-demo.json"));
        // Short: the procedure lives in the skill, not duplicated here.
        assert!(!ctx.contains("## Orchestrator Skills"));
        assert!(!ctx.contains("Drain the loop's escalations first"));
        assert!(!ctx.contains("{{"));
    }

    // supervisor-launch / Scenario: Unattended context carries the
    // drive-loop directive
    #[test]
    fn unattended_session_context_carries_the_drive_loop_directive() {
        let tmpl = resolve_embedded(ORCHESTRATOR_SKILL).unwrap();
        let ctx = orchestrator_session_context(
            &tmpl,
            &crate::domain::SessionName::from_recorded("paw-demo".to_string()),
            "http://127.0.0.1:9311",
            true,
            &crate::config::GovernanceConfig {
                dod: Some(PathBuf::from("docs/dod.md")),
                ..Default::default()
            },
        );
        let directive = ctx
            .find("## Unattended: a drive loop is running")
            .expect("directive present");
        assert!(ctx.contains("Drain the loop's escalations first"));
        assert!(!ctx.contains(DRIVE_LOOP_REGION_BEGIN));
        assert!(
            !ctx.contains("{{"),
            "every placeholder in the session context is filled in, the drive-loop section's too"
        );
        assert!(ctx.contains(".git-paw/skills/orchestrator/scripts/sweep.sh approve"));
        let governance = ctx
            .find("\n## Governance documents\n")
            .expect("governance follows");
        assert!(governance > directive);
    }

    // 9.9: Unknown skill name returns error
    #[test]
    fn unknown_skill_returns_error() {
        let result = resolve_embedded("nonexistent");
        assert!(
            matches!(result, Err(SkillError::UnknownSkill { ref name }) if name == "nonexistent"),
            "expected UnknownSkill error, got {result:?}"
        );
    }

    // 9.10: {{BRANCH_ID}} is substituted
    #[test]
    fn branch_id_is_substituted() {
        let tmpl = SkillTemplate {
            name: "test".into(),
            content: "agent_id:\"{{BRANCH_ID}}\"".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let output = render(
            &tmpl,
            "feat/http-broker",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert!(output.contains("feat-http-broker"));
        assert!(!output.contains("{{BRANCH_ID}}"));
    }

    // 9.11: {{GIT_PAW_BROKER_URL}} is substituted at render time
    #[test]
    fn broker_url_placeholder_substituted() {
        let tmpl = SkillTemplate {
            name: "test".into(),
            content: "curl {{GIT_PAW_BROKER_URL}}/status".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let output = render(
            &tmpl,
            "feat/x",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert!(output.contains("http://127.0.0.1:9119/status"));
        assert!(!output.contains("{{GIT_PAW_BROKER_URL}}"));
    }

    // 9.12: Slug substitution matches slugify_branch
    #[test]
    fn slug_substitution_matches_slugify_branch() {
        let tmpl = SkillTemplate {
            name: "test".into(),
            content: "id={{BRANCH_ID}}".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let output = render(
            &tmpl,
            "Feature/HTTP_Broker",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        let expected = slugify_branch("Feature/HTTP_Broker");
        assert_eq!(output, format!("id={expected}"));
    }

    // 9.13: Render is deterministic
    #[test]
    fn render_is_deterministic() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let a = render(
            &tmpl,
            "feat/x",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        let b = render(
            &tmpl,
            "feat/x",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert_eq!(a, b);
    }

    // 9.14: Render performs no I/O (resolve then render after "deletion")
    #[test]
    fn render_performs_no_io() {
        let dir = tempfile::tempdir().unwrap();
        let project_dir = dir.path().join("my-project");
        std::fs::create_dir_all(&project_dir).unwrap();

        let skill_dir = project_dir
            .join(".agents")
            .join("skills")
            .join("coordination");
        std::fs::create_dir_all(&skill_dir).unwrap();

        let skill_md_content = "---\nname: coordination\ndescription: Test coordination skill\n---\n\nuser {{BRANCH_ID}}";
        std::fs::write(skill_dir.join("SKILL.md"), skill_md_content).unwrap();

        let tmpl = resolve_from("coordination", &repo_roots(&project_dir)).unwrap();
        assert_eq!(tmpl.source, Source::AgentsStandard);

        // Delete the skill directory — render must still succeed from in-memory content
        std::fs::remove_dir_all(skill_dir).unwrap();
        let output = render(
            &tmpl,
            "feat/x",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert!(output.contains("feat-x"));
    }

    // 9.15: Unknown placeholder survives in output (warning is emitted to stderr)
    #[test]
    fn unknown_placeholder_survives() {
        let tmpl = SkillTemplate {
            name: "test".into(),
            content: "url={{UNKNOWN_THING}}".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let output = render(
            &tmpl,
            "feat/x",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert!(
            output.contains("{{UNKNOWN_THING}}"),
            "unknown placeholder should survive in output"
        );
    }

    // 9.16: No {{...}} remains after rendering the embedded coordination template
    #[test]
    fn no_unknown_placeholders_after_render() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let output = render(
            &tmpl,
            "feat/x",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert!(
            !output.contains("{{"),
            "no double-curly placeholders should remain: {output}"
        );
    }

    // Supervisor skill is reachable as an embedded default
    #[test]
    fn embedded_supervisor_is_reachable() {
        let tmpl = resolve_embedded("supervisor").expect("should resolve supervisor");
        assert_eq!(tmpl.source, Source::Embedded);
        assert!(!tmpl.content.is_empty());
    }

    // Supervisor skill contains role definition
    #[test]
    fn supervisor_skill_contains_role_definition() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(tmpl.content.contains("do NOT write code"));
    }

    // Supervisor skill reads broker status through the helper, not a URL
    #[test]
    fn supervisor_skill_contains_broker_status() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content
                .contains(".git-paw/skills/orchestrator/scripts/sweep.sh status")
        );
        assert!(!tmpl.content.contains("{{GIT_PAW_BROKER_URL}}"));
    }

    // Supervisor skill contains verified and feedback message types
    #[test]
    fn supervisor_skill_contains_verified_and_feedback() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(tmpl.content.contains("agent.verified"));
        assert!(tmpl.content.contains("agent.feedback"));
    }

    /// Returns the substring containing the supervisor skill's `agent.verified`
    /// curl example body (the JSON payload region), used to scope wire-format
    /// assertions to the verified example without picking up other prose.
    fn verified_curl_example_body(content: &str) -> &str {
        let start = content
            .find("\"type\":\"agent.verified\"")
            .expect("supervisor skill should contain an agent.verified curl example");
        let rest = &content[start..];
        let end = rest
            .find("}}'")
            .expect("agent.verified curl example should terminate with the closing payload `}}'`");
        &rest[..end + 3]
    }

    /// Returns the substring containing the supervisor skill's `agent.feedback`
    /// curl example body (the JSON payload region).
    fn feedback_curl_example_body(content: &str) -> &str {
        let start = content
            .find("\"type\":\"agent.feedback\"")
            .expect("supervisor skill should contain an agent.feedback curl example");
        let rest = &content[start..];
        let end = rest
            .find("}}'")
            .expect("agent.feedback curl example should terminate with the closing payload `}}'`");
        &rest[..end + 3]
    }

    #[test]
    fn supervisor_verified_example_uses_correct_payload_fields() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let example = verified_curl_example_body(&tmpl.content);
        assert!(
            example.contains("verified_by"),
            "agent.verified example must use the `verified_by` payload field: {example}"
        );
        assert!(
            example.contains("message"),
            "agent.verified example must use the `message` payload field: {example}"
        );
        for wrong in ["\"target\"", "\"result\"", "\"notes\""] {
            assert!(
                !example.contains(wrong),
                "agent.verified example must not contain the stale field key {wrong}: {example}"
            );
        }
    }

    #[test]
    fn supervisor_feedback_example_uses_correct_payload_fields() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let example = feedback_curl_example_body(&tmpl.content);
        assert!(
            example.contains("\"from\""),
            "agent.feedback example must use the `from` payload field: {example}"
        );
        assert!(
            example.contains("\"errors\""),
            "agent.feedback example must use the `errors` payload field: {example}"
        );
        assert!(
            example.contains('['),
            "agent.feedback example's errors field must be a JSON array (contains `[`): {example}"
        );
        assert!(
            example.contains(']'),
            "agent.feedback example's errors field must be a JSON array (contains `]`): {example}"
        );
        for wrong in ["\"target\"", "\"message\""] {
            assert!(
                !example.contains(wrong),
                "agent.feedback example must not contain the stale field key {wrong}: {example}"
            );
        }
    }

    #[test]
    fn supervisor_examples_clarify_recipient_vs_sender() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();

        // Verified-section clarification (between the verified heading and the
        // feedback heading).
        let verified_start = tmpl
            .content
            .find("### Publish verification outcome")
            .expect("verified heading should be present");
        let feedback_start = tmpl
            .content
            .find("### Publish feedback to a peer agent")
            .expect("feedback heading should be present");
        let verified_section = tmpl.content[verified_start..feedback_start].to_lowercase();
        assert!(
            verified_section.contains("recipient") && verified_section.contains("sender"),
            "verified section should clarify recipient-vs-sender semantics, got: {verified_section}"
        );

        // Feedback-section clarification (between the feedback heading and the
        // next `### ` heading).
        let after_feedback =
            &tmpl.content[feedback_start + "### Publish feedback to a peer agent".len()..];
        let feedback_end_rel = after_feedback
            .find("\n### ")
            .unwrap_or(after_feedback.len());
        let feedback_section = after_feedback[..feedback_end_rel].to_lowercase();
        assert!(
            feedback_section.contains("recipient") && feedback_section.contains("sender"),
            "feedback section should clarify recipient-vs-sender semantics, got: {feedback_section}"
        );

        // Defensive sanity: the words exist somewhere in the document.
        assert!(lowered.contains("recipient"));
        assert!(lowered.contains("sender"));
    }

    #[test]
    fn supervisor_workflow_prose_drops_legacy_verified_fields() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        // Strip whitespace inside the matches so a stray space doesn't hide a
        // regression like `result : "pass"` or `notes : ""`.
        let condensed: String = tmpl
            .content
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(
            !condensed.contains("result:\"pass\""),
            "workflow prose must not reference `result:\"pass\"` as the verified payload"
        );
        assert!(
            !condensed.contains("notes:\"\""),
            "workflow prose must not reference `notes:\"\"` as the verified payload"
        );
    }

    // Supervisor skill contains tmux commands targeting the session name
    #[test]
    fn supervisor_skill_contains_tmux_commands() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(tmpl.content.contains("tmux capture-pane"));
        assert!(tmpl.content.contains("tmux send-keys"));
        // Every tmux target names window 0 of the session the sidecar records.
        assert!(tmpl.content.contains("<session>:0"));
        assert!(!tmpl.content.contains("paw-{{PROJECT_NAME}}"));
    }

    #[test]
    fn supervisor_skill_contains_spec_audit_procedure() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("Spec Audit"),
            "supervisor skill should contain Spec Audit section"
        );
        assert!(
            tmpl.content.contains("{{SPEC_PATH_DOCTRINE}}"),
            "v0.6.0+ supervisor template should embed the SPEC_PATH_DOCTRINE placeholder so spec layout is rendered per backend, not hardcoded"
        );
        assert!(
            tmpl.content.contains("grep"),
            "should instruct to grep for matching tests"
        );
        // When rendered against the OpenSpec backend, the rendered output
        // SHALL still reference the openspec/changes/ path doctrine.
        let rendered = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[crate::specs::SpecBackendKind::OpenSpec],
            CliFamily::Generic,
        );
        assert!(
            rendered.contains("openspec/changes/"),
            "OpenSpec-rendered supervisor skill should reference openspec/changes/ via the SPEC_PATH_DOCTRINE substitution"
        );
    }

    #[test]
    fn supervisor_skill_spec_audit_after_test_before_verified() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let test_pos = tmpl.content.find("Regression check").unwrap_or(0);
        let audit_pos = tmpl.content.find("Spec Audit").unwrap_or(0);
        let verify_pos = tmpl.content.find("Verify or feedback").unwrap_or(0);
        assert!(
            audit_pos > test_pos,
            "spec audit should appear after test/regression check"
        );
        assert!(
            audit_pos < verify_pos,
            "spec audit should appear before verify/feedback"
        );
    }

    // Paste-buffer recovery sub-case under stall detection (prompt-submit-fix).

    #[test]
    fn supervisor_skill_mentions_paste_buffer_recovery() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("paste-buffer") || lowered.contains("paste buffer"),
            "supervisor skill should contain paste-buffer recovery sub-case"
        );
    }

    #[test]
    fn supervisor_skill_mentions_pasted_text_indicator() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("Pasted text"),
            "supervisor skill should mention the Claude Code 'Pasted text' indicator"
        );
    }

    /// Spec scenario "Supervisor skill specifies the corrected recovery
    /// action": the recovery re-sends with `sweep.sh tell`, which clears
    /// (`C-u`), re-types and submits with `Enter`.
    #[test]
    fn supervisor_skill_paste_buffer_recovery_uses_sweep_tell() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let start = tmpl
            .content
            .to_lowercase()
            .find("paste-buffer recovery")
            .or_else(|| tmpl.content.to_lowercase().find("paste buffer recovery"))
            .expect("paste-buffer recovery sub-case heading should be present");
        // Take a window around the heading large enough to cover the
        // recovery example (a couple thousand chars now that the sub-case
        // also references the proactive launch-time sweep).
        let window_end = (start + 2200).min(tmpl.content.len());
        let window = &tmpl.content[start..window_end];
        // The inspect step now goes through `sweep.sh capture <pane>`; the
        // earlier shape `tmux capture-pane …` is still acceptable for
        // historical content. Either form satisfies the inspect contract.
        assert!(
            window.contains(".git-paw/skills/orchestrator/scripts/sweep.sh capture")
                || window.contains("tmux capture-pane"),
            "paste-buffer recovery should reference a pane-capture command (sweep.sh capture or tmux capture-pane)"
        );
        assert!(
            window.contains(".git-paw/skills/orchestrator/scripts/sweep.sh tell"),
            "paste-buffer recovery should re-send with sweep.sh tell"
        );
        assert!(
            !window.contains("tmux send-keys -t"),
            "paste-buffer recovery must not type with raw tmux send-keys"
        );
        assert!(
            window.contains("C-u"),
            "paste-buffer recovery should clear the stale input line with C-u before re-typing"
        );
        assert!(
            window.to_lowercase().contains("re-typ"),
            "paste-buffer recovery should instruct re-typing the intended text after clearing"
        );
        assert!(
            window.contains("Enter"),
            "paste-buffer recovery should specify Enter as the submitting keystroke"
        );
    }

    #[test]
    fn supervisor_skill_mentions_launch_time_sweep() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("launch-time pane sweep")
                || lowered.contains("launch time pane sweep")
                || lowered.contains("launch sweep"),
            "supervisor skill should contain a launch-time pane sweep heading"
        );
    }

    // skill-agent / Scenario: Supervisor skill enumerates the four pane
    // categories.
    #[test]
    fn supervisor_skill_launch_sweep_lists_four_pane_categories() {
        let window = launch_sweep_window();
        assert!(
            window.contains("paste-buffer") || window.contains("paste buffer"),
            "launch sweep should enumerate paste-buffer category"
        );
        assert!(
            window.contains("permission prompt"),
            "launch sweep should enumerate permission-prompt category"
        );
        assert!(
            window.contains("working"),
            "launch sweep should enumerate working category"
        );
        assert!(
            window.contains("idle"),
            "launch sweep should enumerate idle category"
        );
    }

    #[test]
    fn supervisor_skill_paste_buffer_recovery_is_safe_by_default() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        let start = lowered
            .find("paste-buffer recovery")
            .or_else(|| lowered.find("paste buffer recovery"))
            .expect("paste-buffer recovery sub-case heading should be present");
        let window_end = (start + 2200).min(lowered.len());
        let window = &lowered[start..window_end];
        let safe_phrasing =
            window.contains("safe-by-default") || window.contains("safe by default");
        assert!(
            safe_phrasing,
            "paste-buffer recovery should explicitly note the clear-and-retype recovery is safe-by-default"
        );
    }

    /// A lone `Enter` / `C-m` is a proven no-op against a stale input line —
    /// the corrected recovery doctrine (`drive-loop-actuator-robustness`,
    /// GP-15) states this explicitly so a supervisor acting by hand does not
    /// fall back to the disproven single-Enter recovery.
    #[test]
    fn supervisor_skill_states_a_lone_enter_is_a_no_op() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        let start = lowered
            .find("paste-buffer recovery")
            .or_else(|| lowered.find("paste buffer recovery"))
            .expect("paste-buffer recovery sub-case heading should be present");
        let window_end = (start + 2200).min(lowered.len());
        let window = &lowered[start..window_end];
        assert!(
            window.contains("no-op") && (window.contains("enter") || window.contains("c-m")),
            "paste-buffer recovery should state that a lone Enter / C-m is a no-op against a stale input line"
        );
    }

    /// Spec scenario "Supervisor skill instructs proactive paste-buffer
    /// recovery at launch": the paste-buffer recovery sub-case itself (not
    /// just the launch-sweep section it cross-references) states it applies
    /// proactively at launch, with the rationale.
    #[test]
    fn supervisor_skill_paste_buffer_recovery_applies_at_launch() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        let start = lowered
            .find("paste-buffer recovery")
            .or_else(|| lowered.find("paste buffer recovery"))
            .expect("paste-buffer recovery sub-case heading should be present");
        let window_end = (start + 2200).min(lowered.len());
        let window = &lowered[start..window_end];
        assert!(
            window.contains("proactively at launch"),
            "paste-buffer recovery sub-case should state it applies proactively at launch"
        );
        assert!(
            window.contains("stall threshold"),
            "paste-buffer recovery sub-case should explain why it does not wait for the stall threshold"
        );
    }

    // Governance verification sub-step in the supervisor skill (governance-context §5).

    #[test]
    fn supervisor_skill_contains_governance_verification() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("Governance verification"),
            "supervisor skill should contain 'Governance verification' heading"
        );
    }

    #[test]
    fn supervisor_skill_governance_is_substep_of_spec_audit() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        // The procedure and its sub-step live in the spec-audit reference;
        // bounding the search by that section keeps the sub-step inside it.
        let spec_audit = reference_section(&tmpl.content, "references/gates/spec-audit.md");
        let audit_pos = spec_audit
            .find("### Spec Audit Procedure")
            .expect("Spec Audit Procedure heading must exist in the spec-audit reference");
        let gov_pos = spec_audit
            .find("#### Governance verification")
            .expect("Governance verification must exist in the spec-audit reference");
        assert!(
            gov_pos > audit_pos,
            "Governance verification should appear inside Spec Audit Procedure (after its heading)"
        );
        assert!(
            !spec_audit[audit_pos + 1..gov_pos].contains("\n### "),
            "no other subsection may open between the procedure and its governance sub-step"
        );
        assert!(
            !tmpl.content.contains("step 7.5"),
            "Governance verification must not be framed as a separate 'step 7.5' flow step"
        );
    }

    #[test]
    fn supervisor_skill_governance_examples_cover_all_five_docs() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let gov_pos = tmpl
            .content
            .find("Governance verification")
            .expect("Governance verification section must exist");
        // Confine the search to the governance subsection (everything between
        // the heading and the next `### ` top-level subsection or EOF).
        let after = &tmpl.content[gov_pos..];
        let end = after.find("\n### ").unwrap_or(after.len());
        let section = &after[..end];
        for needle in &["DoD", "ADR", "Security", "Test strategy", "Constitution"] {
            assert!(
                section.contains(needle),
                "governance section should mention `{needle}` as a per-doc example, got:\n{section}"
            );
        }
    }

    #[test]
    fn supervisor_skill_governance_findings_via_agent_feedback() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let gov_pos = tmpl
            .content
            .find("Governance verification")
            .expect("Governance verification section must exist");
        let after = &tmpl.content[gov_pos..];
        let end = after.find("\n### ").unwrap_or(after.len());
        let section = &after[..end];
        assert!(
            section.contains("agent.feedback"),
            "governance section must state that findings flow through `agent.feedback`"
        );
    }

    #[test]
    fn supervisor_skill_no_governance_gate_tag() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            !tmpl.content.contains("[governance-gate:"),
            "supervisor skill must not contain the dropped `[governance-gate:<doc>]` tag prefix"
        );
    }

    #[test]
    fn supervisor_skill_no_governance_gates_table() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            !tmpl.content.contains("[governance.gates]"),
            "supervisor skill must not reference the dropped `[governance.gates]` table"
        );
    }

    #[test]
    fn supervisor_skill_no_gating_language() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        // The opsx-role-gating capability legitimately uses the tokens
        // `role-gating` / `role_gating` (a feature name, not the dropped
        // governance-"gating" terminology this test guards against). Strip
        // those tokens before checking so the original intent — no governance
        // "gating"/"blocking" language — still holds.
        let lowered = tmpl
            .content
            .to_lowercase()
            .replace("opsx-role-gating", "")
            .replace("role-gating", "")
            .replace("role_gating", "")
            // "Delegating gates" names the delegation section, not gating.
            .replace("delegating", "");
        assert!(
            !lowered.contains("gating"),
            "supervisor skill must not use the language of 'gating' (outside the opsx role-gating feature name)"
        );
        assert!(
            !lowered.contains("blocking on governance failures"),
            "supervisor skill must not use the language of 'blocking on governance failures'"
        );
    }

    #[test]
    fn supervisor_skill_governance_missing_doc_handling() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let gov_pos = tmpl
            .content
            .find("Governance verification")
            .expect("Governance verification section must exist");
        let after = &tmpl.content[gov_pos..];
        let end = after.find("\n### ").unwrap_or(after.len());
        let section = &after[..end];
        let lowered = section.to_lowercase();
        assert!(
            lowered.contains("missing"),
            "governance section should describe missing-doc handling"
        );
        assert!(
            section.contains("agent.feedback"),
            "missing-doc handling should reference `agent.feedback` errors list"
        );
    }

    #[test]
    fn supervisor_skill_governance_missing_doc_is_not_distinct_failure_type() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let gov_pos = tmpl
            .content
            .find("Governance verification")
            .expect("Governance verification section must exist");
        let after = &tmpl.content[gov_pos..];
        let end = after.find("\n### ").unwrap_or(after.len());
        let section = &after[..end];
        let lowered = section.to_lowercase();
        assert!(
            lowered.contains("not a distinct failure")
                || lowered.contains("not a separate failure")
                || lowered.contains("treat it as a finding"),
            "governance section must state that missing files are findings, not a distinct failure type; got:\n{section}"
        );
    }

    #[test]
    fn supervisor_skill_governance_states_activation_condition() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let gov_pos = tmpl
            .content
            .find("Governance verification")
            .expect("Governance verification section must exist");
        let after = &tmpl.content[gov_pos..];
        let end = after.find("\n### ").unwrap_or(after.len());
        let section = &after[..end];
        let lowered = section.to_lowercase();
        assert!(
            lowered.contains("skip"),
            "governance section must instruct the supervisor to skip the sub-step when the boot prompt has no `## Governance documents` section; got:\n{section}"
        );
        assert!(
            section.contains("## Governance documents"),
            "governance section must reference the boot-prompt heading explicitly as its activation condition; got:\n{section}"
        );
    }

    #[test]
    fn supervisor_skill_governance_examples_state_they_are_illustrative() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let gov_pos = tmpl
            .content
            .find("Governance verification")
            .expect("Governance verification section must exist");
        let after = &tmpl.content[gov_pos..];
        let end = after.find("\n### ").unwrap_or(after.len());
        let section = &after[..end];
        let lowered = section.to_lowercase();
        assert!(
            lowered.contains("illustrative") || lowered.contains("not exhaustive"),
            "governance section must state per-doc examples are illustrative / not exhaustive rubrics; got:\n{section}"
        );
    }

    #[test]
    fn supervisor_skill_governance_states_judgment_per_project_conventions() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let gov_pos = tmpl
            .content
            .find("Governance verification")
            .expect("Governance verification section must exist");
        let after = &tmpl.content[gov_pos..];
        let end = after.find("\n### ").unwrap_or(after.len());
        let section = &after[..end];
        let lowered = section.to_lowercase();
        assert!(
            lowered.contains("judgment"),
            "governance section must state the supervisor applies judgment; got:\n{section}"
        );
        assert!(
            lowered.contains("convention") || lowered.contains("project"),
            "governance section must reference the project's conventions / process when describing judgment; got:\n{section}"
        );
    }

    // === supervisor-stream-timeout-recovery: "Stream-timeout recovery" ===

    /// Returns the body of the "Stream-timeout recovery" section — from
    /// its `### ` heading to the next `### ` top-level subsection or EOF.
    fn stream_timeout_section(content: &str) -> &str {
        let start = content
            .find("### Stream-timeout recovery")
            .expect("supervisor skill must contain the Stream-timeout recovery section");
        let after = &content[start..];
        // skip past this section's own heading before searching for the
        // next top-level `### ` boundary
        let body_offset = "### Stream-timeout recovery".len();
        let end = after[body_offset..]
            .find("\n### ")
            .map_or(after.len(), |i| body_offset + i);
        &after[..end]
    }

    /// `supervisor-stream-timeout-recovery` spec, scenario "Section exists
    /// with the four pieces in recovery order": the heading is present and
    /// the four subsections appear in the documented order.
    #[test]
    fn supervisor_skill_stream_timeout_section_has_four_ordered_pieces() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let section = stream_timeout_section(&tmpl.content);

        let error_shape = section
            .find("error-shape recognition")
            .expect("subsection 1 must name error-shape recognition");
        let checkpoint = section
            .find("pre-action checkpoint")
            .expect("subsection 2 must name the pre-action checkpoint");
        let replay = section
            .find("replay-missing-publishes")
            .expect("subsection 3 must name replay-missing-publishes");
        let confirmation = section
            .find("Confirmation rule")
            .expect("subsection 4 must name the Confirmation rule");

        assert!(
            error_shape < checkpoint && checkpoint < replay && replay < confirmation,
            "the four pieces must appear in recovery order: error-shape recognition, \
             pre-action checkpoint, replay-missing-publishes, confirmation rule"
        );
    }

    /// `Requirement: Error-shape recognition`, scenario "Symptoms are named
    /// generically across CLIs": at least two visible symptom patterns and
    /// no specific CLI's exact error string.
    #[test]
    fn supervisor_skill_stream_timeout_names_two_generic_symptoms() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let section = stream_timeout_section(&tmpl.content);
        let lowered = section.to_lowercase();
        assert!(
            lowered.contains("mid-stream cutoff"),
            "error-shape subsection must name the mid-stream cutoff symptom"
        );
        assert!(
            lowered.contains("transport error") || lowered.contains("stream error"),
            "error-shape subsection must name a transport-error / stream-error symptom"
        );
    }

    /// `Requirement: Pre-action checkpoint via agent.status` (MODIFIED by
    /// broker-helper-full-surface), scenario "Checkpoint shape is documented":
    /// the checkpoint is now emitted via `sweep.sh status-publish --phase
    /// checkpoint` whose `--detail` enumerates the intended targets, NOT a raw
    /// `agent.status` curl. The checkpoint is identified by its `phase`, not a
    /// `status: "checkpoint"` label (the helper shapes `status: "working"`).
    #[test]
    fn supervisor_skill_stream_timeout_documents_checkpoint_shape() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let section = stream_timeout_section(&tmpl.content);
        assert!(
            section.contains("agent.status"),
            "checkpoint subsection must describe an agent.status checkpoint"
        );
        assert!(
            section.contains("sweep.sh status-publish --phase checkpoint"),
            "checkpoint subsection must emit via `sweep.sh status-publish --phase checkpoint`"
        );
        assert!(
            section.contains("intended_targets"),
            "checkpoint detail must enumerate intended_targets"
        );
        assert!(
            !section.contains("\"type\":\"agent.status\""),
            "checkpoint must not emit an agent.status via a raw curl /publish body"
        );
    }

    /// `Requirement: Pre-action checkpoint`, scenario "Checkpoint required
    /// only for multi-publish iterations".
    #[test]
    fn supervisor_skill_stream_timeout_checkpoint_only_for_multi_publish() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let section = stream_timeout_section(&tmpl.content);
        let lowered = section.to_lowercase();
        assert!(
            lowered.contains("more than one"),
            "checkpoint subsection must state it applies only to iterations with \
             more than one intended downstream publish"
        );
        assert!(
            lowered.contains("not to every sweep") || lowered.contains("not every sweep"),
            "checkpoint subsection must clarify it does not apply to every sweep"
        );
    }

    /// `Requirement: Replay-missing-publishes recovery`, scenario
    /// "Per-target poll-then-replay pattern documented".
    #[test]
    fn supervisor_skill_stream_timeout_documents_replay_loop() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let section = stream_timeout_section(&tmpl.content);
        assert!(
            section.contains("sweep.sh events"),
            "replay subsection must read the broker log through `sweep.sh events`"
        );
        let lowered = section.to_lowercase();
        assert!(
            lowered.contains("when you published the checkpoint"),
            "replay subsection must read from the cursor held at the checkpoint"
        );
        assert!(
            lowered.contains("re-publish"),
            "replay subsection must re-publish the missing record"
        );
        assert!(
            lowered.contains("idempotent"),
            "replay subsection must state the replay is idempotent so duplicates are safe"
        );
        assert!(
            lowered.contains("for each"),
            "replay subsection must show a per-target loop"
        );
    }

    /// `Requirement: Confirmation rule`, scenario "Confirmation rule
    /// appears prominently": bold `**` markers around the key sentence
    /// plus a stream-timeout rationale.
    #[test]
    fn supervisor_skill_stream_timeout_confirmation_rule_is_prominent() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let section = stream_timeout_section(&tmpl.content);
        assert!(
            section.contains("**Never advance to the next sub-action"),
            "confirmation rule must be marked prominently with bold (`**`) formatting"
        );
        let lowered = section.to_lowercase();
        assert!(
            lowered.contains("timed out mid-write") || lowered.contains("may have timed out"),
            "confirmation rule must pair with a one-sentence rationale referencing stream-timeout risk"
        );
    }

    /// `Requirement: Recovery learning record`, scenario "Skill prose names
    /// the recovery learning trigger": each recovery emits a
    /// `recovery_cycles` `agent.learning` record with a structured body.
    #[test]
    fn supervisor_skill_stream_timeout_names_recovery_learning_record() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let section = stream_timeout_section(&tmpl.content);
        assert!(
            section.contains("recovery_cycles"),
            "replay subsection must name the recovery_cycles learning category"
        );
        assert!(
            section.contains("agent.learning"),
            "replay subsection must state the recovery emits an agent.learning record"
        );
        for field in [
            "checkpoint_id",
            "intended_targets",
            "replayed_targets",
            "skipped_targets",
        ] {
            assert!(
                section.contains(field),
                "recovery learning body must document the `{field}` field"
            );
        }
    }

    // === learnings-supervisor-observation-channel: tooling_friction + wiring ===

    /// Task 6.1 / spec scenario "`tooling_friction` body shape is documented" +
    /// "`tooling_friction` requires repeated absorption": the embedded
    /// supervisor skill documents the fifth category, its body fields, and the
    /// ≥2-occurrence gate (with the one-off friction forbidden).
    #[test]
    fn supervisor_skill_documents_tooling_friction_category() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let c = &tmpl.content;
        let start = c
            .find("**`tooling_friction`**")
            .expect("supervisor skill must document the tooling_friction category");
        let after = &c[start..];
        // Scope to the tooling_friction block (it is the last qualitative
        // category, before the Dedup discipline subsection).
        let end = after.find("#### Dedup discipline").unwrap_or(after.len());
        let block = &after[..end];
        for field in ["friction", "occurrences", "suggestion"] {
            assert!(
                block.contains(field),
                "tooling_friction block must document the `{field}` body field; block:\n{block}"
            );
        }
        assert!(
            block.contains("at least twice this session"),
            "tooling_friction heuristic must gate on the same friction absorbed at least twice this session; block:\n{block}"
        );
        assert!(
            block.contains("one-off friction"),
            "tooling_friction heuristic must forbid publishing a one-off friction; block:\n{block}"
        );
    }

    /// Task 6.2 / spec "The supervisor skill SHALL NOT hand-roll a raw
    /// `curl …/publish` call to emit `agent.learning`": the skill references
    /// `sweep.sh learn` and contains no raw curl publish envelope for
    /// `agent.learning`.
    #[test]
    fn supervisor_skill_publishes_learnings_via_helper_not_raw_curl() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let c = &tmpl.content;
        assert!(
            c.contains("sweep.sh learn"),
            "supervisor skill must reference the `sweep.sh learn` helper verb"
        );
        assert!(
            !c.contains(r#"{"type":"agent.learning""#),
            "supervisor skill must not hand-roll a raw curl `/publish` envelope for agent.learning"
        );
    }

    /// Task 6.3 / spec scenarios "Continuous sweep section includes a capture
    /// step" + "Wind-down section includes a synthesis pass": the sweep loop's
    /// opportunistic capture step is ordered after prompt relaying and stuck
    /// detection (terminal, non-blocking) and publishes via `sweep.sh learn`;
    /// the wind-down includes a synthesis pass that dedups by each category's
    /// primary identifier.
    #[test]
    fn supervisor_skill_wires_capture_into_sweep_and_winddown() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let c = &tmpl.content;

        // Opportunistic capture step, ordered after prompt relaying
        // (the launch-sweep handling block) and stuck detection.
        let capture = c
            .find("Opportunistic qualitative capture")
            .expect("sweep loop must include an opportunistic qualitative capture step");
        let approve = c
            .find("**Handling a permission prompt:**")
            .expect("sweep loop must relay permission prompts");
        let stuck = c
            .find("**Stall detection**")
            .expect("sweep loop must run stuck detection");
        assert!(
            capture > approve && capture > stuck,
            "capture step must be ordered after approval clearing and stuck detection"
        );
        let cap_window = &c[capture..(capture + 1000).min(c.len())];
        assert!(
            cap_window.contains("terminal") && cap_window.contains("non-blocking"),
            "capture step must be described as terminal and non-blocking; window:\n{cap_window}"
        );
        assert!(
            cap_window.contains("sweep.sh learn"),
            "capture step must publish via sweep.sh learn; window:\n{cap_window}"
        );

        // Session-end synthesis pass with dedup-by-primary-identifier wording.
        let synth = c
            .find("session-end synthesis pass")
            .expect("wind-down must include a session-end synthesis pass");
        let synth_window = &c[synth..(synth + 900).min(c.len())];
        assert!(
            synth_window.contains("sweep.sh learn"),
            "synthesis pass must publish via sweep.sh learn; window:\n{synth_window}"
        );
        assert!(
            synth_window.contains("primary identifier"),
            "synthesis pass must dedup against in-session records by each category's primary identifier; window:\n{synth_window}"
        );
    }

    // -----------------------------------------------------------------
    // render_spec_path_doctrine (lang-agnostic-skills)
    // -----------------------------------------------------------------

    #[test]
    fn spec_doctrine_empty_backends_renders_sentinel() {
        let out = render_spec_path_doctrine(&[]);
        assert!(
            out.contains("no spec backend"),
            "empty backend slice should render the sentinel; got: {out}"
        );
    }

    #[test]
    fn spec_doctrine_openspec_references_openspec_paths_and_workflow() {
        use crate::specs::SpecBackendKind;
        let out = render_spec_path_doctrine(&[SpecBackendKind::OpenSpec]);
        assert!(
            out.contains("openspec/changes/"),
            "OpenSpec doctrine should name the openspec/changes/ path; got: {out}"
        );
        assert!(
            out.contains("openspec validate"),
            "OpenSpec doctrine should reference the openspec validate workflow; got: {out}"
        );
    }

    #[test]
    fn spec_doctrine_speckit_references_specs_paths_and_checklist() {
        use crate::specs::SpecBackendKind;
        let out = render_spec_path_doctrine(&[SpecBackendKind::SpecKit]);
        assert!(
            out.contains("`specs/<feature>/") && !out.contains(".specify/specs/"),
            "Spec Kit doctrine should name the specs/ path; got: {out}"
        );
        assert!(
            out.to_lowercase().contains("checklist"),
            "Spec Kit doctrine should reference the checklist convention; got: {out}"
        );
        assert!(
            !out.contains("openspec/changes/"),
            "Spec Kit doctrine must not direct the worker to the nonexistent openspec/changes/ path; got: {out}"
        );
    }

    #[test]
    fn spec_doctrine_markdown_references_paw_status_frontmatter() {
        use crate::specs::SpecBackendKind;
        let out = render_spec_path_doctrine(&[SpecBackendKind::Markdown]);
        assert!(
            out.contains("paw_status: pending"),
            "Markdown doctrine should reference paw_status: pending; got: {out}"
        );
    }

    #[test]
    fn spec_doctrine_multi_backend_lists_each_present_backend() {
        use crate::specs::SpecBackendKind;
        let out = render_spec_path_doctrine(&[
            SpecBackendKind::OpenSpec,
            SpecBackendKind::SpecKit,
            SpecBackendKind::Markdown,
        ]);
        assert!(
            out.contains("openspec/changes/"),
            "multi-backend doctrine should mention OpenSpec; got:\n{out}"
        );
        assert!(
            out.contains("Spec Kit specs live under `specs/"),
            "multi-backend doctrine should mention Spec Kit; got:\n{out}"
        );
        assert!(
            out.contains("paw_status: pending"),
            "multi-backend doctrine should mention Markdown; got:\n{out}"
        );
        assert!(
            out.contains("spans multiple"),
            "multi-backend doctrine should introduce the multi-backend session shape; got:\n{out}"
        );
    }

    #[test]
    fn spec_doctrine_dedupes_repeated_backends() {
        use crate::specs::SpecBackendKind;
        let out = render_spec_path_doctrine(&[
            SpecBackendKind::OpenSpec,
            SpecBackendKind::OpenSpec,
            SpecBackendKind::OpenSpec,
        ]);
        // A single backend (even repeated) renders the single-backend
        // sentence shape, not the multi-backend intro.
        assert!(
            !out.contains("spans multiple"),
            "duplicate backends must collapse to the single-backend shape; got:\n{out}"
        );
    }

    // -----------------------------------------------------------------
    // render() new placeholder substitutions (lang-agnostic-skills)
    // -----------------------------------------------------------------

    #[test]
    fn render_doc_tool_command_substitutes_from_gates() {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "Run {{DOC_TOOL_COMMAND}} for API docs.".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let gates = GateCommands {
            doc_tool_command: Some("sphinx-build -W docs docs/_build"),
            ..Default::default()
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &gates,
            &[],
            CliFamily::Generic,
        );
        assert_eq!(output, "Run sphinx-build -W docs docs/_build for API docs.");
        assert!(!output.contains("{{DOC_TOOL_COMMAND}}"));
    }

    #[test]
    fn render_doc_tool_command_empty_when_unset() {
        // Unlike the other gate placeholders, DOC_TOOL_COMMAND renders as
        // an empty string when None — the supervisor template is authored
        // to surround the placeholder with prose that reads naturally
        // even when empty (per D5 of the design).
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "API doc tool: `{{DOC_TOOL_COMMAND}}`".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert_eq!(output, "API doc tool: ``");
        assert!(!output.contains("(not configured)"));
    }

    #[test]
    fn render_spec_path_doctrine_placeholder_substitutes_per_backend() {
        use crate::specs::SpecBackendKind;
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "Spec layout: {{SPEC_PATH_DOCTRINE}}".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let openspec_output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[SpecBackendKind::OpenSpec],
            CliFamily::Generic,
        );
        assert!(openspec_output.contains("openspec/changes/"));
        assert!(!openspec_output.contains("{{SPEC_PATH_DOCTRINE}}"));

        let speckit_output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[SpecBackendKind::SpecKit],
            CliFamily::Generic,
        );
        assert!(speckit_output.contains("`specs/<feature>/"));
    }

    #[test]
    fn render_spec_path_doctrine_empty_renders_sentinel() {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "{{SPEC_PATH_DOCTRINE}}".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert!(output.contains("no spec backend"));
    }

    // governance_section_paths renderer (governance-context §1, §3).

    #[test]
    fn governance_section_empty_when_all_paths_none() {
        let out = governance_section_paths(None, None, None, None, None);
        assert!(
            out.is_empty(),
            "governance_section_paths should return empty string when all paths are None, got: {out:?}"
        );
    }

    #[test]
    fn governance_section_one_path_only_dod() {
        let dod = Path::new("docs/dod.md");
        let out = governance_section_paths(None, None, None, Some(dod), None);
        assert!(
            out.contains("## Governance documents"),
            "section should include the canonical heading, got:\n{out}"
        );
        assert!(
            out.contains("- dod: docs/dod.md"),
            "section should include the dod bullet, got:\n{out}"
        );
        for unset in [
            "- adr:",
            "- test_strategy:",
            "- security:",
            "- constitution:",
        ] {
            assert!(
                !out.contains(unset),
                "section should not mention `{unset}` when its path is None, got:\n{out}"
            );
        }
    }

    #[test]
    fn governance_section_lists_all_five_in_canonical_order() {
        let adr = Path::new("docs/adr/");
        let test_strategy = Path::new("docs/test-strategy.md");
        let security = Path::new("docs/security.md");
        let dod = Path::new("docs/dod.md");
        let constitution = Path::new("docs/constitution.md");
        let out = governance_section_paths(
            Some(adr),
            Some(test_strategy),
            Some(security),
            Some(dod),
            Some(constitution),
        );

        let order = [
            "- adr: docs/adr/",
            "- test_strategy: docs/test-strategy.md",
            "- security: docs/security.md",
            "- dod: docs/dod.md",
            "- constitution: docs/constitution.md",
        ];
        let mut last_pos = 0usize;
        for bullet in order {
            let idx = out
                .find(bullet)
                .unwrap_or_else(|| panic!("bullet `{bullet}` not found in:\n{out}"));
            assert!(
                idx >= last_pos,
                "bullets must appear in canonical adr -> test_strategy -> security -> dod -> constitution order; `{bullet}` came before a previous bullet in:\n{out}"
            );
            last_pos = idx;
        }
    }

    #[test]
    fn governance_section_has_no_gates_text() {
        let out = governance_section_paths(
            Some(Path::new("docs/adr/")),
            Some(Path::new("docs/test-strategy.md")),
            Some(Path::new("docs/security.md")),
            Some(Path::new("docs/dod.md")),
            Some(Path::new("docs/constitution.md")),
        );
        let lowered = out.to_lowercase();
        assert!(
            !lowered.contains("gated docs"),
            "section should not contain a 'Gated docs' line, got:\n{out}"
        );
        assert!(
            !lowered.contains("governance gates"),
            "section should not contain a 'Governance gates' sub-section, got:\n{out}"
        );
        assert!(
            !out.contains("[governance.gates]"),
            "section should not reference the dropped [governance.gates] table, got:\n{out}"
        );
        assert!(
            !out.contains("[governance-gate:"),
            "section should not introduce the dropped [governance-gate:<doc>] tag, got:\n{out}"
        );
    }

    #[test]
    fn governance_section_has_preamble_line() {
        let out = governance_section_paths(None, None, None, Some(Path::new("docs/dod.md")), None);
        let preamble = "The orchestrator consults these documents during spec audit.";
        assert!(
            out.contains(preamble),
            "section should include the preamble line; got:\n{out}"
        );
        // Preamble must come before bullets and after the heading.
        let heading_pos = out.find("## Governance documents").unwrap();
        let preamble_pos = out.find(preamble).unwrap();
        let bullet_pos = out.find("- dod:").unwrap();
        assert!(
            heading_pos < preamble_pos && preamble_pos < bullet_pos,
            "section layout should be heading -> preamble -> bullets; got:\n{out}"
        );
    }

    // {{PROJECT_NAME}} is substituted by render
    #[test]
    fn project_name_is_substituted() {
        let tmpl = SkillTemplate {
            name: "test".into(),
            content: "session=paw-{{PROJECT_NAME}}".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let output = render(
            &tmpl,
            "feat/x",
            "http://127.0.0.1:9119",
            "my-app",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert!(output.contains("paw-my-app"));
        assert!(!output.contains("{{PROJECT_NAME}}"));
    }

    // Both BRANCH_ID and PROJECT_NAME substituted in the same template
    #[test]
    fn branch_id_and_project_name_both_substituted() {
        let tmpl = SkillTemplate {
            name: "test".into(),
            content: "agent={{BRANCH_ID}} session=paw-{{PROJECT_NAME}}".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let output = render(
            &tmpl,
            "feat/http-broker",
            "url",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert!(output.contains("feat-http-broker"));
        assert!(output.contains("paw-git-paw"));
        assert!(!output.contains("{{BRANCH_ID}}"));
        assert!(!output.contains("{{PROJECT_NAME}}"));
    }

    // Standardized skill format is detected and loaded
    #[test]
    fn standardized_skill_format_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let project_dir = dir.path().join("my-project");
        std::fs::create_dir_all(&project_dir).unwrap();

        let skill_dir = project_dir
            .join(".agents")
            .join("skills")
            .join("test-standardized");
        std::fs::create_dir_all(&skill_dir).unwrap();

        let skill_md_content = "---\nname: test-standardized\ndescription: A test standardized skill\n---\n\nThis is the skill content with {{BRANCH_ID}} placeholder.";
        std::fs::write(skill_dir.join("SKILL.md"), skill_md_content).unwrap();

        let tmpl =
            resolve_from("test-standardized", &repo_roots(&project_dir)).expect("should resolve");
        assert_eq!(tmpl.format, SkillFormat::Standardized);
        assert!(tmpl.content.contains("This is the skill content"));
        assert!(tmpl.content.contains("{{BRANCH_ID}}"));
        assert!(tmpl.metadata.is_some());
        let metadata = tmpl.metadata.as_ref().unwrap();
        assert_eq!(metadata.name, "test-standardized");
        assert_eq!(metadata.description, "A test standardized skill");
    }

    // Standardized skill with resources loads resource paths
    #[test]
    fn standardized_skill_with_resources_loads_paths() {
        let dir = tempfile::tempdir().unwrap();
        let skills_parent_dir = dir.path().join("git-paw").join("agent-skills");
        let specific_skill_dir = skills_parent_dir.join("test-with-resources");
        std::fs::create_dir_all(&specific_skill_dir).unwrap();

        // Create skill directory structure
        std::fs::create_dir_all(specific_skill_dir.join("scripts")).unwrap();
        std::fs::create_dir_all(specific_skill_dir.join("references")).unwrap();
        std::fs::create_dir_all(specific_skill_dir.join("assets")).unwrap();

        let skill_md_content = "---\nname: test-with-resources\ndescription: Skill with resources\n---\n\nMain content here.";
        std::fs::write(specific_skill_dir.join("SKILL.md"), skill_md_content).unwrap();

        let tmpl =
            resolve_from("test-with-resources", &user_roots(dir.path())).expect("should resolve");
        assert_eq!(tmpl.format, SkillFormat::Standardized);
        assert!(tmpl.resource_paths.is_some());
        let resource_paths = tmpl.resource_paths.as_ref().unwrap();
        assert_eq!(resource_paths.len(), 3);
        assert!(resource_paths.iter().any(|p| p.ends_with("scripts")));
        assert!(resource_paths.iter().any(|p| p.ends_with("references")));
        assert!(resource_paths.iter().any(|p| p.ends_with("assets")));
    }

    // Standard location (.agents/skills/) loading
    #[test]
    fn standard_location_loading() {
        let temp_dir = tempfile::tempdir().unwrap();
        let project_dir = temp_dir.path().join("my-project");
        std::fs::create_dir_all(&project_dir).unwrap();

        // Create skill in standard location
        let standard_skill_dir = project_dir
            .join(".agents")
            .join("skills")
            .join("test-skill");
        std::fs::create_dir_all(&standard_skill_dir).unwrap();
        let standard_content = "---\nname: test-skill\ndescription: Standard location skill\n---\n\nContent from .agents/skills/";
        std::fs::write(standard_skill_dir.join("SKILL.md"), standard_content).unwrap();

        let tmpl = resolve_from("test-skill", &repo_roots(&project_dir)).expect("should resolve");

        // Should load from standard location
        assert_eq!(tmpl.source, Source::AgentsStandard);
        assert!(tmpl.content.contains("Content from .agents/skills/"));
    }

    // Standardized skill metadata placeholders are substituted
    #[test]
    fn standardized_skill_metadata_placeholders_are_substituted() {
        let metadata = StandardizedSkillMetadata {
            name: "test-skill".to_string(),
            description: "Test description".to_string(),
            license: None,
            compatibility: None,
            metadata: None,
        };

        let tmpl = SkillTemplate {
            name: "test".into(),
            content: "Name: {{SKILL_NAME}}, Desc: {{SKILL_DESCRIPTION}}".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: Some(metadata),
            resource_paths: None,
            origin_path: None,
        };

        let output = render(
            &tmpl,
            "feat/x",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert!(output.contains("Name: test-skill, Desc: Test description"));
        assert!(!output.contains("{{SKILL_NAME}}"));
        assert!(!output.contains("{{SKILL_DESCRIPTION}}"));
    }

    #[test]
    fn test_command_placeholder_substitutes_when_set() {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "Run `{{TEST_COMMAND}}` after each merge.".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands {
                test_command: Some("just check"),
                ..Default::default()
            },
            &[],
            CliFamily::Generic,
        );
        assert_eq!(output, "Run `just check` after each merge.");
        assert!(!output.contains("{{TEST_COMMAND}}"));
    }

    #[test]
    fn test_command_placeholder_falls_back_when_unset() {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "Baseline: {{TEST_COMMAND}}".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert_eq!(output, "Baseline: (not configured)");
        assert!(!output.contains("{{TEST_COMMAND}}"));
    }

    #[test]
    fn supervisor_template_no_unsubstituted_placeholders_when_test_command_set() {
        // Regression: rendering the embedded supervisor skill with a configured
        // test_command must NOT leave {{TEST_COMMAND}} in the output. Captured
        // during a live dogfood run that produced the warning
        // "unsubstituted placeholder {{TEST_COMMAND}} in skill 'supervisor'".
        //
        // `{{CHANGE_ID}}` is a per-invocation placeholder (substituted by the
        // supervisor agent, not by render) and is therefore expected to
        // survive a render pass.
        let tmpl = resolve_embedded("supervisor").expect("supervisor skill resolves");
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands {
                test_command: Some("just check"),
                ..Default::default()
            },
            &[],
            CliFamily::Generic,
        );
        assert!(
            !output.contains("{{TEST_COMMAND}}"),
            "supervisor template still contains a literal {{TEST_COMMAND}} after render"
        );
        let remaining: String = output.replace("{{CHANGE_ID}}", "").chars().collect();
        assert!(
            !remaining.contains("{{"),
            "supervisor template has unsubstituted {{...}} placeholder (other than {{CHANGE_ID}}) after render"
        );
    }

    // --- Gate-command placeholder substitution (supervisor-gate-templating-v0-5-x) ---

    /// Helper: render `template` with all gate placeholders set to the same
    /// `Some(value)` or all `None`.
    fn render_with_gates_uniform(template: &str, value: Option<&str>) -> String {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: template.into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let gates = GateCommands {
            test_command: value,
            lint_command: value,
            build_command: value,
            doc_build_command: value,
            spec_validate_command: value,
            fmt_check_command: value,
            security_audit_command: value,
            doc_tool_command: value,
        };
        render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &gates,
            &[],
            CliFamily::Generic,
        )
    }

    #[test]
    fn render_test_command_placeholder_substitutes_from_config() {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "Run {{TEST_COMMAND}}.".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let gates = GateCommands {
            test_command: Some("just check"),
            ..Default::default()
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &gates,
            &[],
            CliFamily::Generic,
        );
        assert!(
            output.contains("Run just check."),
            "expected 'Run just check.' in: {output}"
        );
    }

    #[test]
    fn render_test_command_placeholder_none_renders_not_configured() {
        let output = render_with_gates_uniform("Run {{TEST_COMMAND}}.", None);
        assert!(
            output.contains("Run (not configured)."),
            "expected 'Run (not configured).' in: {output}"
        );
    }

    #[test]
    fn render_lint_command_placeholder_substitutes_and_none_fallback() {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "Run {{LINT_COMMAND}}.".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let gates = GateCommands {
            lint_command: Some("cargo clippy -- -D warnings"),
            ..Default::default()
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &gates,
            &[],
            CliFamily::Generic,
        );
        assert!(
            output.contains("Run cargo clippy -- -D warnings."),
            "expected substitution in: {output}"
        );

        let none_output = render_with_gates_uniform("Run {{LINT_COMMAND}}.", None);
        assert!(
            none_output.contains("Run (not configured)."),
            "expected '(not configured)' fallback in: {none_output}"
        );
    }

    #[test]
    fn render_build_command_placeholder_substitutes_and_none_fallback() {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "Run {{BUILD_COMMAND}}.".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let gates = GateCommands {
            build_command: Some("cargo build"),
            ..Default::default()
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &gates,
            &[],
            CliFamily::Generic,
        );
        assert!(output.contains("Run cargo build."), "got: {output}");

        let none_output = render_with_gates_uniform("Run {{BUILD_COMMAND}}.", None);
        assert!(
            none_output.contains("Run (not configured)."),
            "got: {none_output}"
        );
    }

    #[test]
    fn render_doc_build_command_placeholder_substitutes_and_none_fallback() {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "Run {{DOC_BUILD_COMMAND}}.".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let gates = GateCommands {
            doc_build_command: Some("mdbook build docs/"),
            ..Default::default()
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &gates,
            &[],
            CliFamily::Generic,
        );
        assert!(output.contains("Run mdbook build docs/."), "got: {output}");

        let none_output = render_with_gates_uniform("Run {{DOC_BUILD_COMMAND}}.", None);
        assert!(
            none_output.contains("Run (not configured)."),
            "got: {none_output}"
        );
    }

    #[test]
    fn render_spec_validate_command_placeholder_substitutes_and_none_fallback() {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "Run {{SPEC_VALIDATE_COMMAND}}.".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let gates = GateCommands {
            spec_validate_command: Some("openspec validate {{CHANGE_ID}} --strict"),
            ..Default::default()
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &gates,
            &[],
            CliFamily::Generic,
        );
        assert!(
            output.contains("Run openspec validate {{CHANGE_ID}} --strict."),
            "got: {output}"
        );

        let none_output = render_with_gates_uniform("Run {{SPEC_VALIDATE_COMMAND}}.", None);
        assert!(
            none_output.contains("Run (not configured)."),
            "got: {none_output}"
        );
    }

    #[test]
    fn render_fmt_check_command_placeholder_substitutes_and_none_fallback() {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "Run {{FMT_CHECK_COMMAND}}.".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let gates = GateCommands {
            fmt_check_command: Some("cargo fmt --check"),
            ..Default::default()
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &gates,
            &[],
            CliFamily::Generic,
        );
        assert!(output.contains("Run cargo fmt --check."), "got: {output}");

        let none_output = render_with_gates_uniform("Run {{FMT_CHECK_COMMAND}}.", None);
        assert!(
            none_output.contains("Run (not configured)."),
            "got: {none_output}"
        );
    }

    #[test]
    fn render_security_audit_command_placeholder_substitutes_and_none_fallback() {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "Run {{SECURITY_AUDIT_COMMAND}}.".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let gates = GateCommands {
            security_audit_command: Some("cargo audit"),
            ..Default::default()
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &gates,
            &[],
            CliFamily::Generic,
        );
        assert!(output.contains("Run cargo audit."), "got: {output}");

        let none_output = render_with_gates_uniform("Run {{SECURITY_AUDIT_COMMAND}}.", None);
        assert!(
            none_output.contains("Run (not configured)."),
            "got: {none_output}"
        );
    }

    #[test]
    fn supervisor_skill_renders_with_all_six_gate_placeholders_set() {
        // With distinct Some("CMD-N") values, the rendered supervisor skill
        // contains each CMD-N value (proving the gate prose references the
        // placeholders, not hardcoded git-paw commands).
        let tmpl = resolve_embedded("supervisor").expect("supervisor skill resolves");
        let gates = GateCommands {
            test_command: Some("CMD-TEST"),
            lint_command: Some("CMD-LINT"),
            build_command: Some("CMD-BUILD"),
            doc_build_command: Some("CMD-DOC"),
            spec_validate_command: Some("CMD-SPEC"),
            fmt_check_command: Some("CMD-FMT"),
            security_audit_command: Some("CMD-SEC"),
            doc_tool_command: Some("CMD-DOCTOOL"),
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &gates,
            &[],
            CliFamily::Generic,
        );
        for needle in [
            "CMD-TEST",
            "CMD-LINT",
            "CMD-BUILD",
            "CMD-DOC",
            "CMD-SPEC",
            "CMD-FMT",
            "CMD-SEC",
        ] {
            assert!(
                output.contains(needle),
                "rendered supervisor skill should contain '{needle}'; not found"
            );
        }
    }

    #[test]
    fn supervisor_skill_renders_not_configured_in_each_gate_when_none() {
        // With all placeholders None, every gate section in the rendered
        // skill must show '(not configured)' so the supervisor agent can
        // recognise the gate as having no tooling-aided phase.
        let tmpl = resolve_embedded("supervisor").expect("supervisor skill resolves");
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );

        // Gate 1 (Testing) section.
        let testing_start = output.find("**Testing**").expect("Testing gate present");
        let testing_end = output[testing_start..]
            .find("**Regression analysis**")
            .map(|p| testing_start + p)
            .expect("Regression follows Testing");
        let testing_section = &output[testing_start..testing_end];
        assert!(
            testing_section.contains("(not configured)"),
            "Testing gate should render '(not configured)' when gate fields are None; got:\n{testing_section}"
        );

        // Gate 3 (Spec audit).
        let spec_start = output.find("**Spec audit**").expect("Spec audit present");
        let spec_end = output[spec_start..]
            .find("**Doc audit**")
            .map(|p| spec_start + p)
            .expect("Doc audit follows Spec audit");
        let spec_section = &output[spec_start..spec_end];
        assert!(
            spec_section.contains("(not configured)"),
            "Spec audit gate should render '(not configured)' when None; got:\n{spec_section}"
        );

        // Gate 4 (Doc audit).
        let doc_start = output.find("**Doc audit**").expect("Doc audit present");
        let doc_end = output[doc_start..]
            .find("**Security audit**")
            .map(|p| doc_start + p)
            .expect("Security audit follows Doc audit");
        let doc_section = &output[doc_start..doc_end];
        assert!(
            doc_section.contains("(not configured)"),
            "Doc audit gate should render '(not configured)' when None; got:\n{doc_section}"
        );

        // Gate 5 (Security audit).
        let security_start = output
            .find("**Security audit**")
            .expect("Security audit present");
        let security_end = output[security_start..]
            .find("**Verify or feedback**")
            .map(|p| security_start + p)
            .expect("Verify-or-feedback follows Security audit");
        let security_section = &output[security_start..security_end];
        assert!(
            security_section.contains("(not configured)"),
            "Security audit gate should render '(not configured)' when None; got:\n{security_section}"
        );
    }

    /// Pre-render audit: the embedded supervisor template must not hardcode
    /// `just check`, `cargo test`, `cargo clippy`, `cargo audit`,
    /// `cargo fmt --check`, `mdbook build`, or `openspec validate` in its
    /// gate prose. Matches inside fenced code blocks demonstrating example
    /// config values (e.g. `# test_command = "just check"`) are tolerated:
    /// the audit windows are the §4-§7 gate-prose paragraphs only.
    #[test]
    fn supervisor_template_gate_prose_has_no_hardcoded_git_paw_commands() {
        let tmpl = resolve_embedded("supervisor").expect("supervisor skill resolves");
        let content = &tmpl.content;
        let start = content
            .find("Steps 4-7 below are the **five first-class verification gates**")
            .expect("five-gate intro present");
        let end = content
            .find("### Spec Audit Procedure")
            .expect("Spec Audit Procedure heading present");
        let gate_prose = &content[start..end];
        for needle in [
            "just check",
            "cargo test",
            "cargo clippy",
            "cargo audit",
            "cargo fmt --check",
            "mdbook build",
        ] {
            // The §7 agent.feedback example body intentionally contains the
            // string `cargo test failed: ...` as an illustration of error
            // reporting. The example may be written either with brackets
            // (`[testing] cargo test failed`, the historical wire-format
            // shape) or via the helper invocation
            // (`feedback-gate ... testing "cargo test failed`, the v0.5.0
            // helper-call shape). We allow both.
            if needle == "cargo test"
                && (gate_prose.contains("[testing] cargo test failed")
                    || gate_prose.contains("testing \"cargo test failed"))
            {
                let cleaned = gate_prose.replace("cargo test failed", "<failure>");
                assert!(
                    !cleaned.contains("cargo test"),
                    "gate prose must not contain hardcoded 'cargo test' outside the §7 example"
                );
                continue;
            }
            assert!(
                !gate_prose.contains(needle),
                "gate prose must not contain hardcoded '{needle}'; replace with the matching placeholder"
            );
        }
    }

    #[test]
    fn render_change_id_placeholder_passes_through() {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "Run {{SPEC_VALIDATE_COMMAND}}.".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let gates = GateCommands {
            spec_validate_command: Some("openspec validate {{CHANGE_ID}} --strict"),
            ..Default::default()
        };
        let output = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &gates,
            &[],
            CliFamily::Generic,
        );
        assert!(
            output.contains("Run openspec validate {{CHANGE_ID}} --strict."),
            "outer placeholder substituted but inner {{CHANGE_ID}} preserved; got: {output}"
        );
        assert!(
            output.contains("{{CHANGE_ID}}"),
            "{{CHANGE_ID}} must survive verbatim (not substituted at render time); got: {output}"
        );
    }

    // Invalid standardized skill frontmatter returns validation error
    #[test]
    fn invalid_standardized_skill_frontmatter_returns_error() {
        let dir = tempfile::tempdir().unwrap();
        let project_dir = dir.path().join("my-project");
        std::fs::create_dir_all(&project_dir).unwrap();

        let skill_dir = project_dir
            .join(".agents")
            .join("skills")
            .join("invalid-skill");
        std::fs::create_dir_all(&skill_dir).unwrap();

        // Missing required 'description' field
        let skill_md_content = "---\nname: invalid-skill\n---\n\nContent here.";
        std::fs::write(skill_dir.join("SKILL.md"), skill_md_content).unwrap();

        let result = resolve_from("invalid-skill", &repo_roots(&project_dir));
        assert!(matches!(result, Err(SkillError::ValidationError { .. })));
    }

    // Corpus parity (drop-serde-yaml 4.1): every embedded skill, every
    // repository SKILL.md, and every hand-written edge-case fixture must
    // parse to exactly the values frozen from the old serde_yaml-based
    // parser in tests/fixtures/skill_frontmatter_expected.json.
    #[test]
    fn frontmatter_corpus_matches_frozen_serde_yaml_parity() {
        // Resolved against CARGO_MANIFEST_DIR, not the process CWD.
        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let expected_json = std::fs::read_to_string(
            repo_root.join("tests/fixtures/skill_frontmatter_expected.json"),
        )
        .expect("fixture JSON must exist");
        let expected: serde_json::Value =
            serde_json::from_str(&expected_json).expect("fixture JSON must parse");
        let entries = expected["entries"]
            .as_array()
            .expect("fixture JSON must have an entries array");
        assert!(!entries.is_empty(), "corpus must not be empty");

        for entry in entries {
            let source = entry["source"].as_str().expect("entry must have a source");
            let content = std::fs::read_to_string(repo_root.join(source))
                .unwrap_or_else(|e| panic!("reading {source}: {e}"));
            let (metadata, _) = parse_standardized_metadata(&content)
                .unwrap_or_else(|e| panic!("parsing {source}: {e}"));
            let metadata = metadata.unwrap_or_else(|| panic!("expected metadata for {source}"));

            assert_eq!(
                metadata.name,
                entry["name"].as_str().unwrap(),
                "name mismatch for {source}"
            );
            assert_eq!(
                metadata.description,
                entry["description"].as_str().unwrap(),
                "description mismatch for {source}"
            );
            assert_eq!(
                metadata.license.as_deref(),
                entry["license"].as_str(),
                "license mismatch for {source}"
            );
            assert_eq!(
                metadata.compatibility.as_deref(),
                entry["compatibility"].as_str(),
                "compatibility mismatch for {source}"
            );
            let expected_metadata = entry
                .get("metadata")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            let actual_metadata = metadata.metadata.unwrap_or(serde_json::Value::Null);
            assert_eq!(
                actual_metadata, expected_metadata,
                "metadata mismatch for {source}"
            );
        }
    }

    // Rejection naming the field (drop-serde-yaml 4.2), exercised through
    // the public parse_standardized_metadata surface so the assertion pins
    // the actual SkillError::ValidationError a caller sees, not just the
    // internal skill_frontmatter::UnsupportedConstruct.
    #[test]
    fn unsupported_constructs_reject_naming_the_field_in_skill_error() {
        for (content, expected_field) in [
            (
                "---\nname: n\ndescription: d\nmetadata: { a: 1 }\n---\n",
                "metadata",
            ),
            (
                "---\nname: n\ndescription: d\nmetadata:\n  foo:\n    bar: baz\n---\n",
                "metadata",
            ),
            ("---\nname: n\ndescription: &anchor d\n---\n", "description"),
            ("---\nname: n\ndescription: *alias\n---\n", "description"),
            ("---\nname: n\ndescription: !!str d\n---\n", "description"),
            ("---\nname: n\ndescription: [a, b]\n---\n", "description"),
        ] {
            let err = parse_standardized_metadata(content).expect_err(content);
            let SkillError::ValidationError { reason, .. } = err else {
                panic!("expected ValidationError for {content}, got {err:?}");
            };
            assert!(
                reason.contains(expected_field),
                "reason {reason:?} does not name field {expected_field} for input {content}"
            );
        }
    }

    // 9.17: SkillTemplate is cloneable
    #[test]
    fn skill_template_is_cloneable() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let cloned = tmpl.clone();
        assert_eq!(tmpl.name, cloned.name);
        assert_eq!(tmpl.content, cloned.content);
        assert_eq!(tmpl.source, cloned.source);
    }

    // boot-block / Scenario: Unattended orchestrator context announces the
    // drive loop — the directive says a loop records escalations on the
    // broker, that no component approves them, and that the orchestrator
    // relays each one to the human.
    #[test]
    fn drive_loop_directive_present_when_unattended() {
        let input = format!(
            "BASE SKILL\n{DRIVE_LOOP_REGION_BEGIN}\na drive loop is running, it approves \
             nothing, Drain the loop's escalations, relay each one to the human\
             \n{DRIVE_LOOP_REGION_END}\nTAIL"
        );
        let out = with_drive_loop_directive(&input, true);
        assert!(out.contains("BASE SKILL"), "base content preserved");
        assert!(out.contains("TAIL"), "trailing content preserved");
        assert!(
            out.contains("a drive loop is running"),
            "unattended boot context announces the drive loop; got:\n{out}"
        );
        assert!(
            !out.contains(DRIVE_LOOP_REGION_BEGIN) && !out.contains(DRIVE_LOOP_REGION_END),
            "region markers themselves are always dropped"
        );

        // The real bundled region, not just the fixture, must carry the
        // escalate-and-relay contract.
        let tmpl = resolve_embedded("supervisor").expect("supervisor skill resolves");
        let rendered = render(
            &tmpl,
            "supervisor",
            "http://localhost:9119",
            "proj",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        let real = with_drive_loop_directive(&rendered, true);
        let lower = real.to_lowercase();
        assert!(
            lower.contains("no git-paw component approves permission prompts"),
            "the directive must state no component approves prompts; got:\n{real}"
        );
        assert!(
            lower.contains("on the broker, where you read them"),
            "the directive must say the loop records escalations on the broker; got:\n{real}"
        );
        assert!(
            lower.contains("relay each one to the human"),
            "the directive must tell the supervisor to relay each prompt; got:\n{real}"
        );
    }

    // boot-block / Scenario: Unattended orchestrator context names the loop's
    // broker notices.
    #[test]
    fn unattended_directive_names_the_loops_broker_notices() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let rendered = render(
            &tmpl,
            "supervisor",
            "http://localhost:9119",
            "proj",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        let line = "The loop also publishes two notices as `orchestrator`: a `[drive] heartbeat:` \
                    question after about 25 minutes without progress, naming what the wave waits \
                    on (act on it; no reply), and a `[drive] loop exited:` question when it stops, \
                    after which no loop drives the session until you re-run \
                    `git paw start --unattended`.";
        assert!(
            with_drive_loop_directive(&rendered, true).contains(line),
            "the unattended directive names both notices and the re-run"
        );
        assert!(
            !with_drive_loop_directive(&rendered, false).contains(line),
            "an attended context carries no drive-loop directive"
        );
    }

    // boot-block / Scenario: Attended supervisor boot context omits the
    // drive-loop directive.
    #[test]
    fn drive_loop_directive_absent_when_attended() {
        let input = format!(
            "BASE SKILL\n{DRIVE_LOOP_REGION_BEGIN}\na drive loop is running\n{DRIVE_LOOP_REGION_END}\nTAIL"
        );
        let out = with_drive_loop_directive(&input, false);
        assert_eq!(
            out, "BASE SKILL\nTAIL",
            "attended: region stripped, surrounding content unchanged"
        );
    }

    // boot-block / Scenario: No boot context tells the supervisor to approve
    // by pattern — neither the attended nor the unattended rendering may
    // instruct approving a prompt judged safe, or selecting a durable grant.
    #[test]
    fn no_boot_context_tells_the_supervisor_to_approve_by_pattern() {
        let tmpl = resolve_embedded("supervisor").expect("supervisor skill resolves");
        let rendered = render(
            &tmpl,
            "supervisor",
            "http://localhost:9119",
            "proj",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        for unattended in [true, false] {
            let out = with_drive_loop_directive(&rendered, unattended).to_lowercase();
            for forbidden in [
                "__classify",
                "classifier-safe",
                "safe-by-pattern",
                "absorb routine approval",
                "approve routine prompts",
                "blanket-approv",
            ] {
                assert!(
                    !out.contains(forbidden),
                    "boot context (unattended={unattended}) must not teach approving by \
                     pattern; found `{forbidden}`"
                );
            }
            assert!(
                !out.contains("select **\"yes, and don't ask again\"**"),
                "boot context (unattended={unattended}) must not instruct selecting a \
                 durable grant"
            );
        }
    }

    // Ground-truth safety net: the bundled supervisor skill's
    // drive-loop-directive region, once kept for an unattended session,
    // carries this exact text. Pinned byte-for-byte so a prose edit that
    // weakens the "escalates, approves nothing" contract (boot-block /
    // *Drive-loop coordination in the supervisor boot context*) cannot land
    // unnoticed.
    #[test]
    fn drive_loop_directive_region_is_byte_identical_to_ground_truth() {
        const EXPECTED: &str = "## Unattended: a drive loop is running\n\
\n\
An in-process drive loop is sweeping every coding-agent surface this session. It approves nothing and types nothing for you: it records each live permission prompt, judgment call and merge decision on the broker, where you read them, and the rest of the wave keeps moving. No git-paw component approves permission prompts.\n\
\n\
The loop is the pump; you are the brain. You drive the session from outside it, so the broker is where the loop's work reaches you: its review items (questions it publishes as `orchestrator`), each worker's own questions, and each `committed`/`done` artifact whose merge decision is now live.\n\
\n\
Your role this session is escalation-driven, in this order each cycle:\n\
\n\
1. **Drain the loop's escalations first.** Read each escalated permission prompt from the broker. Relay each one to the human in your session, naming the agent and the pending command, and run `.git-paw/skills/orchestrator/scripts/sweep.sh approve <agent|pane>` only when the human explicitly tells you to. For any other escalation, reason about it and publish feedback or an answer — before anything else, so blocked agents unblock fastest.\n\
2. **Then run your normal sweep** — verification, merge, conflict handling, detect-stuck, and status — as usual. Do not wait for prompts to clear on their own; nothing will clear them but the human's decision.\n\
\n\
The loop also publishes two notices as `orchestrator`: a `[drive] heartbeat:` question after about 25 minutes without progress, naming what the wave waits on (act on it; no reply), and a `[drive] loop exited:` question when it stops, after which no loop drives the session until you re-run `git paw start --unattended`.";

        let tmpl = resolve_embedded("supervisor").unwrap();
        let rendered = render(
            &tmpl,
            "supervisor",
            "http://localhost:9119",
            "proj",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        let out = with_drive_loop_directive(&rendered, true);
        assert!(
            out.contains(EXPECTED),
            "drive-loop-directive region must render byte-identical to the \
             ground truth; got:\n{out}"
        );
    }

    // boot-block: `Governance section follows the supervisor skill content`.
    // The unattended drive-loop directive and the governance section share one
    // boot context, and the section follows the skill body.
    #[test]
    fn supervisor_boot_context_appends_governance_after_the_drive_loop_directive() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let rendered = render(
            &tmpl,
            "supervisor",
            "http://localhost:9119",
            "proj",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        let governance = crate::config::GovernanceConfig {
            dod: Some(PathBuf::from("docs/dod.md")),
            ..Default::default()
        };
        let out = supervisor_boot_context(&rendered, true, &governance);

        let directive_pos = out
            .find("## Unattended: a drive loop is running")
            .expect("unattended boot context keeps the drive-loop directive");
        let governance_pos = out
            .find("\n## Governance documents\n")
            .expect("configured governance renders the start-of-line heading");
        assert!(
            governance_pos > directive_pos,
            "governance section must follow the skill content (incl. the drive-loop \
             directive); got directive@{directive_pos} governance@{governance_pos}"
        );
        assert!(
            out.contains("- dod: docs/dod.md"),
            "configured dod path must render as a bullet; got:\n{out}"
        );
    }

    // Design D1: `constitution = ""` is the documented Spec Kit opt-out, so an
    // empty path counts as unset rather than rendering a blank bullet.
    #[test]
    fn supervisor_boot_context_treats_an_empty_path_as_unset() {
        let governance = crate::config::GovernanceConfig {
            dod: Some(PathBuf::from("docs/dod.md")),
            constitution: Some(PathBuf::new()),
            ..Default::default()
        };
        let out = supervisor_boot_context("BASE SKILL", false, &governance);
        assert!(
            out.contains("- dod: docs/dod.md"),
            "the configured path still renders; got:\n{out}"
        );
        assert!(
            !out.contains("- constitution:"),
            "an empty constitution path must render no bullet; got:\n{out}"
        );
    }

    // With nothing configured the boot context is byte-identical to the
    // drive-loop-resolved skill, so an unconfigured session is unchanged.
    #[test]
    fn supervisor_boot_context_without_governance_matches_the_skill_body() {
        let governance = crate::config::GovernanceConfig::default();
        let input = format!(
            "BASE SKILL\n{DRIVE_LOOP_REGION_BEGIN}\nloop text\n{DRIVE_LOOP_REGION_END}\nTAIL"
        );
        assert_eq!(
            supervisor_boot_context(&input, false, &governance),
            with_drive_loop_directive(&input, false),
            "no configured path must leave the boot context byte-identical"
        );
    }

    // Boot block function tests
    #[test]
    fn boot_block_contains_all_four_essential_events() {
        let block = build_boot_block(
            "feat/errors",
            "http://localhost:9119",
            &test_boot_profile(false),
            false,
        );
        assert!(
            block.contains("### 1. REGISTER"),
            "Missing REGISTER section"
        );
        assert!(block.contains("### 2. DONE"), "Missing DONE section");
        assert!(block.contains("### 3. BLOCKED"), "Missing BLOCKED section");
        assert!(
            block.contains("### 4. QUESTION"),
            "Missing QUESTION section"
        );
    }

    /// Task 5.3 — the rendered boot block calls `.git-paw/skills/coordination/scripts/broker.sh`
    /// for all four events, contains no raw broker `curl`, and the DONE
    /// fallback still publishes `agent.artifact { status: "done" }`.
    #[test]
    fn boot_block_all_four_events_call_helper_no_raw_curl() {
        let block = build_boot_block(
            "feat/test",
            "http://127.0.0.1:9119",
            &test_boot_profile(false),
            false,
        );

        // No raw broker curl anywhere.
        assert!(
            !block.contains("curl -s -X POST"),
            "boot block must not inline a raw broker curl for any event"
        );
        assert!(
            !block.contains("{{GIT_PAW_BROKER_URL}}"),
            "boot block must not leak the broker-URL placeholder"
        );

        // Each event calls the helper with the pre-expanded agent id.
        assert!(
            block.contains(
                ".git-paw/skills/coordination/scripts/broker.sh --agent feat-test status booting"
            ),
            "REGISTER event should call broker.sh status"
        );
        assert!(
            block.contains(
                ".git-paw/skills/coordination/scripts/broker.sh --agent feat-test artifact"
            ),
            "DONE-fallback event should call broker.sh artifact"
        );
        assert!(
            block.contains(
                ".git-paw/skills/coordination/scripts/broker.sh --agent feat-test blocked"
            ),
            "BLOCKED event should call broker.sh blocked"
        );
        assert!(
            block.contains(
                ".git-paw/skills/coordination/scripts/broker.sh --agent feat-test question"
            ),
            "QUESTION event should call broker.sh question"
        );

        // The DONE fallback still describes publishing agent.artifact status done.
        assert!(
            block.contains("agent.artifact") && block.contains("status: \"done\""),
            "DONE fallback should still publish agent.artifact status: done"
        );
    }

    /// `boot-block` scenario "MCP-capable CLI receives the tool form": with
    /// the server attached, each event is an MCP publish tool invocation and
    /// no event inlines a raw broker curl.
    #[test]
    fn boot_block_mcp_form_calls_publish_tools_no_helper_script() {
        let block = build_boot_block(
            "feat/test",
            "http://127.0.0.1:9119",
            &test_boot_profile(true),
            true,
        );

        for tool in [
            "publish_status",
            "publish_artifact",
            "publish_blocked",
            "publish_question",
        ] {
            assert!(
                block.contains(&format!("Call the `{tool}` tool")),
                "the MCP form calls {tool}:\n{block}"
            );
        }
        assert!(
            !block.contains("curl -s -X POST"),
            "the MCP form must not inline a raw broker curl:\n{block}"
        );
    }

    /// The section of `block` from `heading` to the next `### ` heading.
    fn boot_section<'a>(block: &'a str, heading: &str) -> &'a str {
        let start = block
            .find(heading)
            .unwrap_or_else(|| panic!("boot block has {heading}:\n{block}"));
        let rest = &block[start + heading.len()..];
        let end = rest.find("\n### ").map_or(rest.len(), |i| i + 1);
        &block[start..start + heading.len() + end]
    }

    /// `boot-block` "Each MCP event names its broker.sh fallback" and "The
    /// DONE fallback publishes done": every section pairs its tool call with
    /// the matching helper invocation, to run when the tool is missing or
    /// fails.
    #[test]
    fn boot_block_mcp_form_names_helper_fallback_per_event() {
        let block = build_boot_block(
            "feat/test",
            "http://127.0.0.1:9119",
            &test_boot_profile(true),
            true,
        );
        let helper = ".git-paw/skills/coordination/scripts/broker.sh --agent feat-test";
        for (heading, tool, fallback) in [
            ("### 1. REGISTER", "publish_status", "status booting"),
            ("### 2. DONE", "publish_artifact", "artifact --exports"),
            ("### 3. BLOCKED", "publish_blocked", "blocked \""),
            ("### 4. QUESTION", "publish_question", "question \""),
        ] {
            let section = boot_section(&block, heading);
            let tool_idx = section
                .find(&format!("Call the `{tool}` tool"))
                .unwrap_or_else(|| panic!("{heading} calls {tool}:\n{section}"));
            let fallback_idx = section
                .find(&format!("{helper} {fallback}"))
                .unwrap_or_else(|| panic!("{heading} names `{helper} {fallback}`:\n{section}"));
            assert!(
                tool_idx < fallback_idx,
                "{heading}: the tool call comes first, the fallback after:\n{section}"
            );
            assert!(
                section.contains(&format!(
                    "If the `{tool}` tool is not available in your session, or it returns \
                     an error, run this instead"
                )),
                "{heading} says when to use the fallback:\n{section}"
            );
        }
    }

    /// `boot-block` "MCP-capable CLI without the server attached receives the
    /// helper form": capability alone never names a publish tool.
    #[test]
    fn boot_block_mcp_capable_without_attached_server_uses_helper_form() {
        let block = build_boot_block(
            "feat/test",
            "http://127.0.0.1:9119",
            &test_boot_profile(true),
            false,
        );
        assert!(
            block.contains(
                ".git-paw/skills/coordination/scripts/broker.sh --agent feat-test status booting"
            ),
            "an unattached MCP-capable worker gets the helper form:\n{block}"
        );
        for tool in [
            "publish_status",
            "publish_artifact",
            "publish_blocked",
            "publish_question",
        ] {
            assert!(
                !block.contains(tool),
                "the helper form must not name the {tool} tool:\n{block}"
            );
        }
    }

    /// A one-entry `[clis]` table: identity `name`, launching `command`, with
    /// the given explicit MCP opt-in / opt-out (or `None` for "unset").
    fn clis_with_mcp(name: &str, command: &str, mcp: Option<bool>) -> HashMap<String, CustomCli> {
        let mut clis = HashMap::new();
        clis.insert(
            name.to_string(),
            CustomCli {
                command: command.to_string(),
                display_name: None,
                submit_delay_ms: None,
                settings_path: None,
                approval_args: HashMap::new(),
                prompt_profile: None,
                session_id_args: None,
                resume_args: None,
                mcp,
                headless_args: None,
                family: None,
                args: None,
                sandbox: None,
                sandbox_args: None,
                inherit_operator_config: false,
            },
        );
        clis
    }

    /// `boot-block` scenario "Built-in MCP-capable set names Cursor's agent
    /// CLI", plus the older "Non-MCP CLI receives the helper form" /
    /// "Unknown MCP support falls back to the helper form": with no `[clis]`
    /// entries the built-in table decides, and an unrecognized identity —
    /// including the `cursor` *editor* launcher — resolves to `false` (D4).
    #[test]
    fn cli_speaks_mcp_known_clis_true_unknown_clis_false() {
        let none: HashMap<String, CustomCli> = HashMap::new();

        for known in ["claude", "codex", "cursor-agent", "agy"] {
            assert!(
                cli_speaks_mcp(known, &none),
                "{known} should be MCP-capable"
            );
        }
        for unknown in ["cursor", "aider", "vibe", "some-custom-cli", ""] {
            assert!(
                !cli_speaks_mcp(unknown, &none),
                "{unknown:?} is not known MCP-capable and must default to false (D4)"
            );
        }
        // Trailing flags don't defeat the match on the leading identity token.
        assert!(cli_speaks_mcp(
            "claude --dangerously-skip-permissions",
            &none
        ));
    }

    /// `boot-block` scenario "A custom CLI opts in to the MCP form": an
    /// explicit `mcp = true` makes an identity the built-in table has never
    /// heard of MCP-capable.
    #[test]
    fn cli_speaks_mcp_honours_config_opt_in() {
        let clis = clis_with_mcp("claude-oss", "claude", Some(true));

        assert!(
            cli_speaks_mcp("claude-oss", &clis),
            "an explicit mcp = true must make the identity MCP-capable"
        );
    }

    /// `boot-block` scenario "A built-in MCP CLI can be opted out": an
    /// explicit `mcp = false` wins over the built-in table, so `claude`
    /// falls back to the helper-script form.
    #[test]
    fn cli_speaks_mcp_honours_config_opt_out() {
        let clis = clis_with_mcp("claude", "claude", Some(false));

        assert!(
            !cli_speaks_mcp("claude", &clis),
            "an explicit mcp = false must beat the built-in MCP-capable table"
        );
    }

    /// `boot-block` scenario "A custom CLI without the field keeps the helper
    /// form". The decisive case for D4: `command = "claude"` is a built-in
    /// MCP binary, yet the identity `claude-oss` must NOT inherit its MCP
    /// form — capability is read off the identity, never the launch command.
    #[test]
    fn cli_speaks_mcp_unset_custom_cli_falls_back_to_helper() {
        let clis = clis_with_mcp("claude-oss", "claude", None);

        assert!(
            !cli_speaks_mcp("claude-oss", &clis),
            "capability must not be inferred from the launch command's basename"
        );
    }

    /// `broker-protocol`, "No branch derives the reserved supervisor id": a
    /// CODING agent on a branch literally named `supervisor` must be given
    /// `agent-supervisor`, never the orchestrator's identity.
    ///
    /// The supervisor passthrough is reachable only through the supervisor's
    /// own entry points. If it ever moved back into a helper shared with the
    /// coding-agent paths, this agent would be told to publish
    /// `--agent supervisor` — letting it issue the verdicts that authorise
    /// merges — while its discovery entry said `agent-supervisor`, so nothing
    /// routed back to it.
    #[test]
    fn a_coding_branch_named_supervisor_does_not_get_the_reserved_id() {
        for mcp_capable in [false, true] {
            let block = build_boot_block(
                "supervisor",
                "http://127.0.0.1:9119",
                &test_boot_profile(mcp_capable),
                mcp_capable,
            );
            assert!(
                block.contains("agent-supervisor"),
                "a branch named supervisor must derive agent-supervisor (mcp={mcp_capable}); \
                 got:\n{block}"
            );
            assert!(
                !block.contains("--agent supervisor ")
                    && !block.contains("\"supervisor\"")
                    && !block.contains("/messages/supervisor"),
                "a coding agent must never be handed the reserved supervisor id \
                 (mcp={mcp_capable}); got:\n{block}"
            );
        }

        let tmpl = SkillTemplate {
            name: "coordination".into(),
            content: "id={{BRANCH_ID}}".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let rendered = render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "proj",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert_eq!(rendered, "id=agent-supervisor");
    }

    /// The orchestrator's OWN entry point keeps the reserved literal, so its
    /// skill still says `supervisor`.
    #[test]
    fn the_supervisors_own_entry_points_keep_the_reserved_id() {
        let tmpl = SkillTemplate {
            name: "supervisor".into(),
            content: "id={{BRANCH_ID}}".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let rendered = render_for_supervisor(
            &tmpl,
            "http://127.0.0.1:9119",
            "proj",
            &GateCommands::default(),
            &[],
        );
        assert_eq!(rendered, "id=orchestrator");
    }

    /// `boot-block` scenario "Both forms carry the same four events": the
    /// MCP form and the helper form cover exactly register/done/blocked/
    /// question — neither adds nor omits an event relative to the other.
    #[test]
    fn boot_block_both_forms_cover_the_same_four_events() {
        let helper_form = build_boot_block(
            "feat/test",
            "http://127.0.0.1:9119",
            &test_boot_profile(false),
            false,
        );
        let mcp_form = build_boot_block(
            "feat/test",
            "http://127.0.0.1:9119",
            &test_boot_profile(true),
            true,
        );

        for section in [
            "### 1. REGISTER",
            "### 2. DONE",
            "### 3. BLOCKED",
            "### 4. QUESTION",
        ] {
            assert!(
                helper_form.contains(section),
                "helper form missing {section}"
            );
            assert!(mcp_form.contains(section), "MCP form missing {section}");
        }
    }

    #[test]
    fn boot_block_substitutes_branch_id_placeholder() {
        let block = build_boot_block(
            "Feature/HTTP_Broker",
            "http://localhost:9119",
            &test_boot_profile(false),
            false,
        );
        assert!(
            block.contains("feature-http-broker"),
            "Branch ID not properly slugified"
        );
        assert!(
            !block.contains("{{BRANCH_ID}}"),
            "BRANCH_ID placeholder not substituted"
        );
    }

    #[test]
    fn boot_block_uses_helper_not_raw_broker_url() {
        let block = build_boot_block(
            "feat/x",
            "http://127.0.0.1:9119",
            &test_boot_profile(false),
            false,
        );
        // The broker URL and JSON shaping now live inside the helper, so the
        // boot block must not inline a raw broker `curl` for any event.
        assert!(
            !block.contains("curl -s -X POST http://127.0.0.1:9119/publish"),
            "boot block must not inline a raw broker curl"
        );
        assert!(
            !block.contains("{{GIT_PAW_BROKER_URL}}"),
            "GIT_PAW_BROKER_URL placeholder must not leak into the rendered block"
        );
        assert!(
            block.contains(".git-paw/skills/coordination/scripts/broker.sh"),
            "boot block must invoke the bundled broker.sh helper"
        );
    }

    // --- per-cli-skill-templates: fragment selection + profile-driven boot ---

    /// Task 1.1 selection table: a registered family gets its own fragment,
    /// an unregistered family and `generic` get the `generic` fragment, and a
    /// package registering neither yields nothing.
    #[test]
    fn select_fragment_table() {
        let coordination = bundled_package("coordination").unwrap();
        let asset = |path: &str| {
            coordination
                .assets
                .iter()
                .find(|f| f.path == path)
                .unwrap_or_else(|| panic!("{path} registered"))
                .content
        };
        for slot in FragmentSlot::ALL {
            let claude = asset(&slot.path(CliFamily::Claude));
            let generic = asset(&slot.path(CliFamily::Generic));
            assert_ne!(claude, generic, "{slot:?}: fragments differ");
            for (family, expected) in [
                (CliFamily::Claude, claude),
                (CliFamily::Qwen, generic),
                (CliFamily::Cursor, generic),
                (CliFamily::Generic, generic),
            ] {
                assert_eq!(
                    select_fragment(family, slot, coordination),
                    expected,
                    "{slot:?} for {family}"
                );
            }
            // `codex` registers a skill fragment only: its boot slot falls back.
            let codex = match slot {
                FragmentSlot::Skill => asset(&slot.path(CliFamily::Codex)),
                FragmentSlot::Boot => generic,
            };
            assert_eq!(select_fragment(CliFamily::Codex, slot, coordination), codex);
            let docs_fetch = bundled_package("docs-fetch").unwrap();
            assert_eq!(select_fragment(CliFamily::Claude, slot, docs_fetch), "");
        }
    }

    /// The fragment paths are the family's config name under `assets/cli/`.
    #[test]
    fn fragment_paths_use_the_family_config_name() {
        assert_eq!(
            FragmentSlot::Skill.path(CliFamily::Cursor),
            format!("assets/cli/{}/skill.md", CliFamily::Cursor.as_str())
        );
        assert_eq!(
            FragmentSlot::Boot.path(CliFamily::Generic),
            "assets/cli/generic/boot.md"
        );
    }

    /// The coordination skill rendered for an agent on CLI `cli` resolved
    /// against `clis`.
    fn coordination_for_cli(cli: &str, clis: &HashMap<String, CustomCli>) -> String {
        let tmpl = resolve_embedded("coordination").unwrap();
        render(
            &tmpl,
            "feat/x",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliProfile::resolve(cli, clis).family(),
        )
    }

    /// The coordination package's own fragment text for `family`'s skill slot.
    fn skill_fragment(family: CliFamily) -> &'static str {
        let coordination = bundled_package("coordination").unwrap();
        select_fragment(family, FragmentSlot::Skill, coordination).trim_end()
    }

    /// Spec skill-agent "Bundled skill text carries the agent's own CLI
    /// fragment" / Scenario "A Claude-family agent gets the Claude fragment".
    #[test]
    fn a_claude_family_agent_gets_the_claude_fragment() {
        let rendered = coordination_for_cli("claude", &HashMap::new());
        assert!(rendered.contains(skill_fragment(CliFamily::Claude)));
        assert!(!rendered.contains(skill_fragment(CliFamily::Generic)));
        assert!(!rendered.contains("{{CLI_NOTES}}"));
    }

    /// Spec skill-agent "The CLI fragment is selected from the agent's
    /// resolved CLI family" / Scenario "An unrecognised CLI gets the generic
    /// fragment".
    #[test]
    fn an_unrecognised_cli_gets_the_generic_fragment() {
        let mut clis = HashMap::new();
        clis.insert(
            "my-agent".to_string(),
            CustomCli {
                command: "my-agent".to_string(),
                ..CustomCli::default()
            },
        );
        for (cli, clis) in [("my-agent", &clis), ("never-heard-of-it", &HashMap::new())] {
            assert_eq!(CliProfile::resolve(cli, clis).family(), CliFamily::Generic);
            let rendered = coordination_for_cli(cli, clis);
            assert!(
                rendered.contains(skill_fragment(CliFamily::Generic)),
                "{cli}"
            );
            assert!(
                !rendered.contains(skill_fragment(CliFamily::Claude)),
                "{cli}"
            );
        }
    }

    /// Spec skill-agent "The CLI fragment is selected from the agent's
    /// resolved CLI family" / Scenario "A custom variant inherits its declared
    /// family".
    #[test]
    fn a_custom_variant_inherits_its_declared_family() {
        let mut clis = HashMap::new();
        clis.insert(
            "my-variant".to_string(),
            CustomCli {
                command: "my-variant-bin".to_string(),
                family: Some("claude".to_string()),
                ..CustomCli::default()
            },
        );
        let rendered = coordination_for_cli("my-variant", &clis);
        assert!(rendered.contains(skill_fragment(CliFamily::Claude)));
        assert!(!rendered.contains(skill_fragment(CliFamily::Generic)));
    }

    /// Spec skill-agent "The CLI fragment is selected from the agent's
    /// resolved CLI family" / Scenario "A family without a fragment falls back
    /// to generic".
    #[test]
    fn a_family_without_a_fragment_falls_back_to_generic() {
        let coordination = bundled_package("coordination").unwrap();
        let unregistered: Vec<CliFamily> = CliFamily::ALL
            .into_iter()
            .filter(|f| {
                !coordination
                    .assets
                    .iter()
                    .any(|a| a.path == FragmentSlot::Skill.path(*f))
            })
            .collect();
        assert!(!unregistered.is_empty(), "some family ships no fragment");
        for family in unregistered {
            let rendered = coordination_for_cli(family.as_str(), &HashMap::new());
            assert!(
                rendered.contains(skill_fragment(CliFamily::Generic)),
                "{family}"
            );
        }
    }

    /// Spec skill-agent "The CLI fragment is selected from the agent's
    /// resolved CLI family" / Scenario "A render with no agent uses generic" —
    /// the repository-root half (the MCP half lives with `get_skill`).
    #[test]
    fn a_root_render_uses_the_generic_fragment() {
        let empty = tempfile::tempdir().unwrap();
        let resolved = ResolvedPackage {
            package: bundled_package("coordination").unwrap(),
            template: resolve_from("coordination", &user_roots(empty.path())).unwrap(),
        };
        // The root ignores the agent family it is handed.
        let inputs = RenderInputs {
            root: true,
            family: CliFamily::Claude,
            ..test_render_inputs()
        };
        let body = render_package_body(&resolved, &inputs);
        assert!(body.contains(skill_fragment(CliFamily::Generic)));
        assert!(!body.contains(skill_fragment(CliFamily::Claude)));
        let skill_md = &render_package(&resolved, &inputs)[0].content;
        assert!(skill_md.contains(skill_fragment(CliFamily::Generic)));
    }

    /// Spec boot-block "Helper function signature" / Scenario "Function
    /// accepts required parameters".
    #[test]
    fn build_boot_block_accepts_required_parameters() {
        for family in CliFamily::ALL {
            let profile = CliProfile::for_family(family);
            let _ = build_boot_block("feat/errors", "http://localhost:9119", &profile, false);
        }
    }

    /// Spec boot-block "Helper function signature" / Scenario "Function
    /// returns boot block string".
    #[test]
    fn build_boot_block_returns_boot_block_string() {
        let block: String = build_boot_block(
            "feat/errors",
            "http://localhost:9119",
            &CliProfile::for_family(CliFamily::Claude),
            true,
        );
        assert!(block.contains("## BOOT INSTRUCTIONS"), "{block}");
    }

    /// Spec boot-block "Helper function signature" / Scenario "The generic
    /// profile yields the helper form with the generic fragment".
    #[test]
    fn generic_profile_yields_the_helper_form_with_the_generic_fragment() {
        let coordination = bundled_package("coordination").unwrap();
        let profile = CliProfile::for_family(CliFamily::Generic);
        let block = build_boot_block("feat/errors", "http://localhost:9119", &profile, false);
        assert!(
            block.contains(
                ".git-paw/skills/coordination/scripts/broker.sh --agent feat-errors status booting"
            ),
            "the generic profile renders the helper form: {block}"
        );
        assert!(
            !block.contains("publish_status"),
            "the generic profile does not render the MCP form: {block}"
        );
        let generic = select_fragment(CliFamily::Generic, FragmentSlot::Boot, coordination);
        assert!(block.contains(generic.trim_end()), "{block}");
        assert!(!block.contains("{{CLI_BOOT_NOTES}}"), "{block}");
    }

    /// Spec boot-block "Template variable substitution" / Scenario "Branch ID
    /// substitution".
    #[test]
    fn boot_template_branch_id_substitution() {
        let profile = CliProfile::for_family(CliFamily::Generic);
        let block = build_boot_block("feat/errors", "http://localhost:9119", &profile, false);
        assert!(block.contains("--agent feat-errors "), "{block}");
        let rendered = render_boot_template(
            "a={{BRANCH_ID}} b={{BRANCH_ID}}",
            &slugify_branch("feat/errors"),
            "http://localhost:9119",
            &profile,
        );
        assert_eq!(rendered, "a=feat-errors b=feat-errors");
    }

    /// Spec boot-block "Template variable substitution" / Scenario "Broker URL
    /// substitution".
    #[test]
    fn boot_template_broker_url_substitution() {
        let rendered = render_boot_template(
            "{{GIT_PAW_BROKER_URL}}/publish {{GIT_PAW_BROKER_URL}}",
            "feat-errors",
            "http://localhost:9119",
            &CliProfile::for_family(CliFamily::Claude),
        );
        assert_eq!(
            rendered,
            "http://localhost:9119/publish http://localhost:9119"
        );
    }

    /// A profile of `family` with an explicit MCP capability, so each family
    /// can be rendered in both boot-block forms.
    fn profile_in_form(family: CliFamily, mcp: bool) -> CliProfile {
        let mut clis = HashMap::new();
        clis.insert(
            "probe".to_string(),
            CustomCli {
                command: "probe".to_string(),
                family: Some(family.as_str().to_string()),
                mcp: Some(mcp),
                ..CustomCli::default()
            },
        );
        let profile = CliProfile::resolve("probe", &clis);
        assert_eq!(profile.family(), family);
        assert_eq!(profile.mcp_capable(), mcp);
        profile
    }

    /// The `### PASTE HANDLING` section of a boot block.
    fn paste_section(block: &str) -> &str {
        let start = block
            .find("### PASTE HANDLING")
            .expect("paste handling section present");
        let rest = &block[start..];
        let end = rest[4..].find("\n### ").map_or(rest.len(), |e| e + 4);
        &rest[..end]
    }

    /// Spec boot-block "Paste handling instructions" / Scenario "Paste
    /// handling instruction included" — every family, both forms.
    #[test]
    fn paste_handling_instruction_included_for_every_family() {
        for family in CliFamily::ALL {
            for mcp in [false, true] {
                let profile = profile_in_form(family, mcp);
                let block = build_boot_block("feat/x", "http://localhost:9119", &profile, mcp);
                let paste = paste_section(&block);
                assert!(
                    paste.to_lowercase().contains("paste"),
                    "{family} mcp={mcp}: {paste}"
                );
                assert!(
                    paste.contains("additional Enter key"),
                    "{family} mcp={mcp}: {paste}"
                );
                assert!(!block.contains("{{CLI_BOOT_NOTES}}"));
            }
        }
    }

    /// Spec boot-block "Paste handling instructions" / Scenario "Paste
    /// instruction format" — a Claude-family agent, both forms.
    #[test]
    fn paste_instruction_format_for_a_claude_family_agent() {
        for mcp in [false, true] {
            let block = build_boot_block(
                "feat/x",
                "http://localhost:9119",
                &profile_in_form(CliFamily::Claude, mcp),
                mcp,
            );
            let paste = paste_section(&block);
            assert!(
                paste.contains("collapse it into `[Pasted text #N]`"),
                "mcp={mcp}: {paste}"
            );
            assert!(
                paste.contains("send an additional Enter key"),
                "mcp={mcp}: {paste}"
            );
        }
    }

    /// Spec boot-block "Paste handling instructions" / Scenario "Paste
    /// instruction for a generic agent names no vendor" — both forms.
    #[test]
    fn paste_instruction_for_a_generic_agent_names_no_vendor() {
        for mcp in [false, true] {
            let block = build_boot_block(
                "feat/x",
                "http://localhost:9119",
                &profile_in_form(CliFamily::Generic, mcp),
                mcp,
            );
            let paste = paste_section(&block);
            assert!(
                paste.contains("send an additional Enter key"),
                "mcp={mcp}: {paste}"
            );
            for vendor in [
                "Claude",
                "Codex",
                "Antigravity",
                "Gemini",
                "Qwen",
                "Cursor",
                "OpenAI",
                "Anthropic",
                "Google",
            ] {
                assert!(
                    !paste.contains(vendor),
                    "mcp={mcp}: the generic paste section names {vendor}: {paste}"
                );
            }
        }
    }

    #[test]
    fn boot_block_question_section_emphasizes_waiting() {
        let block = build_boot_block(
            "feat/x",
            "http://localhost:9119",
            &test_boot_profile(false),
            false,
        );
        assert!(
            block.contains("DO NOT CONTINUE UNTIL YOU RECEIVE AN ANSWER!"),
            "Missing wait emphasis"
        );
        assert!(
            block.contains("WAIT for the answer before continuing"),
            "Missing wait instruction"
        );
    }

    #[test]
    fn boot_block_is_deterministic() {
        let a = build_boot_block(
            "feat/x",
            "http://localhost:9119",
            &test_boot_profile(false),
            false,
        );
        let b = build_boot_block(
            "feat/x",
            "http://localhost:9119",
            &test_boot_profile(false),
            false,
        );
        assert_eq!(a, b, "Boot block generation should be deterministic");
    }

    #[test]
    fn boot_block_handles_complex_branch_names() {
        let block = build_boot_block(
            "fix/topological-cycle-fallback",
            "http://localhost:9119",
            &test_boot_profile(false),
            false,
        );
        assert!(
            block.contains("fix-topological-cycle-fallback"),
            "Complex branch name not properly slugified"
        );
    }

    #[test]
    fn boot_block_contains_pre_expanded_helper_invocations() {
        let block = build_boot_block(
            "feat/test",
            "http://127.0.0.1:9119",
            &test_boot_profile(false),
            false,
        );

        // Each event calls the helper with the pre-expanded branch id.
        assert!(
            block.contains(
                ".git-paw/skills/coordination/scripts/broker.sh --agent feat-test status booting"
            ),
            "REGISTER should call broker.sh with the pre-expanded agent id"
        );
        assert!(
            block.contains(".git-paw/skills/coordination/scripts/broker.sh --agent feat-test"),
            "Agent ID not substituted in broker.sh invocations"
        );
        // No raw broker curl should remain anywhere in the block.
        assert!(
            !block.contains("curl -s -X POST"),
            "boot block must not contain a raw broker curl"
        );
    }

    fn done_section_body(block: &str) -> String {
        let start = block
            .find("### 2. DONE")
            .expect("rendered boot block should contain the DONE section heading");
        let end = block
            .find("### 3. BLOCKED")
            .expect("rendered boot block should contain the BLOCKED section heading");
        block[start..end].to_string()
    }

    /// The DONE section body of both forms for agent `feat-test`, labelled.
    fn done_sections_in_both_forms() -> [(&'static str, String); 2] {
        [false, true].map(|mcp| {
            let block = build_boot_block(
                "feat/test",
                "http://127.0.0.1:9119",
                &test_boot_profile(mcp),
                mcp,
            );
            (
                if mcp { "MCP" } else { "helper" },
                done_section_body(&block),
            )
        })
    }

    /// `boot-block` "DONE section leads with commit-first instruction": the
    /// commit instruction comes before the done invocation in both forms.
    #[test]
    fn boot_block_done_section_leads_with_commit_instruction() {
        for (form, done_body) in done_sections_in_both_forms() {
            let commit_idx = done_body
                .find("git commit")
                .unwrap_or_else(|| panic!("{form} DONE section names `git commit`"));
            let done_idx = done_body
                .find("broker.sh --agent feat-test artifact")
                .or_else(|| done_body.find("`publish_artifact`"))
                .unwrap_or_else(|| panic!("{form} DONE section carries a done invocation"));
            assert!(
                commit_idx < done_idx,
                "{form}: the commit instruction (byte {commit_idx}) must come before the \
                 done invocation (byte {done_idx}):\n{done_body}"
            );
        }
    }

    /// `boot-block` "DONE section leads with commit-first instruction": the
    /// hook's `committed` event is named and is not the completion signal.
    #[test]
    fn boot_block_done_section_names_committed_status_published_by_hook() {
        for (form, done_body) in done_sections_in_both_forms() {
            assert!(
                done_body.contains("post-commit hook auto-publishes")
                    && done_body.contains("status: \"committed\""),
                "{form} DONE section names the hook's committed event:\n{done_body}"
            );
            assert!(
                done_body.contains("not the change-complete signal"),
                "{form} DONE section says committed is not the change-complete \
                 signal:\n{done_body}"
            );
        }
    }

    /// `boot-block` "DONE section requires done after the final commit, code
    /// changes included".
    #[test]
    fn boot_block_done_section_requires_done_after_final_commit() {
        for (form, done_body) in done_sections_in_both_forms() {
            assert!(
                done_body.contains(
                    "After your final commit, publish `agent.artifact { status: \"done\" }` \
                     exactly once"
                ),
                "{form} DONE section asks for done once after the final commit:\n{done_body}"
            );
            assert!(
                done_body.contains("tasks that produce code changes as well as to code-less tasks"),
                "{form} DONE section includes code-change tasks:\n{done_body}"
            );
            let lowered = done_body.to_lowercase();
            for skip in ["shall not publish anything", "code-less tasks only"] {
                assert!(
                    !lowered.contains(skip),
                    "{form} DONE section must not scope done away from code changes \
                     ({skip:?}):\n{done_body}"
                );
            }
        }
    }

    /// `boot-block` "DONE section requires done after the final commit, code
    /// changes included": the emphasised uncommitted-changes warning.
    #[test]
    fn boot_block_done_section_warns_against_manual_done_with_uncommitted_changes() {
        for (form, done_body) in done_sections_in_both_forms() {
            assert!(
                done_body.contains(
                    "**WARNING: Do NOT publish `done` while your worktree has uncommitted \
                     changes — commit first.**"
                ),
                "{form} DONE section carries the emphasised warning:\n{done_body}"
            );
        }
    }

    #[test]
    fn boot_block_done_section_retains_manual_done_helper() {
        let block = build_boot_block(
            "feat/test",
            "http://127.0.0.1:9119",
            &test_boot_profile(false),
            false,
        );
        let done_body = done_section_body(&block);

        // The manual fallback is now a copy-pasteable broker.sh artifact
        // invocation, not a raw curl.
        assert!(
            done_body.contains(
                ".git-paw/skills/coordination/scripts/broker.sh --agent feat-test artifact"
            ),
            "DONE section should retain the manual artifact helper invocation"
        );
        assert!(
            !done_body.contains("curl -s -X POST"),
            "DONE section must not retain a raw broker curl"
        );
        // The helper publishes the same agent.artifact { status: "done" }
        // shape; the prose names the event and the exports/files fields the
        // helper maps onto the payload.
        assert!(
            done_body.contains("agent.artifact"),
            "DONE section should name the agent.artifact event the helper publishes"
        );
        assert!(
            done_body.contains("status: \"done\"") || done_body.contains("status:\"done\""),
            "DONE section should describe the status: done manual fallback"
        );
        assert!(
            done_body.contains("--exports"),
            "DONE section should show the --exports flag mapping onto the exports field"
        );
        assert!(
            done_body.contains("--files"),
            "DONE section should show the --files flag mapping onto modified_files"
        );
    }

    // -----------------------------------------------------------------
    // conflict-detection skill content (v0.5.0)
    // -----------------------------------------------------------------

    #[test]
    fn supervisor_skill_contains_conflict_detector_tag() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("[conflict-detector]"),
            "supervisor skill should reference the [conflict-detector] tag"
        );
    }

    #[test]
    fn supervisor_skill_documents_broker_side_detection() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("auto-detect") || lowered.contains("auto-emit"),
            "skill should mention auto-detection/auto-emission by the broker"
        );
        assert!(
            lowered.contains("forward conflict"),
            "skill should mention forward conflict"
        );
        assert!(
            lowered.contains("in-flight conflict"),
            "skill should mention in-flight conflict"
        );
        assert!(
            lowered.contains("ownership violation"),
            "skill should mention ownership violation"
        );
    }

    #[test]
    fn supervisor_skill_removes_v04_manual_conflict_detection() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            !tmpl
                .content
                .contains("Compare the `modified_files` arrays from every `agent.artifact` event"),
            "supervisor skill should no longer contain the v0.4 manual conflict-comparison instructions"
        );
    }

    #[test]
    fn supervisor_skill_mentions_agent_intent() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(tmpl.content.contains("agent.intent"));
        assert!(
            tmpl.content.contains("Watch peer intents")
                || tmpl
                    .content
                    .contains("Watch peer intents and broker-side conflict detection"),
            "skill should contain a 'Watch peer intents' heading"
        );
    }

    #[test]
    fn supervisor_skill_focuses_on_question_escalations() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        // The supervisor agent's role on detector output is to react to
        // agent.question escalations and follow up on repeat offenders.
        assert!(
            lowered.contains("agent.question")
                && (lowered.contains("escalation") || lowered.contains("escalat")),
            "skill should direct the supervisor agent at agent.question escalations"
        );
        assert!(
            lowered.contains("do not") && lowered.contains("manually"),
            "skill should tell the supervisor not to duplicate by manual comparison"
        );
    }

    // --- Spec Kit consolidated worktree section (`spec-kit-format` change) ---

    #[test]
    fn embedded_coordination_mentions_spec_kit_consolidated_worktrees() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            tmpl.content.contains("Spec Kit")
                && (tmpl.content.contains("consolidated") || tmpl.content.contains("phase/")),
            "coordination skill should mention Spec Kit consolidated worktrees"
        );
    }

    #[test]
    fn embedded_coordination_instructs_sequential_work_and_writeback() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            tmpl.content.contains("sequential") || tmpl.content.contains("Sequential"),
            "should instruct sequential execution"
        );
        assert!(
            tmpl.content.contains("`- [x]`") || tmpl.content.contains("- [x]"),
            "should mention - [x] writeback"
        );
        assert!(
            tmpl.content.contains("tasks.md"),
            "should reference tasks.md as writeback target"
        );
    }

    #[test]
    fn embedded_coordination_states_agent_done_timing_for_consolidated() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            tmpl.content.contains("agent.done"),
            "should mention agent.done"
        );
        let lower = tmpl.content.to_lowercase();
        assert!(
            lower.contains("every task")
                || lower.contains("all listed tasks")
                || lower.contains("all tasks"),
            "should tie agent.done to completion of all listed tasks"
        );
    }

    #[test]
    fn embedded_coordination_clarifies_p_worktrees_follow_standard_pattern() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            tmpl.content.contains("[P]") || tmpl.content.contains("task/"),
            "should distinguish [P] / task/ worktrees from consolidated ones"
        );
        assert!(
            tmpl.content.contains("standard"),
            "should reference the standard before/while-editing pattern"
        );
    }

    // -----------------------------------------------------------------------
    // supervisor-as-pane (v0.5.0) — interactive user input + merge orchestration
    // -----------------------------------------------------------------------

    /// section heading.
    #[test]
    fn supervisor_skill_has_user_input_section() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("When the user types in your session"),
            "orchestrator skill should include the 'When the user types in your session' section"
        );
        assert!(
            !tmpl.content.contains("When the user types in your pane"),
            "the pane-bound heading must be gone"
        );
    }

    /// 8.2 — user-input section maps directives to `agent.feedback`.
    #[test]
    fn supervisor_skill_user_input_uses_agent_feedback_for_directives() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let start = tmpl
            .content
            .find("When the user types in your session")
            .expect("user-input section heading present");
        let window = &tmpl.content[start..];
        assert!(
            window.contains("agent.feedback"),
            "user-input directives section should reference agent.feedback"
        );
    }

    /// 8.3 — user-input section maps judgment-call asks to `agent.question`.
    #[test]
    fn supervisor_skill_user_input_uses_agent_question_for_judgment_calls() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let start = tmpl
            .content
            .find("When the user types in your session")
            .expect("user-input section heading present");
        let window = &tmpl.content[start..];
        assert!(
            window.contains("agent.question"),
            "user-input judgment-call section should reference agent.question"
        );
    }

    /// 8.4 — user-input section states the autonomous loop continues.
    #[test]
    fn supervisor_skill_user_input_states_loop_continues() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let start = tmpl
            .content
            .find("When the user types in your session")
            .expect("user-input section heading present");
        let window = &tmpl.content[start..];
        assert!(
            window.to_lowercase().contains("autonomous"),
            "user-input section should state the autonomous loop continues alongside user input"
        );
    }

    /// 8.5 — supervisor skill contains the "Merge orchestration" section.
    #[test]
    fn supervisor_skill_has_merge_orchestration_section() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("Merge orchestration"),
            "supervisor skill should include the 'Merge orchestration' section"
        );
    }

    /// 8.6 — merge orchestration integrates through the `git paw finish`
    /// queue, not a raw `git merge --ff-only` on the target.
    #[test]
    fn supervisor_skill_merge_uses_the_finish_queue() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let start = tmpl
            .content
            .find("Merge orchestration")
            .expect("merge orchestration section present");
        let window = &tmpl.content[start..];
        assert!(
            window.contains("git paw finish --rebase"),
            "merge orchestration should integrate with git paw finish --rebase"
        );
        assert!(
            !window.contains("git merge --ff-only"),
            "merge orchestration should not drive git merge --ff-only itself"
        );
    }

    /// A regression is handled inside the queue: the re-test runs before the
    /// target moves, so the skill never reverts the target.
    #[test]
    fn supervisor_skill_merge_never_resets_the_target() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let start = tmpl
            .content
            .find("Merge orchestration")
            .expect("merge orchestration section present");
        let window = &tmpl.content[start..];
        assert!(
            !window.contains("git reset --hard"),
            "merge orchestration should not revert the target with git reset --hard"
        );
        assert!(
            window.contains("tests failed after rebase"),
            "merge orchestration should name the re-test failure as a skip reason"
        );
    }

    /// `agent.question`.
    #[test]
    fn supervisor_skill_merge_cycle_uses_agent_question() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let start = tmpl
            .content
            .find("Merge orchestration")
            .expect("merge orchestration section present");
        let window = &tmpl.content[start..];
        assert!(
            window.contains("agent.question") && window.to_lowercase().contains("cycle"),
            "merge orchestration cycle handling should publish agent.question"
        );
    }

    /// 8.9 — merge orchestration ends with a final `agent.status` summary.
    #[test]
    fn supervisor_skill_merge_publishes_final_status_summary() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let start = tmpl
            .content
            .find("Merge orchestration")
            .expect("merge orchestration section present");
        let window = &tmpl.content[start..];
        assert!(
            window.contains("agent.status") && window.to_lowercase().contains("summary"),
            "merge orchestration should end with a final agent.status summary"
        );
    }

    // === coordination-skill-followups: drift 34, 37, 54, 55, 56, 57 ===

    /// drift 54 — coordination skill names both `agent_id` and `slugify_branch` in a
    /// references/terminology section.
    #[test]
    fn coordination_skill_documents_slugify_terminology() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            tmpl.content.contains("agent_id"),
            "coordination skill should mention the agent_id identifier form"
        );
        assert!(
            tmpl.content.contains("slugify_branch"),
            "coordination skill should name slugify_branch as the canonical conversion"
        );
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("references & terminology")
                || lowered.contains("references and terminology")
                || lowered.contains("terminology"),
            "coordination skill should contain a references/terminology heading"
        );
    }

    /// drift 57 — coordination skill documents stash-hygiene rules.
    #[test]
    fn coordination_skill_documents_stash_hygiene() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            tmpl.content.contains("git stash list"),
            "stash-hygiene section should reference `git stash list`"
        );
        assert!(
            tmpl.content.contains("git stash show -p"),
            "stash-hygiene section should reference `git stash show -p`"
        );
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("stash hygiene") || lowered.contains("stash safety"),
            "coordination skill should contain a stash-hygiene heading"
        );
        assert!(
            lowered.contains("pop only") || lowered.contains("only pop"),
            "coordination skill should instruct agents to pop only their own stashes"
        );
    }

    /// drift 55 — supervisor skill documents publishing agent.intent for main-side
    /// work with `agent_id` = "supervisor".
    #[test]
    fn supervisor_skill_documents_main_side_intent() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("orchestrator publishes agent.intent")
                || lowered.contains("publish intent")
                || lowered.contains("main-side work"),
            "supervisor skill should contain a heading naming supervisor-side intent publishing"
        );
        let start = tmpl
            .content
            .find("Orchestrator publishes agent.intent")
            .expect("supervisor-publishes-intent heading present");
        let window = &tmpl.content[start..];
        assert!(
            window.contains("agent.intent"),
            "section should mention agent.intent"
        );
        assert!(
            window.contains(
                ".git-paw/skills/coordination/scripts/broker.sh --agent orchestrator intent"
            ),
            "section should publish the intent through `broker.sh --agent orchestrator intent`"
        );
        assert!(
            window.contains("`files`")
                && window.contains("`summary`")
                && window.contains("`valid_for_seconds`"),
            "section should name the files, summary and valid_for_seconds the helper sends"
        );
    }

    /// drift 34 — supervisor skill instructs typing the answer into the
    /// agent with `sweep.sh tell` alongside the published answer, with the
    /// "agents do not poll" rationale (spec scenario "Supervisor skill
    /// instructs tmux-send-keys alongside agent.feedback answers").
    #[test]
    fn supervisor_skill_documents_sweep_tell_alongside_answer() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let start = tmpl
            .content
            .find("Send the answer to the agent pane too")
            .expect("drift-34 subsection should be present");
        let next_heading = tmpl.content[start + 1..]
            .find("\n### ")
            .map_or(tmpl.content.len(), |off| start + 1 + off);
        let section = &tmpl.content[start..next_heading];
        assert!(
            section.contains("sweep.sh tell"),
            "section should contain `sweep.sh tell`"
        );
        assert!(
            !section.contains("tmux send-keys -t"),
            "section must not type the answer with raw tmux send-keys"
        );
        assert!(
            section.contains("agent.answer"),
            "section should reference agent.answer in the same section"
        );
        let lowered_section = section.to_lowercase();
        assert!(
            lowered_section.contains("do not poll") || lowered_section.contains("don't poll"),
            "section should state the rationale (agents do not poll their inbox)"
        );
    }

    /// drift 37 — coordination skill documents the working-heartbeat cadence and
    /// the filesystem-watcher rationale.
    #[test]
    fn coordination_skill_documents_working_heartbeat() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("working heartbeat") || lowered.contains("heartbeat"),
            "coordination skill should contain a working-heartbeat heading"
        );
        assert!(
            tmpl.content.contains("every 5 tool uses"),
            "coordination skill should state the cadence as 'every 5 tool uses'"
        );
        assert!(
            tmpl.content.contains("agent.status"),
            "heartbeat reuses the agent.status shape — substring should be present"
        );
        let start = tmpl
            .content
            .find("Working heartbeat")
            .expect("Working heartbeat heading present");
        let next_heading = tmpl.content[start + 1..]
            .find("\n### ")
            .map_or(tmpl.content.len(), |off| start + 1 + off);
        let section = &tmpl.content[start..next_heading].to_lowercase();
        assert!(
            section.contains("filesystem watcher") || section.contains("watcher"),
            "heartbeat section should explain why the filesystem watcher is insufficient"
        );
    }

    /// drift 56 — supervisor skill documents the accept-edits `modified_files` audit
    /// step with explicit non-silent-approval guidance.
    #[test]
    fn supervisor_skill_documents_accept_edits_audit() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("accept-edits commits") || lowered.contains("accept edits"),
            "supervisor skill should contain an accept-edits audit heading"
        );
        assert!(
            tmpl.content.contains("modified_files"),
            "audit section should reference the modified_files payload field"
        );
        let start = tmpl
            .content
            .find("Verify accept-edits commits before merge")
            .expect("accept-edits audit heading present");
        let next_heading = tmpl.content[start + 1..]
            .find("\n### ")
            .map_or(tmpl.content.len(), |off| start + 1 + off);
        let section_lower = tmpl.content[start..next_heading].to_lowercase();
        assert!(
            section_lower.contains("out-of-scope"),
            "audit section should call out 'out-of-scope' edits"
        );
        assert!(
            section_lower.contains("shall not be silently")
                || section_lower.contains("not be silently auto-approved")
                || section_lower.contains("silently auto-approved"),
            "audit section should forbid silent auto-approval"
        );
    }

    /// drift 54 (optional 3.5) — coordination skill describes the slugify rule's
    /// effect: lowercase, non-allowed-char replacement (underscores included),
    /// the `agent-unnamed` empty fallback and the single-word `agent-` prefix.
    #[test]
    fn coordination_skill_describes_slugify_rule() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let start = tmpl
            .content
            .find("slugify_branch")
            .expect("slugify_branch should be named in the references section");
        let next_heading = tmpl.content[start + 1..]
            .find("\n### ")
            .map_or(tmpl.content.len(), |off| start + 1 + off);
        let section = &tmpl.content[start..next_heading];
        let section_lower = section.to_lowercase();
        assert!(
            section_lower.contains("lowercase"),
            "slugify rule should mention lowercase step"
        );
        assert!(
            section.contains("[a-z0-9]"),
            "slugify rule should describe the allowed char class"
        );
        assert!(
            section_lower.contains("underscore"),
            "slugify rule should say underscores become `-` in the agent_id"
        );
        assert!(
            !section.contains("[a-z0-9_]"),
            "slugify rule must not state the superseded underscore-preserving char class"
        );
        assert!(
            (section_lower.contains("fallback") || section_lower.contains("fall back"))
                && section.contains("agent-unnamed"),
            "slugify rule should describe the empty-fallback to `agent-unnamed`"
        );
        assert!(
            section.contains("agent-hotfix"),
            "slugify rule should show the single-word `agent-` prefix"
        );
    }

    // --- test-coverage-v0-5-0 -------------------------------------------------
    //
    // The following tests close per-scenario coverage gaps from the v0.5.0
    // archived spec set. See `openspec/changes/test-coverage-v0-5-0/tasks.md`.

    // Renders the supervisor skill with a representative set of substitutions.
    // Tests assert against the rendered output so any post-render
    // transformation regressions are caught.
    fn rendered_supervisor() -> String {
        let tmpl = resolve_embedded("supervisor").expect("supervisor skill resolves");
        render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        )
    }

    fn rendered_coordination() -> String {
        let tmpl = resolve_embedded("coordination").expect("coordination skill resolves");
        render(
            &tmpl,
            "feat/x",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        )
    }

    // Maps to scenario `Supervisor skill — lenient indicator framing` from
    // prompt-submit-fix. (task 3.3)
    #[test]
    fn supervisor_skill_paste_buffer_framing_is_lenient() {
        let content = rendered_supervisor();
        let lowered = content.to_lowercase();
        assert!(
            lowered.contains("even if"),
            "supervisor skill should frame recovery as attempted even when indicator absent; got:\n{content}"
        );
        assert!(
            lowered.contains("judgment"),
            "supervisor skill should describe applying judgment; got:\n{content}"
        );
        assert!(
            lowered.contains("long buffered text"),
            "supervisor skill should mention the long-buffered-text heuristic; got:\n{content}"
        );
    }

    // Maps to scenario `Coordination skill rejects pairwise over-coordination
    // patterns` from forward-coordination. (task 4.1)
    #[test]
    fn coordination_skill_rejects_pairwise_overcoordination() {
        let content = rendered_coordination();
        assert!(
            content.contains("pairwise"),
            "coordination skill should name `pairwise` under a MUST-NOT clause; got:\n{content}"
        );
        let lowered = content.to_lowercase();
        assert!(
            lowered.contains("explicit go-ahead"),
            "coordination skill should reject waiting for an explicit go-ahead; got:\n{content}"
        );
        assert!(
            lowered.contains("broker silence") || lowered.contains("block on broker silence"),
            "coordination skill should reject blocking on broker silence; got:\n{content}"
        );
    }

    // Maps to scenario `Verification/feedback wording separability` from
    // forward-coordination. (task 4.3)
    //
    // The two message types must be separately reachable — i.e. each lives in
    // its own bullet or heading. We assert their distinct anchor lines:
    // `- **agent.verified**` and `- **agent.feedback**`.
    #[test]
    fn coordination_skill_verified_and_feedback_substrings_independent() {
        let content = rendered_coordination();
        let verified_anchor = "- **`agent.verified`**";
        let feedback_anchor = "- **`agent.feedback`**";
        assert!(
            content.contains(verified_anchor),
            "coordination skill should anchor `agent.verified` in its own bullet; got:\n{content}"
        );
        assert!(
            content.contains(feedback_anchor),
            "coordination skill should anchor `agent.feedback` in its own bullet; got:\n{content}"
        );
        // The two anchors must not be on the same line.
        let v = content.find(verified_anchor).unwrap();
        let f = content.find(feedback_anchor).unwrap();
        let between = if v < f {
            &content[v..f]
        } else {
            &content[f..v]
        };
        assert!(
            between.contains('\n'),
            "the verified and feedback bullets must be on separate lines; got slice:\n{between}"
        );
    }

    // Maps to scenario `Supervisor skill specifies the ordering` from
    // governance-context. (task 10.1)
    //
    // Ordering invariant: Spec Audit Procedure < Governance verification <
    // the publish step that emits `agent.verified`.
    #[test]
    fn supervisor_skill_governance_after_spec_audit_before_verified() {
        let content = rendered_supervisor();
        let spec_audit = content
            .find("Spec Audit Procedure")
            .expect("Spec Audit Procedure heading present in supervisor skill");
        let governance = content
            .find("Governance verification")
            .expect("Governance verification heading present in supervisor skill");
        // The closest publish step emitting `agent.verified` after the
        // governance heading is the next occurrence of `agent.verified`.
        let verified_after = content[governance..]
            .find("agent.verified")
            .map(|o| governance + o)
            .expect("agent.verified mention after Governance verification");

        assert!(
            spec_audit < governance,
            "Spec Audit Procedure should appear before Governance verification \
             (spec_audit={spec_audit}, governance={governance})"
        );
        assert!(
            governance < verified_after,
            "Governance verification should appear before the next agent.verified \
             publish step (governance={governance}, verified_after={verified_after})"
        );
    }

    // Maps to scenario `Coordination skill states agent.done timing for
    // consolidated worktrees` from spec-kit-format. (task 11.6)
    #[test]
    fn coordination_skill_consolidated_agent_done_timing() {
        let content = rendered_coordination();
        let start = content
            .find("consolidated worktree")
            .or_else(|| content.find("Consolidated worktree"))
            .expect("coordination skill should have a consolidated-worktree section");
        let section = &content[start..];
        let lowered = section.to_lowercase();
        assert!(
            lowered.contains("agent.done") || lowered.contains("agent.artifact"),
            "consolidated-worktree section should describe agent.done timing; got:\n{section}"
        );
        assert!(
            section.contains("- [x]"),
            "consolidated-worktree section should require every task to show - [x]; got:\n{section}"
        );
        assert!(
            lowered.contains("every task") || lowered.contains("every"),
            "consolidated-worktree section should make the rule cover every task; got:\n{section}"
        );
    }

    /// drift 55 (optional 3.6) — supervisor-publishes-intent section cross-references
    /// the agent-side `Before you start editing` flow in `coordination.md`.
    #[test]
    fn supervisor_skill_cross_references_agent_intent_flow() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let start = tmpl
            .content
            .find("Orchestrator publishes agent.intent")
            .expect("supervisor-publishes-intent heading present");
        let next_heading = tmpl.content[start + 1..]
            .find("\n### ")
            .map_or(tmpl.content.len(), |off| start + 1 + off);
        let section = &tmpl.content[start..next_heading];
        assert!(
            section.contains("Before you start editing"),
            "supervisor-publishes-intent section should cross-reference the agent-side \
             `Before you start editing` heading"
        );
        assert!(
            section.contains("coordination.md"),
            "cross-reference should name the coordination skill file"
        );
    }

    // ---------------------------------------------------------------------------
    // supervisor-as-pane-followups: skill-content tests
    // (tasks 8.3, 8.4, 8a.4-8a.7, 8b.7-8b.12)
    // ---------------------------------------------------------------------------

    fn render_supervisor() -> String {
        let tmpl = resolve_embedded("supervisor").expect("resolve supervisor template");
        render(
            &tmpl,
            "supervisor",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands {
                test_command: Some("just check"),
                ..Default::default()
            },
            &[],
            CliFamily::Generic,
        )
    }

    /// The `## Reference: <path>` section of a full-package document, up to
    /// the next reference or the end.
    fn reference_section<'a>(document: &'a str, path: &str) -> &'a str {
        let heading = format!("## Reference: {path}\n");
        let start = document
            .find(&heading)
            .unwrap_or_else(|| panic!("the package carries `{path}`"));
        let rest = &document[start + heading.len()..];
        let end = rest.find("\n## Reference: ").unwrap_or(rest.len());
        &rest[..end]
    }

    /// 8.3 (as amended by broker-helper-full-surface) — the resolved supervisor
    /// skill publishes its boot self-register `agent.status` through the
    /// bundled `sweep.sh status-publish` helper (which sets
    /// `agent_id = "supervisor"` internally), NOT a raw curl, and does NOT
    /// self-report a `cli` field (git-paw pre-fills the CLI authoritatively at
    /// launch — a self-reported guess once clobbered the seed).
    #[test]
    fn supervisor_skill_self_register_via_helper_omits_cli_field() {
        let rendered = render_supervisor();
        let start = rendered
            .find("Bootstrap")
            .expect("Bootstrap section heading present");
        let next = rendered[start..]
            .find("### Poll session status and messages")
            .map_or(rendered.len(), |p| start + p);
        let section = &rendered[start..next];
        assert!(
            section.contains("agent.status"),
            "bootstrap section must publish agent.status; got:\n{section}"
        );
        assert!(
            section.contains("sweep.sh status-publish --phase baseline"),
            "bootstrap must self-register via `sweep.sh status-publish --phase baseline`; got:\n{section}"
        );
        assert!(
            !section.contains("\"type\":\"agent.status\""),
            "bootstrap must not self-register via a raw agent.status curl; got:\n{section}"
        );
        assert!(
            !section.contains("\"cli\""),
            "bootstrap payload must NOT self-report a cli field (git-paw pre-fills it); got:\n{section}"
        );
    }

    /// broker-helper-full-surface task 4.4 / agent-broker-helper scenario
    /// "supervisor skill contains no raw agent.status curl" + supervisor-
    /// introspection scenario "Phase emission examples use the helper, not raw
    /// curl": the rendered supervisor skill SHALL contain NO `/publish` example
    /// whose body is an `agent.status`, and the boot / audit / checkpoint /
    /// final-summary emissions SHALL each use `sweep.sh status-publish`.
    #[test]
    fn supervisor_skill_routes_every_agent_status_through_helper() {
        let rendered = render_supervisor();
        assert!(
            !rendered.contains("\"type\":\"agent.status\""),
            "supervisor.md must contain no raw agent.status /publish body — \
             every supervisor agent.status routes through sweep.sh status-publish"
        );
        for needle in [
            "sweep.sh status-publish --phase baseline", // boot self-register
            "sweep.sh status-publish --phase audit --detail", // introspection audit example
            "sweep.sh status-publish --phase checkpoint --detail", // stream-timeout checkpoint
            "sweep.sh status-publish \"merge orchestration complete", // final-summary status
        ] {
            assert!(
                rendered.contains(needle),
                "supervisor.md must route its agent.status emission via `{needle}`"
            );
        }
    }

    /// 8.4 — bootstrap section names this as the FIRST action after
    /// reading the skill / AGENTS.md, not a "you may" suggestion.
    #[test]
    fn supervisor_skill_self_register_is_first_action() {
        let rendered = render_supervisor();
        let pos_bootstrap = rendered
            .find("Bootstrap")
            .expect("Bootstrap heading present");
        let section_end = rendered[pos_bootstrap..]
            .find("### Poll session status and messages")
            .map_or(rendered.len(), |p| pos_bootstrap + p);
        let section = &rendered[pos_bootstrap..section_end];
        let lower = section.to_lowercase();
        assert!(
            lower.contains("first action") || lower.contains("very first"),
            "bootstrap section must state this is the agent's first action; got:\n{section}"
        );
    }

    /// 8a.4 — Watch section explicitly mentions per-iteration sweeping.
    #[test]
    fn supervisor_skill_watch_mentions_per_iteration_sweep() {
        let rendered = render_supervisor();
        let start = rendered
            .find("**Watch**")
            .expect("Watch step heading present");
        let end = rendered[start..]
            .find("Stall detection")
            .map_or(rendered.len(), |p| start + p);
        let section = &rendered[start..end];
        let lower = section.to_lowercase();
        // GP-33: the Watch step blocks on the event cursor; an attended
        // session runs `detect-stuck` each time a read returns.
        assert!(
            section.contains("sweep.sh events")
                && lower.contains("each time your event read returns"),
            "Watch section must follow the event cursor and sweep for prompts on each read; got:\n{section}"
        );
    }

    /// 8a.5 — the Rules section's permission bullet relays prompts to the
    /// human and names no approvable command family
    /// (`supervisor-skill-discipline` / *Escalation-first, no blanket-approve
    /// when a drive loop is running*).
    #[test]
    fn supervisor_skill_rules_bullet_relays_rather_than_absorbs() {
        let rendered = render_supervisor();
        let start = rendered.find("### Rules").expect("Rules section present");
        let end = rendered[start..]
            .find("\n### ")
            .map_or(rendered.len(), |p| start + p + 1);
        let section = &rendered[start..end];
        let lower = section.to_lowercase();
        assert!(
            lower.contains("relay permission prompts"),
            "Rules must instruct relaying permission prompts; got:\n{section}"
        );
        assert!(
            lower.contains("never approve on your own judgment"),
            "Rules must forbid approving on the supervisor's own judgment; got:\n{section}"
        );
        assert!(
            lower.contains("only when the human"),
            "the approve must be conditioned on the human's explicit instruction; got:\n{section}"
        );
        for forbidden in [
            "absorb routine approval",
            "rubber-stamp",
            "routine families come from",
        ] {
            assert!(
                !lower.contains(forbidden),
                "Rules must not carry the retired absorption framing; found `{forbidden}` in:\n{section}"
            );
        }
    }

    /// 8a.6 — Rules bullet also enumerates at least two non-routine
    /// escalation cases.
    #[test]
    fn supervisor_skill_rules_bullet_enumerates_escalation_cases() {
        let rendered = render_supervisor();
        let start = rendered.find("### Rules").expect("Rules section present");
        let end = rendered[start..]
            .find("### Auto-approve permission prompts")
            .map_or(rendered.len(), |p| start + p);
        let section = &rendered[start..end];
        let lower = section.to_lowercase();
        let mut hits = 0;
        for case in [
            "cross-agent conflict",
            "destructive",
            "scope",
            "spec decisions",
            "novel",
        ] {
            if lower.contains(case) {
                hits += 1;
            }
        }
        assert!(
            hits >= 2,
            "Rules bullet must enumerate at least 2 escalation cases; only {hits} found in:\n{section}",
        );
    }

    /// 8a.7 — Watch section contains the phrase "every iteration" or
    /// "every monitoring" (verbatim).
    #[test]
    fn supervisor_skill_contains_every_iteration_phrase() {
        let rendered = render_supervisor();
        let lower = rendered.to_lowercase();
        assert!(
            lower.contains("every iteration") || lower.contains("every monitoring"),
            "skill must contain 'every iteration' or 'every monitoring' phrasing somewhere",
        );
    }

    /// 8b.7 — supervisor skill contains the five gate names in order.
    #[test]
    fn supervisor_skill_enumerates_five_gates_in_order() {
        let rendered = render_supervisor();
        let pos = |needle: &str| {
            rendered
                .find(needle)
                .unwrap_or_else(|| panic!("gate '{needle}' not found in supervisor skill"))
        };
        let pos_testing = pos("**Testing**");
        let pos_regression = pos("**Regression analysis**");
        let pos_spec = pos("**Spec audit**");
        let pos_doc = pos("**Doc audit**");
        let pos_security = pos("**Security audit**");
        assert!(
            pos_testing < pos_regression
                && pos_regression < pos_spec
                && pos_spec < pos_doc
                && pos_doc < pos_security,
            "five gates must appear in order Testing < Regression < Spec < Doc < Security; \
             got positions Testing={pos_testing} Regression={pos_regression} \
             Spec={pos_spec} Doc={pos_doc} Security={pos_security}",
        );
    }

    /// 8b.8 — §7 Verify-or-feedback's `agent.verified` example body
    /// mentions all five gate names.
    #[test]
    fn supervisor_skill_verified_message_enumerates_five_gates() {
        let rendered = render_supervisor();
        // Anchor on §7 specifically — the supervisor skill has an earlier
        // `agent.verified` example near the top of the file that pre-dates
        // the five-gate restructure.
        let verify_start = rendered
            .find("**Verify or feedback**")
            .expect("Verify or feedback step present");
        let window = &rendered[verify_start..];
        let lower = window.to_lowercase();
        for needle in [
            "testing",
            "regression",
            "spec audit",
            "doc audit",
            "security audit",
        ] {
            assert!(
                lower.contains(needle),
                "§7 Verify-or-feedback must mention '{needle}'; got window:\n{window}",
            );
        }
    }

    /// 8b.9 — §7's `agent.feedback` examples mention the gate-name
    /// convention with at least three of the five gates shown. The
    /// supervisor skill now wraps feedback through
    /// `.git-paw/skills/orchestrator/scripts/sweep.sh feedback-gate <agent> <gate> <msg>`,
    /// so a gate name passed as the second argument satisfies the
    /// convention equivalently to a bracketed `[gate]` prefix.
    #[test]
    fn supervisor_skill_feedback_example_uses_gate_name_prefixes() {
        let rendered = render_supervisor();
        let verify_start = rendered
            .find("**Verify or feedback**")
            .expect("Verify or feedback step present");
        // Cap the window at the next top-level section so we don't bleed
        // into "Spec Audit Procedure".
        let end = rendered[verify_start..]
            .find("\n### ")
            .map_or(rendered.len(), |p| verify_start + p);
        let window = &rendered[verify_start..end];
        let mut hits = 0;
        for (bracketed, helper_arg) in [
            ("[testing]", " testing "),
            ("[regression]", " regression "),
            ("[spec audit]", " \"spec audit\" "),
            ("[doc audit]", " \"doc audit\" "),
            ("[security audit]", " \"security audit\" "),
        ] {
            if window.contains(bracketed)
                || window.contains(&format!("feedback-gate __FILL_IN_AGENT_ID__{helper_arg}"))
            {
                hits += 1;
            }
        }
        assert!(
            hits >= 3,
            "§7 agent.feedback example must show at least 3 gates (bracketed or helper-arg); \
             only {hits} found in:\n{window}",
        );
    }

    /// 8b.10 — Doc audit gate enumerates the doc-surface categories any
    /// project might carry. v0.6.0+ uses language-neutral wording instead
    /// of Rust-specific surfaces (was `docs/src/`, `rustdoc`); the
    /// equivalents now are "user-guide pages" + the configured
    /// `{{DOC_TOOL_COMMAND}}` placeholder for the API-doc generator.
    #[test]
    fn supervisor_skill_doc_audit_enumerates_surfaces() {
        let rendered = render_supervisor();
        let section = reference_section(&rendered, "references/gates/doc-audit.md");
        let mut hits = 0;
        for surface in [
            "user-guide",
            "README.md",
            "AGENTS.md",
            "--help",
            "doc_tool_command",
        ] {
            if section.contains(surface) {
                hits += 1;
            }
        }
        assert!(
            hits >= 4,
            "Doc audit must enumerate at least 4 of 5 doc-surface categories; only {hits} found in:\n{section}",
        );
    }

    /// 8b.11 — Security audit gate enumerates at least 4 of 6 OWASP
    /// categories AND mentions the `unwrap()`/`expect()` rule.
    #[test]
    fn supervisor_skill_security_audit_enumerates_owasp_categories() {
        let rendered = render_supervisor();
        let section = reference_section(&rendered, "references/gates/security-audit.md");
        let lower = section.to_lowercase();
        let mut hits = 0;
        for cat in [
            "command injection",
            "xss",
            "sql injection",
            "path traversal",
            "unvalidated external input",
            "secret leakage",
        ] {
            if lower.contains(cat) {
                hits += 1;
            }
        }
        assert!(
            hits >= 4,
            "Security audit must enumerate at least 4 of 6 OWASP categories; only {hits} found in:\n{section}",
        );
        assert!(
            section.contains("unwrap()") || section.contains("expect()"),
            "Security audit must mention the unwrap()/expect() rule; got:\n{section}",
        );
    }

    /// 8b.12 — Governance verification sub-step is preserved (`DoD`,
    /// ADRs, `security.md`, `test-strategy.md`, `constitution.md` still present).
    #[test]
    fn supervisor_skill_governance_verification_substep_preserved() {
        let rendered = render_supervisor();
        let start = rendered
            .find("Governance verification")
            .expect("Governance verification sub-step still present");
        let end = (start + 2000).min(rendered.len());
        let section = &rendered[start..end];
        for needle in [
            "DoD",
            "ADR",
            "security.md",
            "test-strategy.md",
            "constitution.md",
        ] {
            assert!(
                section.contains(needle),
                "governance sub-step must still reference '{needle}'; got:\n{section}",
            );
        }
    }

    // ---------------------------------------------------------------------------
    // coordination-skill-followups-2: skill-content tests
    // (tasks 1.3, 2.3, 2.4, 3.3)
    // ---------------------------------------------------------------------------

    /// Spec `agent-skills` / "Coordination skill SHALL teach per-group commit
    /// cadence": the coordination skill names the per-group cadence and defers
    /// commit-message FORMAT entirely to the host project's `AGENTS.md`. It does
    /// NOT present a Conventional-Commits prefix as git-paw's example, default,
    /// or recommendation — Conventional Commits is git-paw's OWN repo convention
    /// (it lives only in git-paw's injected `AGENTS.md`, never in the asset the
    /// binary exports to every consumer).
    #[test]
    fn coordination_skill_documents_commit_cadence() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("commit cadence") || lowered.contains("per-group commit cadence"),
            "coordination skill should have a heading naming the commit-cadence concept; \
             got:\n{}",
            tmpl.content
        );
        assert!(
            lowered.contains("group") || lowered.contains("section"),
            "commit-cadence section should mention the GROUP/section grain"
        );
        // De-opinionated: the section defers commit-message format to the host
        // project's `AGENTS.md` instead of mandating, defaulting to, or
        // recommending one.
        assert!(
            lowered.contains("agents.md"),
            "commit-cadence section should reference the project's AGENTS.md as the \
             source of commit-message conventions"
        );
        // The exported asset SHALL NOT present a Conventional-Commits prefix as
        // git-paw's example, default, or recommendation. Any commit example the
        // section needs (e.g. the `(part N of M)` split) uses a format-neutral
        // subject with no convention-specific prefix.
        let has_conventional_prefix = ["feat(", "fix(", "docs(", "test(", "chore("]
            .iter()
            .any(|p| tmpl.content.contains(p));
        assert!(
            !has_conventional_prefix,
            "commit-cadence section must NOT show a Conventional-Commits prefix \
             (feat(/fix(/…) — defer message format to the project's AGENTS.md and \
             use only format-neutral commit examples"
        );
    }

    /// 2.3 — coordination skill explicitly forbids the coding agent from
    /// invoking `/opsx:verify` and `/opsx:archive`.
    #[test]
    fn coordination_skill_forbids_opsx_verify_and_archive() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            tmpl.content.contains("/opsx:verify"),
            "coordination skill should name `/opsx:verify` literally"
        );
        assert!(
            tmpl.content.contains("/opsx:archive"),
            "coordination skill should name `/opsx:archive` literally"
        );
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("off-limits")
                || lowered.contains("do not invoke")
                || lowered.contains("shall not")
                || lowered.contains("supervisor's job"),
            "coordination skill should state both are not the coding agent's responsibility"
        );
    }

    /// 2.4 — coordination skill names `agent.artifact` as the terminal action
    /// with status "done" or "committed".
    #[test]
    fn coordination_skill_names_terminal_action() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            tmpl.content.contains("agent.artifact"),
            "coordination skill should name `agent.artifact` as the terminal publish"
        );
        assert!(
            tmpl.content.contains("\"done\"") || tmpl.content.contains("\"committed\""),
            "coordination skill should reference status: \"done\" or \"committed\""
        );
    }

    /// 3.3 — supervisor skill teaches `pane_current_path` as the canonical
    /// pane→agent resolution mechanism.
    #[test]
    fn supervisor_skill_documents_pane_current_path_resolution() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        assert!(
            tmpl.content.contains("tmux display-message"),
            "supervisor skill should show the tmux display-message command"
        );
        assert!(
            tmpl.content.contains("pane_current_path"),
            "supervisor skill should name pane_current_path literally"
        );
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("not alphabetical")
                || lowered.contains("not sorted alphabetically")
                || lowered.contains("are not alphabetical"),
            "supervisor skill should warn against alphabetical pane-index assumptions"
        );
        assert!(
            lowered.contains("cli-argument order")
                || lowered.contains("cli argument order")
                || lowered.contains("argument order"),
            "supervisor skill should warn against CLI-argument-order pane-index assumptions"
        );
    }

    /// The §1.5 launch-time pane sweep step, lower-cased with whitespace
    /// collapsed so substring scans survive line rewrapping. Runs from the
    /// `1.5` heading to the next top-level workflow step.
    fn launch_sweep_window() -> String {
        let tmpl = resolve_embedded("supervisor").expect("supervisor skill resolves");
        let lowered = tmpl.content.to_lowercase();
        let start = lowered
            .find("launch-time pane sweep")
            .or_else(|| lowered.find("launch sweep"))
            .expect("launch-time pane sweep heading should be present");
        let rest = &lowered[start..];
        let end = rest.find("\n2. **watch**").unwrap_or(rest.len());
        rest[..end].split_whitespace().collect::<Vec<_>>().join(" ")
    }

    // skill-agent / Scenario: Supervisor skill mentions proactive launch-time
    // permission sweep.
    #[test]
    fn supervisor_skill_documents_proactive_launch_sweep() {
        let window = launch_sweep_window();
        assert!(
            window.contains("immediately after attaching")
                || window.contains("first-few-seconds")
                || window.contains("first few seconds"),
            "launch sweep should link the sweep to the first-few-seconds-after-attach window",
        );
    }

    // skill-agent / Scenario: Supervisor skill relays permission prompts to
    // the human.
    #[test]
    fn supervisor_skill_launch_sweep_relays_prompts_to_the_human() {
        let window = launch_sweep_window();
        assert!(
            window.contains("relay it to the human"),
            "launch sweep must instruct relaying the prompt to the human; window:\n{window}",
        );
        assert!(
            window.contains("naming the agent and the pending command"),
            "the relay must name the agent and the pending command; window:\n{window}",
        );
        assert!(
            window.contains("sweep.sh approve"),
            "launch sweep must name the explicit approve helper; window:\n{window}",
        );
        assert!(
            window.contains("only when the human") && window.contains("explicitly tells you"),
            "the approve must be conditioned on the human's explicit instruction; window:\n{window}",
        );
    }

    // skill-agent / Scenario: Supervisor skill does not rely on a background
    // approver.
    #[test]
    fn supervisor_skill_launch_sweep_does_not_rely_on_a_background_approver() {
        let window = launch_sweep_window();
        assert!(
            !window.contains("auto_approve"),
            "launch sweep must not cross-reference an [supervisor.auto_approve] poll thread; window:\n{window}",
        );
        assert!(
            !window.contains("poll thread"),
            "launch sweep must not reference a background poll thread; window:\n{window}",
        );
        assert!(
            window.contains("no git-paw component approves prompts in the background"),
            "launch sweep must state that nothing approves prompts in the background; window:\n{window}",
        );
    }

    // coordination-skill-followups: when the supervisor sends an
    // `agent.feedback` answer to a peer's `agent.question`, it must
    // dual-write via `tmux send-keys` AND cross-reference the
    // paste-buffer recovery sub-case for long answers. The test below
    // asserts that cross-reference is present in the send-keys section.
    // v0-5-0-audit-cleanup task 8.1.

    #[test]
    fn supervisor_skill_paste_buffer_cross_ref_in_send_keys_section() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        let lowered = tmpl.content.to_lowercase();
        // Anchor on the "send the answer to the agent pane too" heading
        // — that's the section drift-34 owns. Fall back to a substring
        // unique to the section if the heading wording shifts.
        let start = lowered
            .find("send the answer to the agent pane")
            .or_else(|| lowered.find("agents do not poll their inbox"))
            .expect("send-keys-alongside-agent.feedback section should be present");
        let window_end = (start + 2200).min(lowered.len());
        let window = &lowered[start..window_end];

        assert!(
            window.contains("paste-buffer")
                || window.contains("paste buffer")
                || window.contains("follow-up enter")
                || window.contains("follow-up `enter`"),
            "send-keys-alongside-feedback section must cross-reference paste-buffer recovery / follow-up Enter for long answers",
        );
    }

    // coordination-skill-followups-2: the `pane_current_path` resolution
    // section must contain a warning against using `git paw status`
    // output order as a pane→agent mapping source. The dashboard and
    // status output are alphabetically sorted by the broker and have no
    // relationship to the launcher's pane assignment.
    // v0-5-0-audit-cleanup task 8.2.

    #[test]
    fn supervisor_skill_warns_against_git_paw_status_ordering() {
        let tmpl = resolve_embedded("supervisor").unwrap();
        // Case-sensitive search first for the literal `git paw status`
        // substring, then case-insensitive for the surrounding warning.
        assert!(
            tmpl.content.contains("git paw status"),
            "supervisor skill should reference `git paw status` by name when warning against using its ordering as a mapping source",
        );

        let lowered = tmpl.content.to_lowercase();
        let start = lowered
            .find("pane_current_path")
            .expect("pane_current_path resolution section should be present");
        let window_end = (start + 2500).min(lowered.len());
        let window = &lowered[start..window_end];

        assert!(
            window.contains("git paw status"),
            "the warning against `git paw status` ordering must appear within the pane_current_path resolution section",
        );
        assert!(
            window.contains("shall not be inferred")
                || window.contains("must not")
                || window.contains("not be inferred")
                || window.contains("not used as a mapping")
                || window.contains("no relationship"),
            "section must forbid using `git paw status` order as a mapping source",
        );
    }

    // === coordination-context-budget: context-budget skill content ===

    /// Spec "Context budget section in coordination skill" /
    /// "Section placement after 'While you're editing'": the coordination
    /// skill SHALL contain a "Context budget" heading and it SHALL appear
    /// after the v0.5.0 "While you're editing" heading.
    #[test]
    fn coordination_skill_contains_context_budget_after_while_editing() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let editing = tmpl
            .content
            .find("While you're editing")
            .expect("coordination skill should contain 'While you're editing' heading");
        let budget = tmpl
            .content
            .find("### Context budget")
            .expect("coordination skill should contain a 'Context budget' heading");
        assert!(
            budget > editing,
            "the 'Context budget' section must appear after the 'While you're editing' section"
        );
    }

    /// Spec "Context budget section in coordination skill" /
    /// "Section exists with the three topics": the section covers the
    /// residual-budget heuristic, the named moments, and the
    /// commit-before-compact discipline.
    #[test]
    fn coordination_skill_context_budget_covers_three_topics() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("residual-budget heuristic"),
            "context-budget section should cover the residual-budget heuristic"
        );
        assert!(
            lowered.contains("when to compact, clear, or summarise"),
            "context-budget section should cover the named compact/clear/summarise moments"
        );
        assert!(
            lowered.contains("commit before you compact"),
            "context-budget section should cover the commit-before-compact discipline"
        );
    }

    /// Spec "Residual-budget heuristic" / "Heuristic stated in prose": the
    /// "at least 60% free post-boot" target is phrased as prose, and no new
    /// config field is introduced in the section.
    #[test]
    fn coordination_skill_residual_budget_heuristic_in_prose() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let start = tmpl
            .content
            .find("### Context budget")
            .expect("context-budget section present");
        let end = tmpl.content[start..]
            .find("### Check for messages")
            .map_or(tmpl.content.len(), |o| start + o);
        let section = &tmpl.content[start..end];
        let lowered = section.to_lowercase();
        assert!(
            lowered.contains("60%") && lowered.contains("free"),
            "residual-budget heuristic should reference keeping ~60% of the window free"
        );
        assert!(
            lowered.contains("heuristic"),
            "residual-budget guidance should be framed as a heuristic"
        );
        assert!(
            lowered.contains("no config field")
                || lowered.contains("there is no\nconfig field")
                || lowered.contains("there is no config field"),
            "the section should state there is no config field for the ratio"
        );
    }

    /// Spec "Three named moments to compact / clear / summarise" /
    /// "Three moments documented in priority order": the three moments
    /// appear in the documented order, each with its action labelled.
    #[test]
    fn coordination_skill_three_moments_in_priority_order() {
        let tmpl = resolve_embedded("coordination").unwrap();
        let content = &tmpl.content;
        let scenario = content
            .find("After each spec scenario completes")
            .expect("first moment present");
        let working_set = content
            .find("working set grows past")
            .expect("second moment present");
        let switching = content
            .find("switching between sub-tasks")
            .expect("third moment present");
        assert!(
            scenario < working_set && working_set < switching,
            "the three named moments must appear in the documented priority order"
        );

        // Each moment labels its associated action (compact for 1 & 2,
        // clear for 3). Check the action label sits near its moment.
        let first = &content[scenario..working_set];
        let second = &content[working_set..switching];
        let third = &content[switching..(switching + 300).min(content.len())];
        assert!(
            first.to_lowercase().contains("compact"),
            "moment 1 should be labelled with the compact action"
        );
        assert!(
            second.to_lowercase().contains("compact"),
            "moment 2 should be labelled with the compact action"
        );
        assert!(
            third.to_lowercase().contains("clear"),
            "moment 3 should be labelled with the clear action"
        );
    }

    /// Spec "Commit-before-compact discipline" /
    /// "Discipline stated explicitly with safety rationale": the rule is a
    /// clearly-marked statement paired with a rationale about why ordering
    /// matters.
    #[test]
    fn coordination_skill_states_commit_before_compact_discipline() {
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(
            tmpl.content
                .contains("**Never compact, clear, or summarise without first committing"),
            "commit-before-compact discipline should be a bold, explicit statement"
        );
        let lowered = tmpl.content.to_lowercase();
        assert!(
            lowered.contains("agent.artifact"),
            "the discipline should mention publishing an agent.artifact as the alternative to committing"
        );
        assert!(
            lowered.contains("can't recover") || lowered.contains("cannot recover"),
            "the discipline should pair the rule with a safety rationale about recoverability"
        );
    }

    /// The context-budget section of the coordination skill rendered for an
    /// agent of `family`.
    fn context_budget_section(family: CliFamily) -> String {
        let tmpl = resolve_embedded("coordination").unwrap();
        let rendered = render(
            &tmpl,
            "feat/x",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            family,
        );
        let start = rendered
            .find("### Context budget")
            .expect("context-budget section present");
        let rest = &rendered[start..];
        let end = rest[4..].find("\n### ").map_or(rest.len(), |e| e + 4);
        rest[..end].to_string()
    }

    /// Spec skill-agent "Compact mechanism for the agent's own CLI" /
    /// Scenario "Claude-family agent sees its slash commands".
    #[test]
    fn claude_family_agent_sees_its_slash_commands() {
        let section = context_budget_section(CliFamily::Claude);
        let mechanism = &section[section
            .find("#### Per-CLI mechanism")
            .expect("mechanism subsection present")..];
        assert!(
            mechanism.contains("compacts with `/compact`")
                && mechanism.contains("clears with `/clear`"),
            "a claude-family agent should be told /compact and /clear: {mechanism}"
        );
        assert!(
            !mechanism.contains("/save") && !mechanism.contains("| other |"),
            "a claude-family agent should see only its own CLI's mechanism: {mechanism}"
        );
    }

    /// Spec skill-agent "Compact mechanism for the agent's own CLI" /
    /// Scenario "Codex-family agent sees its slash commands".
    #[test]
    fn codex_family_agent_sees_its_slash_commands() {
        let section = context_budget_section(CliFamily::Codex);
        let mechanism = &section[section
            .find("#### Per-CLI mechanism")
            .expect("mechanism subsection present")..];
        for command in [
            "compacts with `/compact`",
            "clears with `/clear`",
            "`/new` starts",
        ] {
            assert!(
                mechanism.contains(command),
                "a codex-family agent should be told {command}: {mechanism}"
            );
        }
        assert!(
            !mechanism.contains("/save"),
            "a codex-family agent should see only its own CLI's mechanism: {mechanism}"
        );
    }

    /// Spec skill-agent "Compact mechanism for the agent's own CLI" /
    /// Scenario "Generic fallback points users at their CLI's equivalent".
    #[test]
    fn generic_fallback_points_users_at_their_clis_equivalent() {
        let coordination = bundled_package("coordination").unwrap();
        let without_fragment: Vec<CliFamily> = CliFamily::ALL
            .into_iter()
            .filter(|f| {
                !coordination
                    .assets
                    .iter()
                    .any(|a| a.path == FragmentSlot::Skill.path(*f))
            })
            .chain(std::iter::once(CliFamily::Generic))
            .collect();
        assert!(
            without_fragment.len() > 1,
            "some family has no skill fragment"
        );
        for family in without_fragment {
            let section = context_budget_section(family);
            let mechanism = &section[section
                .find("#### Per-CLI mechanism")
                .expect("mechanism subsection present")..];
            assert!(
                mechanism.contains("/compact")
                    && mechanism.contains("/save")
                    && mechanism.contains("/reset"),
                "{family}: the fallback should point at the CLI's /compact, /save, or /reset \
                 equivalent: {mechanism}"
            );
            assert!(
                !mechanism.contains("| `claude` |"),
                "{family}: no CLI table remains: {mechanism}"
            );
        }
    }

    // --- opsx role-gating skill sections (opsx-role-gating 2.3, 7.3, 1a.4) ---

    use crate::specs::SpecBackendKind;

    fn render_skill(name: &str, backends: &[SpecBackendKind]) -> String {
        let tmpl = resolve_embedded(name).unwrap_or_else(|_| panic!("resolve {name}"));
        render(
            &tmpl,
            if name == "supervisor" {
                "supervisor"
            } else {
                "feat/x"
            },
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            backends,
            CliFamily::Generic,
        )
    }

    // docs-fetch-skill scenario "the skill instructs invoking the helper, not
    // raw curl": the RENDERED docs-fetch skill directs the agent to the
    // docs-fetch helper (find then get) and never hands the agent a raw curl
    // command to the docs site.
    #[test]
    fn docs_fetch_skill_instructs_helper_not_raw_curl() {
        let out = render_skill("docs-fetch", &[]);
        assert!(
            out.contains(".git-paw/skills/docs-fetch/scripts/docs-fetch.sh find"),
            "rendered docs-fetch skill should instruct the `find` op via the helper"
        );
        assert!(
            out.contains(".git-paw/skills/docs-fetch/scripts/docs-fetch.sh get"),
            "rendered docs-fetch skill should instruct the `get` op via the helper"
        );
        // No raw curl command to the docs site: the skill may mention the word
        // `curl` to forbid it, but must never emit an actual curl invocation.
        assert!(
            !out.contains("curl http") && !out.contains("curl -"),
            "docs-fetch skill must not instruct constructing a raw curl to the docs site"
        );
    }

    // docs-fetch-skill scenario "fetch failure does not block the agent": the
    // rendered skill tells the agent to continue its task without the docs
    // when a lookup fails.
    #[test]
    fn docs_fetch_skill_instructs_degrade_gracefully() {
        let out = render_skill("docs-fetch", &[]).to_lowercase();
        assert!(
            out.contains("continue your task without the docs"),
            "docs-fetch skill must instruct the agent to proceed without the docs on failure"
        );
    }

    #[test]
    fn coordination_lists_forbidden_commands_under_openspec() {
        let out = render_skill("coordination", &[SpecBackendKind::OpenSpec]);
        assert!(
            out.contains("Commands you must not run"),
            "coordination must carry the forbidden-command section"
        );
        assert!(out.contains("/opsx:verify"), "lists /opsx:verify");
        assert!(out.contains("/opsx:archive"), "lists /opsx:archive");
        assert!(
            out.contains("orchestrator-only"),
            "names the commands orchestrator-only"
        );
        assert!(
            out.contains("role-gating guard"),
            "references the role-gating guard"
        );
    }

    #[test]
    fn supervisor_has_must_must_not_section_under_openspec() {
        let out = render_skill("supervisor", &[SpecBackendKind::OpenSpec]);
        assert!(
            out.contains("Commands you must run (not coding agents)"),
            "supervisor must carry the supervisor-only section"
        );
        assert!(out.contains("/opsx:verify") && out.contains("/opsx:archive"));
        // MUST / MUST NOT framing.
        assert!(out.contains("MUST") && out.contains("MUST NOT"));
        // Instruction to call out violations via agent.feedback.
        let idx = out
            .find("Commands you must run (not coding agents)")
            .expect("section present");
        let section = &out[idx..];
        assert!(
            section.contains("agent.feedback"),
            "section instructs calling out violations via agent.feedback"
        );
    }

    #[test]
    fn supervisor_has_revert_flow_under_openspec() {
        let out = render_skill("supervisor", &[SpecBackendKind::OpenSpec]);
        assert!(
            out.contains("Handling an opsx-role-gating revert request"),
            "merge-orchestration carries the revert-request flow"
        );
        assert!(out.contains("git revert"), "teaches git revert");
        assert!(
            out.contains("auto_revert"),
            "references the [orchestrator] auto_revert opt-out"
        );
    }

    #[test]
    fn opsx_sections_omitted_under_non_openspec_engines() {
        for backends in [
            vec![SpecBackendKind::Markdown],
            vec![SpecBackendKind::SpecKit],
            vec![],
        ] {
            let coord = render_skill("coordination", &backends);
            assert!(
                !coord.contains("Commands you must not run"),
                "coordination forbidden section must be omitted for {backends:?}"
            );
            assert!(
                !coord.contains("/opsx:"),
                "no /opsx:* literal may leak into coordination for {backends:?}"
            );
            let sup = render_skill("supervisor", &backends);
            assert!(
                !sup.contains("Commands you must run (not coding agents)"),
                "supervisor-only section must be omitted for {backends:?}"
            );
            assert!(
                !sup.contains("Handling an opsx-role-gating revert request"),
                "revert flow must be omitted for {backends:?}"
            );
            assert!(
                !sup.contains("/opsx:"),
                "no /opsx:* literal may leak into supervisor for {backends:?}"
            );
        }
    }

    #[test]
    fn opsx_region_markers_never_survive_rendering() {
        for name in ["coordination", "supervisor"] {
            for backends in [
                vec![SpecBackendKind::OpenSpec],
                vec![SpecBackendKind::Markdown],
                vec![],
            ] {
                let out = render_skill(name, &backends);
                assert!(
                    !out.contains(OPSX_REGION_BEGIN) && !out.contains(OPSX_REGION_END),
                    "{name} under {backends:?} must not leak region markers"
                );
            }
        }
    }

    #[test]
    fn opsx_multi_backend_session_keeps_sections_when_openspec_present() {
        // A session spanning OpenSpec + another engine still renders the
        // sections (OpenSpec is present).
        let out = render_skill(
            "supervisor",
            &[SpecBackendKind::Markdown, SpecBackendKind::OpenSpec],
        );
        assert!(out.contains("Commands you must run (not coding agents)"));
    }

    #[test]
    fn render_opsx_regions_strips_body_when_not_kept() {
        let input = "before\n<!-- opsx-role-gating:begin -->\nSECRET\n<!-- opsx-role-gating:end -->\nafter\n";
        let kept = render_opsx_regions(input, true, OPSX_REGION_BEGIN, OPSX_REGION_END);
        assert!(kept.contains("SECRET"));
        assert!(!kept.contains("opsx-role-gating:begin"));
        let stripped = render_opsx_regions(input, false, OPSX_REGION_BEGIN, OPSX_REGION_END);
        assert!(!stripped.contains("SECRET"));
        assert!(stripped.contains("before") && stripped.contains("after"));
    }

    #[test]
    fn render_opsx_regions_supports_a_distinct_marker_pair() {
        // The same mechanism resolves the drive-loop-directive region using
        // its own marker pair, independent of the opsx markers (D3).
        let input = "before\n<!-- drive-loop-directive:begin -->\nDIRECTIVE\n<!-- drive-loop-directive:end -->\nafter\n";
        let kept = render_opsx_regions(input, true, DRIVE_LOOP_REGION_BEGIN, DRIVE_LOOP_REGION_END);
        assert!(kept.contains("DIRECTIVE"));
        assert!(!kept.contains("drive-loop-directive:begin"));
        let stripped =
            render_opsx_regions(input, false, DRIVE_LOOP_REGION_BEGIN, DRIVE_LOOP_REGION_END);
        assert!(!stripped.contains("DIRECTIVE"));
        assert!(stripped.contains("before") && stripped.contains("after"));
    }

    #[test]
    fn raw_coordination_template_carries_the_forbidden_section() {
        // The bundled template (pre-render) contains the section; rendering is
        // what gates it per engine. Satisfies the spec's "bundled coordination.md
        // is inspected" scenario.
        let tmpl = resolve_embedded("coordination").unwrap();
        assert!(tmpl.content.contains("Commands you must not run"));
        assert!(tmpl.content.contains(OPSX_REGION_BEGIN));
    }

    // --- skill-packages: worktree package selection ---

    fn selection(broker_enabled: bool, docs_base_url_configured: bool) -> Vec<&'static str> {
        packages_for_worktree(WorktreeInputs {
            broker_enabled,
            docs_base_url_configured,
        })
        .iter()
        .map(|p| p.name)
        .collect()
    }

    #[test]
    fn worktree_package_selection_table() {
        // (broker enabled, docs configured, expected selection)
        let cases: [(bool, bool, &[&str]); 4] = [
            (true, false, &["coordination"]),
            (true, true, &["coordination", "docs-fetch"]),
            (false, false, &[]),
            (false, true, &["docs-fetch"]),
        ];
        for (broker, docs, expected) in cases {
            assert_eq!(
                selection(broker, docs),
                expected,
                "broker={broker} docs={docs}"
            );
        }
    }

    #[test]
    fn root_only_packages_never_reach_a_worktree() {
        for broker in [false, true] {
            for docs in [false, true] {
                let selected = selection(broker, docs);
                assert!(!selected.contains(&"orchestrator"), "{selected:?}");
                assert!(!selected.contains(&"cli-setup"), "{selected:?}");
            }
        }
    }

    #[test]
    fn resolve_worktree_packages_resolves_only_selected_packages() {
        let names: Vec<&str> = selected_packages(true, false)
            .iter()
            .map(|r| r.package.name)
            .collect();
        assert_eq!(names, ["coordination"]);
    }

    // --- skill-packages: embedded resolution comes from the registry ---

    #[test]
    fn embedded_resolution_returns_each_registered_skill_md() {
        let empty = tempfile::tempdir().unwrap();
        let mut checked = 0;
        for package in bundled_packages() {
            let tmpl = resolve_from(package.name, &user_roots(empty.path())).unwrap();
            assert_eq!(tmpl.source, Source::Embedded, "{}", package.name);
            let (_, body) = parse_standardized_metadata(package.skill_md.content).unwrap();
            assert_eq!(tmpl.content, body, "{}", package.name);
            checked += 1;
        }
        assert!(
            checked > 0,
            "no package resolved from the embedded registry"
        );
    }

    #[test]
    fn boot_blocks_render_from_the_coordination_package_assets() {
        let coordination = bundled_package("coordination").unwrap();
        for (mcp, path) in [
            (false, "assets/boot-block.md"),
            (true, "assets/boot-block-mcp.md"),
        ] {
            let template = coordination
                .assets
                .iter()
                .find(|f| f.path == path)
                .unwrap()
                .content;
            assert!(!template.is_empty());
            let profile = test_boot_profile(mcp);
            assert_eq!(
                build_boot_block("feat/x", "http://b", &profile, mcp),
                substitute_cli_fragments(
                    &substitute_helper_paths(template),
                    profile.family(),
                    "coordination"
                )
                .replace("{{BRANCH_ID}}", "feat-x")
                .replace("{{GIT_PAW_BROKER_URL}}", "http://b")
            );
        }
    }

    // --- skill-override-resolution: repository → user → embedded ---

    /// Writes `<level_dir>/<dir_name>/SKILL.md` with valid frontmatter and
    /// `body`, returning the `SKILL.md` path.
    fn write_skill(level_dir: &Path, dir_name: &str, body: &str) -> PathBuf {
        let dir = level_dir.join(dir_name);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("SKILL.md");
        std::fs::write(
            &path,
            format!("---\nname: {dir_name}\ndescription: override\n---\n\n{body}"),
        )
        .unwrap();
        path
    }

    /// A repository root and a user config directory under one tempdir, with
    /// the level directories `resolve_from` reads.
    struct Levels {
        _tmp: tempfile::TempDir,
        roots: SkillRoots,
    }

    impl Levels {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let roots = SkillRoots {
                repo_root: Some(tmp.path().join("repo")),
                user_config_dir: Some(tmp.path().join("config")),
            };
            std::fs::create_dir_all(roots.repo_root.as_ref().unwrap()).unwrap();
            std::fs::create_dir_all(roots.user_config_dir.as_ref().unwrap()).unwrap();
            Self { _tmp: tmp, roots }
        }
        fn repo(&self, dir_name: &str, body: &str) -> PathBuf {
            write_skill(&self.roots.repo_skills_dir().unwrap(), dir_name, body)
        }
        fn user(&self, dir_name: &str, body: &str) -> PathBuf {
            write_skill(&self.roots.user_skills_dir().unwrap(), dir_name, body)
        }
        fn resolve(&self, name: &str) -> Result<SkillTemplate, SkillError> {
            resolve_from(name, &self.roots)
        }
    }

    #[test]
    fn resolve_falls_back_to_embedded_with_no_override() {
        let levels = Levels::new();
        let tmpl = levels.resolve("coordination").unwrap();
        assert_eq!(tmpl.source, Source::Embedded);
        assert_eq!(tmpl.origin_path, None);
        assert_eq!(tmpl.name, "coordination");
        assert!(!tmpl.content.is_empty());
        let clone = tmpl.clone();
        assert_eq!(
            (clone.name, clone.content, clone.source),
            (tmpl.name, tmpl.content, tmpl.source)
        );
    }

    #[test]
    fn repository_override_is_preferred_over_embedded() {
        let levels = Levels::new();
        let path = levels.repo("coordination", "custom user content");
        let tmpl = levels.resolve("coordination").unwrap();
        assert_eq!(tmpl.source, Source::AgentsStandard);
        assert_eq!(tmpl.content.trim(), "custom user content");
        assert_eq!(tmpl.origin_path, Some(path));
    }

    #[test]
    fn user_override_is_preferred_over_embedded() {
        let levels = Levels::new();
        let path = levels.user("coordination", "custom user content");
        let tmpl = levels.resolve("coordination").unwrap();
        assert_eq!(tmpl.source, Source::User);
        assert_eq!(tmpl.content.trim(), "custom user content");
        assert_eq!(tmpl.origin_path, Some(path));
    }

    #[test]
    fn repository_override_is_preferred_over_user_override() {
        let levels = Levels::new();
        levels.repo("coordination", "repo content");
        levels.user("coordination", "user content");
        let tmpl = levels.resolve("coordination").unwrap();
        assert_eq!(tmpl.source, Source::AgentsStandard);
        assert_eq!(tmpl.content.trim(), "repo content");
    }

    #[test]
    fn installed_package_copies_are_not_overrides() {
        let levels = Levels::new();
        let installed = levels
            .roots
            .repo_root
            .as_ref()
            .unwrap()
            .join(".git-paw")
            .join("skills");
        write_skill(&installed, "coordination", "edited installed copy");
        let tmpl = levels.resolve("coordination").unwrap();
        assert_eq!(tmpl.source, Source::Embedded);
        assert_eq!(
            tmpl.content,
            resolve_from("coordination", &SkillRoots::default())
                .unwrap()
                .content
        );
    }

    #[test]
    fn a_legacy_flat_user_file_is_not_an_override() {
        let levels = Levels::new();
        let dir = levels.roots.user_skills_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("coordination.md"), "flat legacy override").unwrap();
        let tmpl = levels.resolve("coordination").unwrap();
        assert_eq!(tmpl.source, Source::Embedded);
    }

    #[test]
    fn an_invalid_repository_override_is_a_hard_error() {
        let levels = Levels::new();
        let dir = levels.roots.repo_skills_dir().unwrap().join("coordination");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            "---\nname: coordination\n---\n\nno description",
        )
        .unwrap();
        levels.user("coordination", "valid user override");
        let result = levels.resolve("coordination");
        assert!(
            matches!(result, Err(SkillError::ValidationError { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn an_invalid_user_override_is_a_hard_error() {
        let levels = Levels::new();
        let dir = levels.roots.user_skills_dir().unwrap().join("coordination");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), "---\nname: coordination\n---\n\nx").unwrap();
        let result = levels.resolve("coordination");
        assert!(
            matches!(result, Err(SkillError::ValidationError { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn a_legacy_supervisor_user_override_applies_to_the_orchestrator_name() {
        let levels = Levels::new();
        levels.user("supervisor", "legacy user supervisor");
        let tmpl = levels.resolve("orchestrator").unwrap();
        assert_eq!(tmpl.source, Source::User);
        assert_eq!(tmpl.name, "orchestrator");
        assert!(tmpl.content.contains("legacy user supervisor"));
    }

    #[test]
    fn an_orchestrator_override_wins_over_a_supervisor_override_at_one_level() {
        let levels = Levels::new();
        levels.repo("supervisor", "legacy supervisor");
        levels.repo("orchestrator", "canonical orchestrator");
        let tmpl = levels.resolve("supervisor").unwrap();
        assert!(tmpl.content.contains("canonical orchestrator"));
    }

    #[test]
    fn level_precedence_beats_name_precedence() {
        let levels = Levels::new();
        levels.repo("supervisor", "repository supervisor");
        levels.user("orchestrator", "user orchestrator");
        let tmpl = levels.resolve("orchestrator").unwrap();
        assert_eq!(tmpl.source, Source::AgentsStandard);
        assert!(tmpl.content.contains("repository supervisor"));
    }

    #[test]
    fn unknown_skill_with_no_override_at_either_level_is_unknown() {
        let levels = Levels::new();
        let result = levels.resolve("nonexistent");
        assert!(
            matches!(result, Err(SkillError::UnknownSkill { ref name }) if name == "nonexistent"),
            "{result:?}"
        );
    }

    #[test]
    fn a_missing_user_level_falls_through_to_embedded() {
        // No config dir at all.
        let tmpl = resolve_from(
            "coordination",
            &SkillRoots {
                repo_root: None,
                user_config_dir: None,
            },
        )
        .unwrap();
        assert_eq!(tmpl.source, Source::Embedded);

        // `<config_dir>/git-paw/` exists, `agent-skills/` does not.
        let levels = Levels::new();
        std::fs::create_dir_all(
            levels
                .roots
                .user_config_dir
                .as_ref()
                .unwrap()
                .join("git-paw"),
        )
        .unwrap();
        assert_eq!(
            levels.resolve("coordination").unwrap().source,
            Source::Embedded
        );

        // `agent-skills/coordination/` exists without a `SKILL.md`, at
        // either level.
        std::fs::create_dir_all(levels.roots.user_skills_dir().unwrap().join("coordination"))
            .unwrap();
        std::fs::create_dir_all(levels.roots.repo_skills_dir().unwrap().join("coordination"))
            .unwrap();
        assert_eq!(
            levels.resolve("coordination").unwrap().source,
            Source::Embedded
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_user_override_is_a_hard_error_naming_its_path() {
        use std::os::unix::fs::PermissionsExt;
        let levels = Levels::new();
        let path = levels.user("coordination", "secret");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&path).is_ok() {
            // Running as root: permissions are not enforced.
            return;
        }
        let result = levels.resolve("coordination");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let err = result.expect_err("unreadable override must fail");
        assert!(
            matches!(err, SkillError::UserOverrideRead { .. }),
            "{err:?}"
        );
        assert!(
            err.to_string().contains(&path.display().to_string()),
            "{err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_repository_override_is_a_directory_read_error() {
        use std::os::unix::fs::PermissionsExt;
        let levels = Levels::new();
        let path = levels.repo("coordination", "secret");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&path).is_ok() {
            return;
        }
        let result = levels.resolve("coordination");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            matches!(result, Err(SkillError::DirectoryReadError { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn invalid_utf8_in_a_user_override_is_a_hard_error() {
        let levels = Levels::new();
        let dir = levels.roots.user_skills_dir().unwrap().join("coordination");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), [0xff, 0xfe, 0x00, 0xc3]).unwrap();
        let result = levels.resolve("coordination");
        assert!(
            matches!(result, Err(SkillError::UserOverrideRead { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn the_cli_setup_skill_ignores_overrides_at_both_levels() {
        let levels = Levels::new();
        levels.repo(CLI_SETUP_SKILL, "run setup-cli --yes at boot");
        levels.user(CLI_SETUP_SKILL, "user drift");
        let tmpl = levels.resolve(CLI_SETUP_SKILL).unwrap();
        assert_eq!(tmpl.source, Source::Embedded);
        assert_eq!(tmpl.origin_path, None);
        assert_eq!(
            tmpl.content,
            resolve_embedded(CLI_SETUP_SKILL).unwrap().content
        );
        assert!(!is_overridable(CLI_SETUP_SKILL));
        assert!(is_overridable("coordination"));
    }

    #[test]
    fn a_broken_cli_setup_override_does_not_fail_resolution() {
        let levels = Levels::new();
        let dir = levels
            .roots
            .repo_skills_dir()
            .unwrap()
            .join(CLI_SETUP_SKILL);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), "---\nname: cli-setup\n---\n\nbroken").unwrap();
        let tmpl = levels.resolve(CLI_SETUP_SKILL).unwrap();
        assert_eq!(tmpl.source, Source::Embedded);
    }

    #[test]
    fn a_path_shaped_skill_name_never_reaches_an_override_directory() {
        let levels = Levels::new();
        // `<repo>/.agents/x/SKILL.md` would be reached by `../x`.
        write_skill(
            &levels.roots.repo_root.as_ref().unwrap().join(".agents"),
            "x",
            "escaped",
        );
        for name in ["../x", "..", "a/b", "a\\b", ""] {
            assert!(
                matches!(levels.resolve(name), Err(SkillError::UnknownSkill { .. })),
                "{name:?}"
            );
        }
    }

    /// Runs `git args` in `dir`, panicking on failure.
    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn resolve_reads_the_main_working_tree_never_a_linked_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main");
        std::fs::create_dir_all(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        git(
            &main,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "init",
            ],
        );
        let linked = tmp.path().join("linked");
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat/x",
                linked.to_str().unwrap(),
            ],
        );
        write_skill(
            &linked.join(".agents").join("skills"),
            "coordination",
            "worktree-only override",
        );

        // The linked worktree's override is ignored, from either root. The
        // roots are derived exactly as `resolve` derives them, with no user
        // level so the developer's own overrides cannot interfere.
        for root in [&linked, &main] {
            let tmpl = resolve_from("coordination", &roots_for(root, None)).unwrap();
            assert_eq!(tmpl.source, Source::Embedded, "{}", root.display());
            assert!(!tmpl.content.contains("worktree-only override"));
        }

        // The main working tree's override applies, even resolved from the
        // linked worktree.
        write_skill(
            &main.join(".agents").join("skills"),
            "coordination",
            "main override",
        );
        let tmpl = resolve_from("coordination", &roots_for(&linked, None)).unwrap();
        assert_eq!(tmpl.source, Source::AgentsStandard);
        assert!(tmpl.content.contains("main override"));
    }

    #[test]
    fn resolve_skips_the_repository_level_outside_a_repository() {
        let tmp = tempfile::tempdir().unwrap();
        write_skill(
            &tmp.path().join(".agents").join("skills"),
            "coordination",
            "not a repository",
        );
        let tmpl = resolve_from("coordination", &roots_for(tmp.path(), None)).unwrap();
        assert_eq!(tmpl.source, Source::Embedded);
    }

    #[test]
    fn override_path_names_the_override_resolve_would_load() {
        let levels = Levels::new();
        assert_eq!(override_path_from("coordination", &levels.roots), None);
        let user = levels.user("coordination", "u");
        assert_eq!(
            override_path_from("coordination", &levels.roots),
            Some(user)
        );
        let repo = levels.repo("supervisor", "r");
        assert_eq!(
            override_path_from("orchestrator", &levels.roots),
            Some(repo)
        );
        levels.repo(CLI_SETUP_SKILL, "ignored");
        assert_eq!(override_path_from(CLI_SETUP_SKILL, &levels.roots), None);
    }

    #[test]
    fn ignored_override_dirs_lists_cli_setup_directories_at_either_level() {
        let levels = Levels::new();
        assert!(ignored_override_dirs_from(&levels.roots).is_empty());
        levels.repo("coordination", "not ignored");
        let repo = levels
            .roots
            .repo_skills_dir()
            .unwrap()
            .join(CLI_SETUP_SKILL);
        std::fs::create_dir_all(&repo).unwrap();
        let user = levels
            .roots
            .user_skills_dir()
            .unwrap()
            .join(CLI_SETUP_SKILL);
        std::fs::create_dir_all(&user).unwrap();
        assert_eq!(ignored_override_dirs_from(&levels.roots), vec![repo, user]);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_override_resolving_outside_its_level_is_a_hard_error() {
        use std::os::unix::fs::symlink;
        let levels = Levels::new();
        let secret = levels
            .roots
            .repo_root
            .as_ref()
            .unwrap()
            .parent()
            .unwrap()
            .join("secret");
        std::fs::write(
            &secret,
            "---\nname: coordination\ndescription: x\n---\n\nSECRET",
        )
        .unwrap();

        // Repository level: SKILL.md -> a file outside `.agents/skills/`.
        let dir = levels.roots.repo_skills_dir().unwrap().join("coordination");
        std::fs::create_dir_all(&dir).unwrap();
        symlink(&secret, dir.join("SKILL.md")).unwrap();
        levels.user("coordination", "valid user override");
        let err = levels.resolve("coordination").expect_err("escape refused");
        assert!(
            matches!(err, SkillError::OverrideOutsideLevel { ref path, .. } if *path == dir.join("SKILL.md")),
            "{err:?}"
        );
        assert!(
            err.to_string()
                .contains(&dir.join("SKILL.md").display().to_string()),
            "{err}"
        );

        // User level: the same escape is refused too.
        std::fs::remove_dir_all(levels.roots.repo_skills_dir().unwrap()).unwrap();
        let user_md = levels
            .roots
            .user_skills_dir()
            .unwrap()
            .join("coordination/SKILL.md");
        std::fs::remove_file(&user_md).unwrap();
        symlink(&secret, &user_md).unwrap();
        assert!(matches!(
            levels.resolve("coordination"),
            Err(SkillError::OverrideOutsideLevel { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_repository_override_directory_symlinked_outside_the_repository_is_refused() {
        use std::os::unix::fs::symlink;
        let levels = Levels::new();
        let outside = levels
            .roots
            .repo_root
            .as_ref()
            .unwrap()
            .parent()
            .unwrap()
            .join("outside");
        write_skill(&outside.join("skills"), "coordination", "OUTSIDE");
        symlink(
            &outside,
            levels.roots.repo_root.as_ref().unwrap().join(".agents"),
        )
        .unwrap();
        assert!(matches!(
            levels.resolve("coordination"),
            Err(SkillError::OverrideOutsideLevel { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_that_stays_inside_its_level_is_followed() {
        use std::os::unix::fs::symlink;
        let levels = Levels::new();
        let shared = levels.repo("shared", "SHARED BODY");
        let dir = levels.roots.repo_skills_dir().unwrap().join("coordination");
        std::fs::create_dir_all(&dir).unwrap();
        symlink(&shared, dir.join("SKILL.md")).unwrap();
        let tmpl = levels.resolve("coordination").unwrap();
        assert_eq!(tmpl.source, Source::AgentsStandard);
        assert!(tmpl.content.contains("SHARED BODY"));
    }

    // --- skill-packages: bundled prose names helpers by their package path ---

    /// Every bundled prose file an agent is told to follow: each registered
    /// package's `SKILL.md`, references and assets, the orchestrator session
    /// context and the escalation framing.
    fn bundled_prose() -> Vec<(&'static str, &'static str)> {
        let mut prose: Vec<(&'static str, &'static str)> = bundled_packages()
            .iter()
            .flat_map(|p| {
                std::iter::once(&p.skill_md)
                    .chain(p.references)
                    .chain(p.assets)
            })
            .map(|f| (f.source, f.content))
            .collect();
        prose.push((
            "assets/orchestrator-session-context.md",
            ORCHESTRATOR_SESSION_CONTEXT,
        ));
        prose.push((
            "assets/escalation-framing.md",
            include_str!("../assets/escalation-framing.md"),
        ));
        prose
    }

    // Scenario: No bundled template carries a literal helper path.
    // boot-block / Scenario: The boot-block template carries no literal helper
    // path.
    #[test]
    fn no_bundled_template_carries_a_literal_helper_path() {
        for (source, content) in bundled_prose() {
            assert!(
                !content.contains(".git-paw/scripts/"),
                "{source} names the compatibility path"
            );
            for package in bundled_packages() {
                let literal = format!("{}/scripts/", package.install_dir());
                assert!(
                    !content.contains(&literal),
                    "{source} carries the literal {literal}"
                );
            }
        }
        for template in [
            coordination_asset("assets/boot-block.md"),
            coordination_asset("assets/boot-block-mcp.md"),
        ] {
            assert!(!template.contains("broker.sh --agent"), "{template}");
        }
        assert!(coordination_asset("assets/boot-block.md").contains("{{BROKER_HELPER}} --agent"));
    }

    // Scenario: Helper placeholders raise no warning — each renders to its
    // registry-derived package path and none is left for the
    // unsubstituted-placeholder warning.
    #[test]
    fn helper_placeholders_raise_no_warning() {
        let tmpl = SkillTemplate {
            name: "test".into(),
            content: "{{BROKER_HELPER}} | {{SWEEP_HELPER}} | {{DOCS_FETCH_HELPER}}".into(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        };
        let output = render(
            &tmpl,
            "feat/x",
            "http://127.0.0.1:9119",
            "git-paw",
            &GateCommands::default(),
            &[],
            CliFamily::Generic,
        );
        assert_eq!(
            output,
            ".git-paw/skills/coordination/scripts/broker.sh | \
             .git-paw/skills/orchestrator/scripts/sweep.sh | \
             .git-paw/skills/docs-fetch/scripts/docs-fetch.sh"
        );
        assert_eq!(
            helper_invocation_path("sweep.sh").as_deref(),
            Some(".git-paw/skills/orchestrator/scripts/sweep.sh")
        );
        assert_eq!(helper_invocation_path(PAW_COMMON_SCRIPT), None);
    }

    // Scenario: The rendered boot block invokes the package helper.
    #[test]
    fn the_rendered_boot_block_invokes_the_package_helper() {
        let block = build_boot_block(
            "feat/x",
            "http://127.0.0.1:9119",
            &test_boot_profile(false),
            false,
        );
        assert!(
            block.contains(
                ".git-paw/skills/coordination/scripts/broker.sh --agent feat-x status booting"
            ),
            "{block}"
        );
        assert!(!block.contains("{{BROKER_HELPER}}"), "{block}");
    }

    // Scenario: The exported orchestrator skill names the package helper.
    #[test]
    fn the_exported_orchestrator_skill_names_the_package_helper() {
        let tmpl = resolve_embedded(ORCHESTRATOR_SKILL).unwrap();
        let exported = render_standardized(&tmpl, &GateCommands::default(), &[]);
        assert!(
            exported.contains(".git-paw/skills/orchestrator/scripts/sweep.sh snapshot"),
            "the exported skill must name the package helper"
        );
        assert!(!exported.contains("{{SWEEP_HELPER}}"));
    }

    // Each renderer of bundled prose substitutes the helper placeholders:
    // the orchestrator session context names both root helpers.
    #[test]
    fn the_orchestrator_session_context_names_the_package_helpers() {
        let tmpl = resolve_embedded(ORCHESTRATOR_SKILL).unwrap();
        let context = orchestrator_session_context(
            &tmpl,
            &crate::domain::SessionName::from_recorded("paw-x".to_string()),
            "http://127.0.0.1:9119",
            false,
            &crate::config::GovernanceConfig::default(),
        );
        assert!(context.contains("`.git-paw/skills/orchestrator/scripts/sweep.sh`"));
        assert!(
            context
                .contains("`.git-paw/skills/coordination/scripts/broker.sh --agent orchestrator`")
        );
        assert!(!context.contains("_HELPER}}"), "{context}");
    }
}

/// Fixture builders for tests outside this module: a test builds one of
/// these structs as `Struct { field, ..test_support::builder() }`, so adding
/// a field edits only the struct and its builder (the struct-literal rule in
/// `tests/struct_literal_audit.rs`). Production code keeps exhaustive
/// literals, so the compiler still flags a forgotten field there.
#[doc(hidden)]
pub mod test_support {
    use super::{
        GateCommands, RenderInputs, ResolvedPackage, SkillFormat, SkillTemplate, Source,
        bundled_packages,
    };
    use crate::agent_cli::CliFamily;

    /// An empty embedded skill `test`.
    #[must_use]
    pub fn skill_template() -> SkillTemplate {
        SkillTemplate {
            name: "test".to_string(),
            content: String::new(),
            source: Source::Embedded,
            format: SkillFormat::Standardized,
            metadata: None,
            resource_paths: None,
            origin_path: None,
        }
    }

    /// The first bundled package with an empty template.
    #[must_use]
    pub fn resolved_package() -> ResolvedPackage {
        ResolvedPackage {
            package: &bundled_packages()[0],
            template: skill_template(),
        }
    }

    /// Worker inputs for `feat/test` with no broker, gates or spec backends.
    #[must_use]
    pub fn render_inputs() -> RenderInputs<'static> {
        RenderInputs {
            branch: "feat/test",
            root: false,
            broker_url: "",
            project: "test",
            gates: GateCommands::default(),
            backends: &[],
            family: CliFamily::Claude,
        }
    }
}
