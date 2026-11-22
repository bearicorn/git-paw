//! AI CLI detection.
//!
//! Scans PATH for known AI coding CLI binaries and merges with custom CLIs
//! from the user's configuration. Provides the combined list for interactive
//! selection or direct use.
//!
//! # Thread-Safe Architecture
//!
//! This module uses a thread-safe approach for PATH-based command resolution:
//!
//! 1. **No Global Environment Mutation**: Unlike the previous implementation that used
//!    `unsafe { std::env::set_var("PATH", ...) }`, this version never modifies
//!    the global environment.
//!
//! 2. **Process-Isolated PATH**: The `resolve_command_in` function and related
//!    internal functions use `std::process::Command::env()` to set PATH only
//!    for individual process executions. This ensures thread safety and allows
//!    true parallel test execution.
//!
//! 3. **Test Parallelization**: All tests can run in parallel without
//!    `#[serial_test::serial]` attributes because there's no shared mutable state.
//!
//! 4. **Robust PATH Construction**: When testing with custom PATH directories,
//!    the implementation automatically includes system paths (`/usr/bin:/bin:/usr/local/bin`)
//!    to ensure the `which` command itself can be found.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// Known AI CLI binary names to scan for on PATH, derived from the provider
/// records' detection roster ([`crate::agent_cli::ROSTER`]) — the one place a
/// known CLI is declared.
static KNOWN_CLIS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    crate::agent_cli::ROSTER
        .iter()
        .map(|entry| entry.name)
        .collect()
});

/// The known AI CLI binary names this crate auto-detects on PATH.
///
/// Exposed read-only so documentation-sync guards can compare the roster with
/// the Supported AI CLIs tables without duplicating the list.
#[must_use]
pub fn known_cli_names() -> &'static [&'static str] {
    &KNOWN_CLIS
}

/// Returns whether `name` is a CLI identity from the built-in roster.
///
/// Identity, not availability: this answers "is this a CLI git-paw knows
/// about", regardless of whether the binary is on `PATH`. `setup-cli` uses it
/// to tell an unknown identity (an error) from a known one with no setup
/// facts (reported as supporting no item).
#[must_use]
pub fn is_known_cli(name: &str) -> bool {
    known_cli_names().contains(&name)
}

/// How a CLI was discovered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliSource {
    /// Auto-detected on PATH.
    Detected,
    /// Defined in user configuration.
    Custom,
}

impl fmt::Display for CliSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Detected => write!(f, "detected"),
            Self::Custom => write!(f, "custom"),
        }
    }
}

/// Information about an available AI CLI.
#[derive(Debug, Clone)]
pub struct CliInfo {
    /// Human-readable name for display in prompts and status output.
    pub display_name: String,
    /// The binary name (used for deduplication and identification).
    pub binary_name: String,
    /// Absolute path to the binary.
    pub path: PathBuf,
    /// How this CLI was discovered.
    pub source: CliSource,
}

/// A custom CLI definition provided by the user's configuration.
///
/// This is the input type that the config module will supply. Defined here
/// so that `detect.rs` has no dependency on the config module's types.
#[derive(Debug, Clone)]
pub struct CustomCliDef {
    /// Identifier name (e.g., `"my-agent"`).
    pub name: String,
    /// Command or path to the binary (e.g., `"/usr/local/bin/my-agent"` or `"my-agent"`).
    pub command: String,
    /// Optional human-readable display name. Defaults to `name` if not set.
    pub display_name: Option<String>,
}

/// Derives a display name from a binary name by capitalising the first letter.
fn derive_display_name(binary_name: &str) -> String {
    let mut chars = binary_name.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

/// Display name for a **known** CLI. Most capitalise the binary name; a few
/// have a canonical product name in their roster entry that differs from
/// their command (e.g. the Antigravity CLI's command is `agy`).
fn known_display_name(binary_name: &str) -> String {
    crate::agent_cli::roster_entry(binary_name)
        .and_then(|entry| entry.display_name)
        .map_or_else(|| derive_display_name(binary_name), str::to_string)
}

/// Resolves a command string to an absolute path within a given `PATH`.
///
/// If the command is an absolute path and the file exists, returns it directly.
/// Otherwise attempts a lookup via `which`, executing it with the supplied
/// `PATH` set only for that process execution — thread-safe, avoiding global
/// environment mutation, so it is safe under parallel test execution.
fn resolve_command_in(command: &str, path: Option<&std::ffi::OsString>) -> Option<PathBuf> {
    let path_obj = Path::new(command);
    if path_obj.is_absolute() && path_obj.exists() {
        return Some(path_obj.to_path_buf());
    }

    // Use Command with custom PATH instead of modifying global environment
    let mut cmd = std::process::Command::new("which");
    cmd.arg(command);

    // Build the PATH to use: custom path + system paths to ensure 'which' itself is found
    let final_path = if let Some(path_str) = path {
        // Convert OsString to String for manipulation
        let path_string = path_str.to_string_lossy().into_owned();
        // Include system paths to ensure 'which' and other binaries are found
        format!("{path_string}:/usr/bin:/bin:/usr/local/bin")
    } else {
        // Use system PATH if no custom path provided
        "/usr/bin:/bin:/usr/local/bin".to_string()
    };

    cmd.env("PATH", final_path);

    match cmd.output() {
        Ok(output) if output.status.success() => {
            let path_str = String::from_utf8_lossy(&output.stdout);
            let path_str = path_str.trim();
            if !path_str.is_empty() {
                return Some(PathBuf::from(path_str));
            }
        }
        _ => {}
    }

    None
}

/// Scans PATH for known AI CLI binaries.
///
/// Returns a [`CliInfo`] for each known binary found on PATH.
pub fn detect_known_clis() -> Vec<CliInfo> {
    detect_known_clis_in(std::env::var_os("PATH").as_ref())
}

fn detect_known_clis_in(path: Option<&std::ffi::OsString>) -> Vec<CliInfo> {
    known_cli_names()
        .iter()
        .filter_map(|&name| {
            resolve_command_in(name, path).map(|path| CliInfo {
                display_name: known_display_name(name),
                binary_name: name.to_string(),
                path,
                source: CliSource::Detected,
            })
        })
        .collect()
}

/// A `[clis.*]` entry whose command does not resolve on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedCli {
    /// The entry's key.
    pub name: String,
    /// The configured command.
    pub command: String,
}

impl UnresolvedCli {
    /// The one-line warning a launch or the picker prints for this entry.
    #[must_use]
    pub fn warning(&self) -> String {
        format!(
            "warning: custom CLI '{}' not found at '{}', skipping",
            self.name, self.command
        )
    }
}

/// The CLIs available on this machine, plus the custom entries that did not
/// resolve. Detection never prints; the caller decides whether to warn.
#[derive(Debug, Clone)]
pub struct Detection {
    /// Detected and resolved custom CLIs, sorted by display name.
    pub clis: Vec<CliInfo>,
    /// Custom entries excluded because their command does not resolve.
    pub unresolved: Vec<UnresolvedCli>,
}

/// Resolves custom CLI definitions to [`CliInfo`] entries.
///
/// For each custom CLI, the command is resolved as follows:
/// 1. If the command looks like an absolute path and the file exists, use it directly.
/// 2. If it contains `/` but is not absolute, resolve it against the main
///    working tree of the repository holding the current directory.
/// 3. Otherwise, look it up on PATH via `which`.
///
/// CLIs whose binary cannot be found are returned as unresolved.
pub fn resolve_custom_clis(custom: &[CustomCliDef]) -> (Vec<CliInfo>, Vec<UnresolvedCli>) {
    resolve_custom_clis_in(
        custom,
        std::env::var_os("PATH").as_ref(),
        std::env::current_dir().ok().as_deref(),
    )
}

/// `cwd` anchors a relative `command` containing `/` to its repository's main
/// working tree ([`crate::agent_cli::anchor_command`]); `None` leaves it as
/// configured.
fn resolve_custom_clis_in(
    custom: &[CustomCliDef],
    path: Option<&std::ffi::OsString>,
    cwd: Option<&Path>,
) -> (Vec<CliInfo>, Vec<UnresolvedCli>) {
    let mut resolved = Vec::new();
    let mut unresolved = Vec::new();
    for def in custom {
        let command = cwd.map_or_else(
            || def.command.clone(),
            |cwd| crate::agent_cli::anchor_command(&def.command, cwd),
        );
        if let Some(p) = resolve_command_in(&command, path) {
            let display = def
                .display_name
                .clone()
                .unwrap_or_else(|| derive_display_name(&def.name));
            resolved.push(CliInfo {
                display_name: display,
                binary_name: def.name.clone(),
                path: p,
                source: CliSource::Custom,
            });
        } else {
            unresolved.push(UnresolvedCli {
                name: def.name.clone(),
                command: def.command.clone(),
            });
        }
    }
    (resolved, unresolved)
}

/// Detects all available AI CLIs and prints one warning per custom entry that
/// does not resolve — the launch and picker form of [`detect`].
pub fn detect_clis(custom: &[CustomCliDef]) -> Vec<CliInfo> {
    let detection = detect(custom);
    for cli in &detection.unresolved {
        eprintln!("{}", cli.warning());
    }
    detection.clis
}

/// Detects all available AI CLIs by combining auto-detected and custom CLIs.
///
/// Custom CLIs override auto-detected ones when they share the same `binary_name`.
/// The returned list is sorted by display name.
pub fn detect(custom: &[CustomCliDef]) -> Detection {
    detect_in(
        custom,
        std::env::var_os("PATH").as_ref(),
        std::env::current_dir().ok().as_deref(),
    )
}

fn detect_in(
    custom: &[CustomCliDef],
    path: Option<&std::ffi::OsString>,
    cwd: Option<&Path>,
) -> Detection {
    let detected = detect_known_clis_in(path);
    let (custom_resolved, unresolved) = resolve_custom_clis_in(custom, path, cwd);

    let mut by_name = std::collections::HashMap::new();
    for cli in detected {
        by_name.insert(cli.binary_name.clone(), cli);
    }
    for cli in custom_resolved {
        by_name.insert(cli.binary_name.clone(), cli);
    }

    let mut result: Vec<CliInfo> = by_name.into_values().collect();
    result.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
    });
    Detection {
        clis: result,
        unresolved,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    /// Creates a temp directory with fake executable binaries for the given names.
    /// Returns the `TempDir` (must be held alive) and its path.
    fn fake_path_with_binaries(names: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("failed to create temp dir");
        for name in names {
            let bin_path = dir.path().join(name);
            fs::write(&bin_path, "#!/bin/sh\n").expect("failed to write fake binary");
            fs::set_permissions(&bin_path, fs::Permissions::from_mode(0o755))
                .expect("failed to set permissions");
        }
        let path = dir.path().to_path_buf();
        (dir, path)
    }

    // --- Acceptance: Auto-detects all 8 known CLIs when present ---

    #[test]
    fn all_known_clis_detected_when_present() {
        // Sourced from the roster itself, so adding a CLI to KNOWN_CLIS
        // cannot leave this test silently checking a stale list.
        let all_names = known_cli_names();
        let (_dir, path) = fake_path_with_binaries(all_names);

        let result = detect_known_clis_in(Some(&path.as_os_str().to_os_string()));

        assert_eq!(result.len(), all_names.len());
        for name in all_names {
            assert!(
                result.iter().any(|c| c.binary_name == *name),
                "expected '{name}' to be detected"
            );
        }
        for cli in &result {
            assert_eq!(cli.source, CliSource::Detected);
            assert!(!cli.display_name.is_empty());
            assert!(cli.path.exists());
        }
    }

    // --- Acceptance: Returns empty vec when none found ---

    #[test]
    fn returns_empty_when_no_known_clis_on_path() {
        let (_dir, path) = fake_path_with_binaries(&[]);

        let result = detect_known_clis_in(Some(&path.as_os_str().to_os_string()));

        assert!(result.is_empty());
    }

    // --- Acceptance: Partial detection ---

    #[test]
    fn detects_subset_of_known_clis() {
        let (_dir, path) = fake_path_with_binaries(&["claude", "aider"]);

        let result = detect_known_clis_in(Some(&path.as_os_str().to_os_string()));

        assert_eq!(result.len(), 2);
        assert!(result.iter().any(|c| c.binary_name == "claude"));
        assert!(result.iter().any(|c| c.binary_name == "aider"));
    }

    // --- Acceptance: Loads custom CLIs from config and merges with detected ---

    #[test]
    fn custom_clis_merged_with_detected() {
        let (_dir, path) = fake_path_with_binaries(&["claude", "my-agent"]);
        let custom = vec![CustomCliDef {
            name: "my-agent".to_string(),
            command: "my-agent".to_string(),
            display_name: Some("My Agent".to_string()),
        }];

        let result = detect_in(&custom, Some(&path.as_os_str().to_os_string()), None).clis;

        assert_eq!(result.len(), 2);
        assert!(
            result
                .iter()
                .any(|c| c.binary_name == "claude" && c.source == CliSource::Detected)
        );
        assert!(
            result
                .iter()
                .any(|c| c.binary_name == "my-agent" && c.source == CliSource::Custom)
        );
    }

    // --- Acceptance: Excludes custom CLIs with missing binaries (with warning) ---

    #[test]
    fn custom_cli_excluded_when_binary_missing() {
        let (_dir, path) = fake_path_with_binaries(&[]);
        let custom = vec![CustomCliDef {
            name: "ghost-agent".to_string(),
            command: "/nonexistent/ghost-agent".to_string(),
            display_name: None,
        }];

        let detection = detect_in(&custom, Some(&path.as_os_str().to_os_string()), None);

        assert!(detection.clis.is_empty());
        assert_eq!(
            detection.unresolved,
            vec![UnresolvedCli {
                name: "ghost-agent".to_string(),
                command: "/nonexistent/ghost-agent".to_string(),
            }]
        );
    }

    // --- Acceptance: Deduplicates — custom wins over detected ---

    #[test]
    fn custom_cli_overrides_detected_with_same_binary_name() {
        let (_dir, path) = fake_path_with_binaries(&["claude"]);
        let custom = vec![CustomCliDef {
            name: "claude".to_string(),
            command: "claude".to_string(),
            display_name: Some("My Custom Claude".to_string()),
        }];

        let result = detect_in(&custom, Some(&path.as_os_str().to_os_string()), None).clis;

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].binary_name, "claude");
        assert_eq!(result[0].source, CliSource::Custom);
        assert_eq!(result[0].display_name, "My Custom Claude");
    }

    // --- Acceptance: Each result has display_name, binary_name, path, source ---

    #[test]
    fn detected_cli_has_all_fields() {
        let (_dir, path) = fake_path_with_binaries(&["agy"]);

        let result = detect_known_clis_in(Some(&path.as_os_str().to_os_string()));

        assert_eq!(result.len(), 1);
        let cli = &result[0];
        assert_eq!(cli.binary_name, "agy");
        assert_eq!(cli.display_name, "Antigravity");
        assert!(cli.path.exists());
        assert_eq!(cli.source, CliSource::Detected);
    }

    #[test]
    fn agy_detected_and_gemini_not_known() {
        // Antigravity CLI (agy) auto-detects with its product display name…
        let (_dir, path) = fake_path_with_binaries(&["agy"]);
        let result = detect_known_clis_in(Some(&path.as_os_str().to_os_string()));
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].binary_name, "agy");
        assert_eq!(result[0].display_name, "Antigravity");

        // …and the retired gemini CLI is no longer auto-detected.
        let (_dir2, path2) = fake_path_with_binaries(&["gemini"]);
        let result2 = detect_known_clis_in(Some(&path2.as_os_str().to_os_string()));
        assert!(
            result2.is_empty(),
            "gemini must not auto-detect after the agy swap (re-add via [clis.gemini] only)"
        );
    }

    #[test]
    fn cursor_agent_detected_and_editor_launcher_not_known() {
        // Both binaries present: only Cursor's agent CLI is an AI CLI…
        let (_dir, path) = fake_path_with_binaries(&["cursor", "cursor-agent"]);
        let result = detect_known_clis_in(Some(&path.as_os_str().to_os_string()));

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].binary_name, "cursor-agent");
        assert_eq!(result[0].display_name, "Cursor Agent");
        assert_eq!(result[0].source, CliSource::Detected);

        // …and the bare editor launcher never auto-detects on its own.
        let (_dir2, path2) = fake_path_with_binaries(&["cursor"]);
        let result2 = detect_known_clis_in(Some(&path2.as_os_str().to_os_string()));
        assert!(
            result2.is_empty(),
            "the cursor editor launcher must not auto-detect (re-add via [clis.cursor] only)"
        );
    }

    #[test]
    fn known_cli_names_exposes_the_detection_roster() {
        // The roster's observable content, for the docs-sync guard that reads
        // it. That every name in it is detectable is covered by
        // `all_known_clis_detected_when_present`, which now sources its list
        // from this function.
        let names = known_cli_names();
        assert!(names.contains(&"cursor-agent"));
        assert!(!names.contains(&"cursor"));
        assert!(names.contains(&"claude"));
    }

    /// `cli-provider` scenario "Every roster name maps to a family": the
    /// roster derived from the provider records is exactly the 17 names of
    /// `cli-resolution`'s known-CLI requirement, each with one family.
    #[test]
    fn roster_from_provider_records_equals_the_known_cli_set() {
        let expected: std::collections::BTreeSet<&str> = [
            "claude",
            "codex",
            "agy",
            "aider",
            "vibe",
            "qwen",
            "amp",
            "opencode",
            "cline",
            "droid",
            "pi",
            "junie",
            "cursor-agent",
            "copilot",
            "cn",
            "kilo",
            "kimi",
        ]
        .into_iter()
        .collect();
        let roster: std::collections::BTreeSet<&str> = known_cli_names().iter().copied().collect();
        assert_eq!(roster, expected);
        assert_eq!(known_cli_names().len(), 17, "no duplicate roster names");
        for name in known_cli_names() {
            assert!(
                crate::agent_cli::CliFamily::of_known(name).is_some(),
                "{name} maps to a family"
            );
        }
    }

    #[test]
    fn gemini_is_not_a_known_cli() {
        // Locks the swap: gemini retired from the built-in roster, agy present.
        assert!(
            !KNOWN_CLIS.contains(&"gemini"),
            "gemini is retired; it must not be in KNOWN_CLIS"
        );
        assert!(
            KNOWN_CLIS.contains(&"agy"),
            "agy (Antigravity) must be a known CLI"
        );
    }

    #[test]
    fn custom_cli_has_all_fields() {
        let (_dir, path) = fake_path_with_binaries(&["my-tool"]);
        let custom = vec![CustomCliDef {
            name: "my-tool".to_string(),
            command: "my-tool".to_string(),
            display_name: Some("My Tool".to_string()),
        }];

        let result =
            resolve_custom_clis_in(&custom, Some(&path.as_os_str().to_os_string()), None).0;

        assert_eq!(result.len(), 1);
        let cli = &result[0];
        assert_eq!(cli.binary_name, "my-tool");
        assert_eq!(cli.display_name, "My Tool");
        assert!(cli.path.exists());
        assert_eq!(cli.source, CliSource::Custom);
    }

    // --- Custom CLI with absolute path ---

    #[test]
    fn custom_cli_resolved_by_absolute_path() {
        let (_dir, path) = fake_path_with_binaries(&["my-agent"]);
        let abs = path.join("my-agent");
        let custom = vec![CustomCliDef {
            name: "my-agent".to_string(),
            command: abs.to_string_lossy().to_string(),
            display_name: Some("My Agent".to_string()),
        }];

        let (result, _) = resolve_custom_clis(&custom);

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].path, abs);
    }

    /// `cli-resolution` "Relative command resolves against the main working
    /// tree": detection from an agent worktree finds the main working tree's
    /// wrapper, and a bare name still goes through `PATH`.
    #[test]
    fn relative_custom_command_resolves_against_the_main_working_tree() {
        let dir = tempfile::tempdir().expect("tempdir");
        let main = dir.path().join("main");
        fs::create_dir_all(main.join("scripts")).expect("create scripts");
        let wrapper = main.join("scripts/agent-wrap");
        fs::write(&wrapper, "#!/bin/sh\n").expect("write wrapper");
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).expect("chmod");
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&main)
                .args(args)
                .output()
                .expect("run git");
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["add", "."]);
        git(&[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "init",
        ]);
        let worktree = dir.path().join("wt");
        git(&[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            worktree.to_str().expect("utf-8"),
        ]);
        let (_bins, path) = fake_path_with_binaries(&["my-agent"]);
        let custom = vec![
            CustomCliDef {
                name: "wrapped".to_string(),
                command: "scripts/agent-wrap".to_string(),
                display_name: None,
            },
            CustomCliDef {
                name: "bare".to_string(),
                command: "my-agent".to_string(),
                display_name: None,
            },
        ];

        let (resolved, unresolved) = resolve_custom_clis_in(
            &custom,
            Some(&path.as_os_str().to_os_string()),
            Some(&worktree),
        );

        assert!(unresolved.is_empty(), "{unresolved:?}");
        let found = |name: &str| {
            resolved
                .iter()
                .find(|c| c.binary_name == name)
                .map(|c| c.path.clone())
        };
        assert_eq!(
            found("wrapped"),
            Some(
                main.canonicalize()
                    .expect("canonical")
                    .join("scripts/agent-wrap")
            )
        );
        assert_eq!(found("bare"), Some(path.join("my-agent")));
    }

    // --- Display name defaults to capitalised binary name ---

    #[test]
    fn custom_cli_display_name_defaults_to_capitalised_name() {
        let (_dir, path) = fake_path_with_binaries(&["my-agent"]);
        let custom = vec![CustomCliDef {
            name: "my-agent".to_string(),
            command: "my-agent".to_string(),
            display_name: None,
        }];

        let result =
            resolve_custom_clis_in(&custom, Some(&path.as_os_str().to_os_string()), None).0;

        assert_eq!(result[0].display_name, "My-agent");
    }

    // --- Results are sorted by display name ---

    #[test]
    fn results_sorted_by_display_name() {
        let (_dir, path) = fake_path_with_binaries(&["qwen", "aider", "zebra"]);
        let custom = vec![CustomCliDef {
            name: "zebra".to_string(),
            command: "zebra".to_string(),
            display_name: Some("Zebra".to_string()),
        }];

        let result = detect_in(&custom, Some(&path.as_os_str().to_os_string()), None).clis;

        let names: Vec<&str> = result.iter().map(|c| c.display_name.as_str()).collect();
        assert_eq!(names, vec!["Aider", "Qwen", "Zebra"]);
    }

    // --- CliSource display ---

    #[test]
    fn cli_source_display_format() {
        assert_eq!(format!("{}", CliSource::Detected), "detected");
        assert_eq!(format!("{}", CliSource::Custom), "custom");
    }
}
