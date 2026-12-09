//! The configuration validator behind `git paw config check` and doctor's
//! Config group.
//!
//! [`validate_file`] checks one config file on its own — never merged with
//! the other — and returns every finding with the key it concerns. It is pure:
//! the caller reads the file and decides how to render the findings.
//!
//! Unknown keys come from a walk of the parsed document against [`ROOT`], the
//! tree of keys the `config::wire` types accept (a test fails when a wire
//! field is missing from it). Versions come from [`super::migrate`]; load-time
//! rejections from [`super::load_rejections`].

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::{PawConfig, migrate, wire};

/// How serious a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// git-paw ignores or works around the value; the file still loads.
    Warning,
    /// The file does not load, or loading rejects a value.
    Error,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Warning => "warning",
            Self::Error => "error",
        })
    }
}

/// Which of the two config files a path is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigKind {
    /// The user-level file (`~/.config/git-paw/config.toml`).
    Global,
    /// The repository's `.git-paw/config.toml`.
    Repo,
}

impl fmt::Display for ConfigKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Global => "global",
            Self::Repo => "repo",
        })
    }
}

/// One problem in one config file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigFinding {
    /// The file the finding is in.
    pub file: PathBuf,
    /// The dotted key it concerns, when it concerns one.
    pub key_path: Option<String>,
    /// Error or warning.
    pub severity: Severity,
    /// What is wrong.
    pub message: String,
    /// How to fix it.
    pub remedy: String,
}

/// Validates the text of one config file. An unparseable file yields only its
/// syntax finding.
#[must_use]
pub fn validate_file(kind: ConfigKind, path: &Path, raw: &str) -> Vec<ConfigFinding> {
    let finding = |key_path: Option<&str>, severity, message: String, remedy: String| {
        ConfigFinding::new(path, key_path, severity, message, remedy)
    };

    let table = match toml::from_str::<toml::Table>(raw) {
        Ok(table) => table,
        Err(e) => {
            return vec![finding(
                None,
                Severity::Error,
                format!("TOML syntax error{}: {}", at(raw, &e), e.message().trim()),
                format!("fix the TOML syntax in {}", path.display()),
            )];
        }
    };
    let doc = toml::Value::Table(table);

    let from = match migrate::declared_version(&doc) {
        Ok(v) => v,
        Err(e) => {
            let remedy = match e {
                migrate::VersionError::Unsupported(_) => {
                    "upgrade git-paw to a release that reads this config version".to_string()
                }
                migrate::VersionError::Invalid(_) => format!(
                    "set `version = {}` (a positive integer), or remove the key",
                    migrate::CURRENT_CONFIG_VERSION
                ),
            };
            return vec![finding(
                Some("version"),
                Severity::Error,
                e.to_string(),
                remedy,
            )];
        }
    };

    let mut out = Vec::new();
    for key_path in unknown_keys(&doc) {
        out.push(finding(
            Some(&key_path),
            Severity::Warning,
            format!("unknown key `{key_path}` is ignored"),
            "remove the key, correct its spelling, or upgrade git-paw if it belongs \
             to a newer version"
                .to_string(),
        ));
    }
    if from == 1 {
        out.extend(
            migrate::v1_paths_in(&doc)
                .into_iter()
                .filter_map(|m| version1_finding(kind, path, m)),
        );
        out.extend(
            migrate::v1_auto_paths(&doc)
                .iter()
                .map(|key| v1_auto_finding(path, key)),
        );
    }

    let layout = migrate::layout_errors(&doc, from);
    if !layout.is_empty() {
        let errors = layout.into_iter().map(|e| {
            let (key, remedy) = match &e {
                migrate::LayoutError::Conflict { old, new } => (
                    old.dotted(),
                    format!("remove {old} from {}; keep {new}", path.display()),
                ),
                migrate::LayoutError::SupervisorInVersion2 => (
                    "supervisor".to_string(),
                    format!(
                        "move every [supervisor] key to its version-2 table in {}",
                        path.display()
                    ),
                ),
            };
            finding(Some(&key), Severity::Error, e.to_string(), remedy)
        });
        out.splice(0..0, errors);
        return out;
    }

    match typed(raw, doc, from) {
        Ok(config) => out.extend(value_findings(kind, path, &config)),
        Err(e) => {
            let remedy = match &e.key_path {
                Some(key) => format!("correct `{key}` in {}", path.display()),
                None => format!("correct the value in {}", path.display()),
            };
            out.insert(
                0,
                finding(e.key_path.as_deref(), Severity::Error, e.message, remedy),
            );
        }
    }
    out
}

/// The command that rewrites a version-1 file, which version-1 findings and
/// doctor's version-1 row name as their remedy.
pub const MIGRATE_COMMAND: &str = "git paw config migrate";

/// `git paw config migrate` for the repository file, with `--path <file>`
/// for any other file.
fn migrate_command(kind: ConfigKind, path: &Path) -> String {
    match kind {
        ConfigKind::Repo => MIGRATE_COMMAND.to_string(),
        ConfigKind::Global => format!("{MIGRATE_COMMAND} --path {}", path.display()),
    }
}

/// The finding for one version-1 location, worded from its registry entry.
fn version1_finding(kind: ConfigKind, path: &Path, m: &migrate::KeyMove) -> Option<ConfigFinding> {
    let old = m.from.to_string();
    let dep = crate::deprecation::lookup(&old)?;
    let (message, remedy) = match dep.replacement {
        crate::deprecation::Replacement::Use(new) => (
            format!("{old} is deprecated since {}; it is now {new}", dep.since),
            format!(
                "run `{}` to rewrite every version-1 key in {} with its version-2 name",
                migrate_command(kind, path),
                path.display()
            ),
        ),
        crate::deprecation::Replacement::NoEffect => (
            format!("{old} is deprecated since {} and has no effect", dep.since),
            format!(
                "remove the {old} table; git-paw no longer approves permission prompts, \
                 so use your agent CLI's own allow rules"
            ),
        ),
    };
    Some(ConfigFinding::new(
        path,
        Some(&m.from.dotted()),
        Severity::Warning,
        message,
        remedy,
    ))
}

/// The finding for one version-1 approval location that writes `"auto"`,
/// worded from its registry entry.
fn v1_auto_finding(path: &Path, key: &str) -> ConfigFinding {
    let dep = &crate::deprecation::V1_AUTO_APPROVAL;
    let new = match dep.replacement {
        crate::deprecation::Replacement::Use(new) => new,
        crate::deprecation::Replacement::NoEffect => "",
    };
    let (what, remedy) = if key.ends_with(".approval_args.auto") {
        (
            format!("the approval_args key `auto` at {key}"),
            format!(
                "migrate {} to version 2 and give the key {new} the same flags as auto, \
                 so both levels keep this override",
                path.display()
            ),
        )
    } else {
        (
            format!("{key} = \"auto\""),
            format!("write {key} = {new} in {}", path.display()),
        )
    };
    ConfigFinding::new(
        path,
        Some(key),
        Severity::Warning,
        format!(
            "{what} is a version-1 approval value, deprecated since {}; it loads as {new} \
             ({})",
            dep.since,
            migrate::v1_auto_detail(&[key.to_string()])
        ),
        remedy,
    )
}

/// Findings about the values of a file that loaded: load-time rejections,
/// default CLI names, and the port stride.
fn value_findings(kind: ConfigKind, path: &Path, config: &PawConfig) -> Vec<ConfigFinding> {
    let mut out: Vec<ConfigFinding> = super::load_rejections(config)
        .into_iter()
        .map(|r| {
            let remedy = format!("correct `{}` in {}", r.key_path, path.display());
            ConfigFinding::new(path, Some(&r.key_path), Severity::Error, r.message, remedy)
        })
        .collect();

    let roster = crate::detect::known_cli_names();
    for (key, name) in [
        ("default_cli", &config.default_cli),
        ("default_spec_cli", &config.default_spec_cli),
    ] {
        let Some(name) = name.as_deref() else {
            continue;
        };
        if !roster.contains(&name) && !config.clis.contains_key(name) {
            out.push(ConfigFinding::new(
                path,
                Some(key),
                Severity::Warning,
                format!(
                    "{key} = \"{name}\" is neither a built-in CLI nor defined under [clis] \
                     in the {kind} config"
                ),
                format!(
                    "use one of {}, or add a [clis.{name}] entry",
                    roster.join(", ")
                ),
            ));
        }
    }

    if let Some(warning) = config
        .worktree
        .as_ref()
        .and_then(|w| w.ports.as_ref())
        .and_then(super::WorktreePortsConfig::stride_warning)
    {
        out.push(ConfigFinding::new(
            path,
            Some("worktree.ports.stride"),
            Severity::Warning,
            warning,
            "set [worktree.ports] stride to at least the number of vars".to_string(),
        ));
    }
    out
}

impl ConfigFinding {
    fn new(
        file: &Path,
        key_path: Option<&str>,
        severity: Severity,
        message: String,
        remedy: String,
    ) -> Self {
        Self {
            file: file.to_path_buf(),
            key_path: key_path.map(str::to_string),
            severity,
            message,
            remedy,
        }
    }
}

/// The schema version `raw` declares, as the migration API reads it: `None`
/// when the text is not TOML or its `version` is not a positive integer.
#[must_use]
pub fn config_version(raw: &str) -> Option<u32> {
    let table = toml::from_str::<toml::Table>(raw).ok()?;
    match migrate::declared_version(&toml::Value::Table(table)) {
        Ok(v) | Err(migrate::VersionError::Unsupported(v)) => Some(v),
        Err(migrate::VersionError::Invalid(_)) => None,
    }
}

/// The typed load of a document whose version is `from`, the same steps
/// loading takes. A current document deserializes from `raw` so its errors
/// keep their position.
fn typed(raw: &str, doc: toml::Value, from: u32) -> Result<PawConfig, TypeError> {
    if from == migrate::CURRENT_CONFIG_VERSION {
        return toml::from_str::<wire::ConfigFile>(raw)
            .map(PawConfig::from)
            .map_err(|e| TypeError {
                key_path: e.span().and_then(|span| key_at(raw, span.start)),
                message: format!("invalid value{}: {}", at(raw, &e), e.message().trim()),
            });
    }
    if doc.get("supervisor").is_none()
        && migrate::v1_auto_paths(&doc).is_empty()
        && !(from == 1 && migrate::v1_implies_dashboard(&doc))
    {
        return toml::from_str::<wire::ConfigFile>(raw)
            .map(PawConfig::from)
            .map_err(|e| TypeError {
                key_path: e.span().and_then(|span| key_at(raw, span.start)),
                message: format!("invalid value{}: {}", at(raw, &e), e.message().trim()),
            });
    }
    let (doc, _) = migrate::to_current(doc, from, migrate::STEPS);
    doc.try_into::<wire::ConfigFile>()
        .map(PawConfig::from)
        .map_err(|e| TypeError {
            key_path: None,
            message: format!("invalid value: {}", e.message().trim()),
        })
}

/// A value the typed load rejects, with the key it sits under when known.
struct TypeError {
    key_path: Option<String>,
    message: String,
}

/// The dotted path of the deepest key whose value spans `offset` in `raw`.
fn key_at(raw: &str, offset: usize) -> Option<String> {
    let table = toml::de::DeTable::parse(raw).ok()?;
    key_in(table.get_ref(), offset, "")
}

fn key_in(table: &toml::de::DeTable<'_>, offset: usize, prefix: &str) -> Option<String> {
    for (key, value) in table {
        let path = if prefix.is_empty() {
            key.get_ref().to_string()
        } else {
            format!("{prefix}.{}", key.get_ref())
        };
        if let toml::de::DeValue::Table(inner) = value.get_ref()
            && let Some(found) = key_in(inner, offset, &path)
        {
            return Some(found);
        }
        if value.span().contains(&offset) {
            return Some(path);
        }
    }
    None
}

/// ` at line L, column C` for the start of `e`'s span in `raw`, or empty when
/// the error has no span.
fn at(raw: &str, e: &toml::de::Error) -> String {
    let Some(span) = e.span() else {
        return String::new();
    };
    let before = &raw[..span.start.min(raw.len())];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map_or(1, |l| l.chars().count() + 1);
    format!(" at line {line}, column {column}")
}

// ---------------------------------------------------------------------------
// Known keys and deprecations
// ---------------------------------------------------------------------------

/// One level of the accepted-key tree.
#[derive(Debug)]
enum Node {
    /// A value of any shape; its contents are the typed load's concern.
    Leaf,
    /// A table with exactly these keys.
    Table(&'static [(&'static str, Node)]),
    /// A table with keys of the user's choosing, each value shaped by the node.
    Map(&'static Node),
}

use Node::{Leaf, Map, Table};

const PROMPT_PROFILE: Node = Table(&[
    ("readiness_markers", Leaf),
    ("approval_markers", Leaf),
    ("live_prompt_markers", Leaf),
    ("mid_response_markers", Leaf),
    ("prompt_boilerplate_markers", Leaf),
    ("command_header_markers", Leaf),
    ("file_prompt_pattern", Leaf),
    ("option_line_pattern", Leaf),
    ("broad_grant_marker", Leaf),
    ("input_sigils", Leaf),
    ("mode_accept_edits_markers", Leaf),
    ("mode_interactive_markers", Leaf),
    ("stream_error_markers", Leaf),
    ("context_bloat_pattern", Leaf),
    ("paste_buffer_pattern", Leaf),
    ("cli_unavailable_markers", Leaf),
    ("menu_cursor_glyphs", Leaf),
    ("menu_footer_markers", Leaf),
]);

const CUSTOM_CLI: Node = Table(&[
    ("command", Leaf),
    ("display_name", Leaf),
    ("submit_delay_ms", Leaf),
    ("settings_path", Leaf),
    ("approval_args", Map(&Leaf)),
    ("prompt_profile", PROMPT_PROFILE),
    ("session_id_args", Leaf),
    ("resume_args", Leaf),
    ("mcp", Leaf),
    ("headless_args", Leaf),
    ("family", Leaf),
    ("args", Leaf),
    ("sandbox", Leaf),
    ("sandbox_args", Leaf),
    ("inherit_operator_config", Leaf),
]);

const PRESET: Node = Table(&[("branches", Leaf), ("cli", Leaf)]);

const PROFILE: Node = Table(&[
    ("kind", Leaf),
    ("description", Leaf),
    ("cli", Leaf),
    ("args", Leaf),
    ("skill", Leaf),
    ("approval", Leaf),
    ("timeout_seconds", Leaf),
]);

const SUPERVISOR: Node = Table(&[
    ("enabled", Leaf),
    ("cli", Leaf),
    ("test_command", Leaf),
    ("lint_command", Leaf),
    ("build_command", Leaf),
    ("doc_build_command", Leaf),
    ("doc_tool_command", Leaf),
    ("spec_validate_command", Leaf),
    ("fmt_check_command", Leaf),
    ("security_audit_command", Leaf),
    ("agent_approval", Leaf),
    ("approval", Leaf),
    (
        "auto_approve",
        Table(&[
            ("enabled", Leaf),
            ("safe_commands", Leaf),
            ("stall_threshold_seconds", Leaf),
            ("approval_level", Leaf),
            ("approve_worktree_writes", Leaf),
        ]),
    ),
    (
        "conflict",
        Table(&[
            ("window_seconds", Leaf),
            ("warn_on_intent_overlap", Leaf),
            ("escalate_on_violation", Leaf),
        ]),
    ),
    ("learnings", Leaf),
    (
        "learnings_config",
        Table(&[("flush_interval_seconds", Leaf), ("broker_publish", Leaf)]),
    ),
    (
        "common_dev_allowlist",
        Table(&[("enabled", Leaf), ("stacks", Leaf), ("extra", Leaf)]),
    ),
    ("verify_on_commit_nudge", Leaf),
    ("strict_branch_guard", Leaf),
    ("auto_revert", Leaf),
    ("manual_approvals_log", Leaf),
    ("no_progress_window_seconds", Leaf),
    ("context_bloat_threshold_k", Leaf),
    ("blocked_on_supervisor_window_seconds", Leaf),
    (
        "tell",
        Table(&[("mode", Leaf), ("inventory_max_age_seconds", Leaf)]),
    ),
    (
        "correction",
        Table(&[
            ("auto_loopback", Leaf),
            ("max_cycles", Leaf),
            ("on_exhausted", Leaf),
            ("escalate_after_cycles", Leaf),
            ("gate_tags", Leaf),
        ]),
    ),
    ("branch_refresh", Leaf),
    (
        "escalation",
        Table(&[("enabled", Leaf), ("timeout_seconds", Leaf)]),
    ),
    ("budget_max_tokens", Leaf),
    ("budget_max_cost", Leaf),
    ("budget_on_exhausted", Leaf),
]);

/// Every key `config.toml` accepts, mirroring [`wire::ConfigFile`], plus the
/// version-1 `[supervisor]` table read through migration.
const ROOT: Node = Table(&[
    ("version", Leaf),
    ("default_cli", Leaf),
    ("default_spec_cli", Leaf),
    ("default_profile", Leaf),
    ("branch_prefix", Leaf),
    ("mouse", Leaf),
    ("clis", Map(&CUSTOM_CLI)),
    ("presets", Map(&PRESET)),
    ("profiles", Map(&PROFILE)),
    (
        "specs",
        Table(&[("dir", Leaf), ("type", Leaf), ("wave", Leaf)]),
    ),
    (
        "logging",
        Table(&[
            ("enabled", Leaf),
            ("capture_terminal", Leaf),
            ("retain_sessions", Leaf),
        ]),
    ),
    (
        "dashboard",
        Table(&[
            ("enabled", Leaf),
            ("show_message_log", Leaf),
            (
                "broker_log",
                Table(&[
                    ("max_messages", Leaf),
                    ("default_visible", Leaf),
                    ("height_lines", Leaf),
                ]),
            ),
        ]),
    ),
    (
        "broker",
        Table(&[
            ("enabled", Leaf),
            ("port", Leaf),
            ("bind", Leaf),
            ("watcher", Table(&[("republish_working_ttl_seconds", Leaf)])),
            ("wave_stall_minutes", Leaf),
        ]),
    ),
    ("supervisor", SUPERVISOR),
    ("default_mode", Leaf),
    (
        "orchestrator",
        Table(&[
            ("cli", Leaf),
            ("approval", Leaf),
            ("verify_on_commit_nudge", Leaf),
            ("auto_revert", Leaf),
            (
                "gates",
                Table(&[
                    ("test_command", Leaf),
                    ("lint_command", Leaf),
                    ("build_command", Leaf),
                    ("doc_build_command", Leaf),
                    ("doc_tool_command", Leaf),
                    ("spec_validate_command", Leaf),
                    ("fmt_check_command", Leaf),
                    ("security_audit_command", Leaf),
                ]),
            ),
            (
                "escalation",
                Table(&[("enabled", Leaf), ("timeout_seconds", Leaf)]),
            ),
        ]),
    ),
    (
        "workers",
        Table(&[
            ("approval", Leaf),
            ("strict_branch_guard", Leaf),
            ("resume_nudge", Leaf),
            ("resume_message", Leaf),
            (
                "tell",
                Table(&[("mode", Leaf), ("inventory_max_age_seconds", Leaf)]),
            ),
        ]),
    ),
    (
        "drive",
        Table(&[
            ("manual_approvals_log", Leaf),
            ("branch_refresh", Leaf),
            ("no_progress_window_seconds", Leaf),
            ("context_bloat_threshold_k", Leaf),
            ("blocked_on_orchestrator_window_seconds", Leaf),
            ("budget_max_tokens", Leaf),
            ("budget_max_cost", Leaf),
            ("budget_on_exhausted", Leaf),
            ("wake_gap_seconds", Leaf),
            ("committed_idle_seconds", Leaf),
            (
                "correction",
                Table(&[
                    ("auto_loopback", Leaf),
                    ("max_cycles", Leaf),
                    ("on_exhausted", Leaf),
                    ("escalate_after_cycles", Leaf),
                    ("gate_tags", Leaf),
                ]),
            ),
            (
                "conflict",
                Table(&[
                    ("window_seconds", Leaf),
                    ("warn_on_intent_overlap", Leaf),
                    ("escalate_on_violation", Leaf),
                ]),
            ),
            (
                "learnings",
                Table(&[
                    ("enabled", Leaf),
                    ("flush_interval_seconds", Leaf),
                    ("broker_publish", Leaf),
                ]),
            ),
        ]),
    ),
    (
        "governance",
        Table(&[
            ("adr", Leaf),
            ("test_strategy", Leaf),
            ("security", Leaf),
            ("dod", Leaf),
            ("constitution", Leaf),
            ("readme", Leaf),
            ("docs", Leaf),
        ]),
    ),
    (
        "layout",
        Table(&[
            ("border_affordances", Leaf),
            ("max_agents", Leaf),
            ("agents_per_row", Leaf),
        ]),
    ),
    ("opsx", Table(&[("role_gating", Leaf)])),
    ("mcp", Table(&[("name", Leaf), ("allow_repo_writes", Leaf)])),
    ("worktree_placement", Leaf),
    ("docs_base_url", Leaf),
    ("finish", Table(&[("strategy", Leaf)])),
    (
        "worktree",
        Table(&[
            ("env", Table(&[("copy", Leaf)])),
            (
                "ports",
                Table(&[("base", Leaf), ("stride", Leaf), ("vars", Leaf)]),
            ),
            ("hooks", Table(&[("on_create", Leaf), ("on_remove", Leaf)])),
            ("shared_deps", Table(&[("links", Leaf)])),
        ]),
    ),
]);

/// The keys of `doc` that no config version accepts, in document order.
fn unknown_keys(doc: &toml::Value) -> Vec<String> {
    let mut out = Vec::new();
    walk(&ROOT, doc, "", &mut out);
    out
}

fn walk(node: &Node, value: &toml::Value, prefix: &str, out: &mut Vec<String>) {
    let Some(table) = value.as_table() else {
        return;
    };
    for (key, child) in table {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        let next = match node {
            Leaf => return,
            Map(each) => Some(*each),
            Table(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, n)| n),
        };
        match next {
            Some(next) => walk(next, child, &path, out),
            None if is_explicitly_empty(child) => {}
            None => out.push(path),
        }
    }
}

/// An empty table or list, which git-paw accepts under any name.
fn is_explicitly_empty(value: &toml::Value) -> bool {
    match value {
        toml::Value::Table(t) => t.is_empty(),
        toml::Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

#[cfg(test)]
#[path = "validate_tests.rs"]
mod tests;
