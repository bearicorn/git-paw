//! `git paw config check` — validates the global and the repository config
//! files with [`crate::config::validate`] and reports every finding — and
//! `git paw config migrate`, which rewrites a version-1 file in the version-2
//! layout.

use std::fmt::Write as _;
use std::path::Path;

use crate::config::migrate::{self, CURRENT_CONFIG_VERSION, Rewrite, RewriteReport};
use crate::config::validate::{self, ConfigKind, Severity};
use crate::error::PawError;
use crate::output::{self, ConfigCheckFile, ConfigCheckReport};

use super::Output;

/// Options for [`config_check`]: the `git paw config check` flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConfigCheckOptions {
    /// `--strict`: a warning fails the check too.
    pub strict: bool,
    /// `--json`: print the [`ConfigCheckReport`] instead of the text report.
    pub json: bool,
}

/// Validates the global config at `global_path` and, inside a repository,
/// `<repo_root>/.git-paw/config.toml`, each on its own. Prints the report
/// (text or JSON) and returns it. Reads only; never writes a file.
///
/// # Errors
///
/// [`PawError::ConfigError`] when a present file cannot be read (nothing is
/// printed then), and [`PawError::ConfigCheckFailed`] after printing the
/// report when a file has an error finding, or any warning under `--strict`.
pub fn config_check(
    global_path: &Path,
    repo_root: Option<&Path>,
    opts: ConfigCheckOptions,
    out: &mut dyn Output,
) -> Result<ConfigCheckReport, PawError> {
    let mut targets = vec![(ConfigKind::Global, global_path.to_path_buf())];
    if let Some(root) = repo_root {
        targets.push((ConfigKind::Repo, crate::config::repo_config_path(root)));
    }

    let mut files = Vec::new();
    let mut findings = Vec::new();
    for (kind, path) in targets {
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => Some(raw),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(PawError::ConfigError(format!("{}: {e}", path.display())));
            }
        };
        if let Some(raw) = &raw {
            findings.extend(validate::validate_file(kind, &path, raw));
        }
        files.push(ConfigCheckFile {
            config_version: raw.as_deref().and_then(validate::config_version),
            present: raw.is_some(),
            path,
            kind,
        });
    }

    let report = ConfigCheckReport {
        schema_version: output::SCHEMA_VERSION,
        files,
        findings,
    };
    if opts.json {
        output::print_json(out, &report, true)?;
    } else {
        for line in render_human(&report).lines() {
            out.line(line);
        }
    }

    let errors = count(&report, Severity::Error);
    let warnings = count(&report, Severity::Warning);
    if errors > 0 || (opts.strict && warnings > 0) {
        return Err(PawError::ConfigCheckFailed(summary(errors, warnings)));
    }
    Ok(report)
}

fn count(report: &ConfigCheckReport, severity: Severity) -> usize {
    report
        .findings
        .iter()
        .filter(|f| f.severity == severity)
        .count()
}

fn summary(errors: usize, warnings: usize) -> String {
    let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    format!(
        "{} \u{00b7} {}",
        plural(errors, "error"),
        plural(warnings, "warning")
    )
}

/// The text report: each file with its findings, then the totals.
#[must_use]
pub fn render_human(report: &ConfigCheckReport) -> String {
    let mut text = String::new();
    for file in &report.files {
        let _ = writeln!(text, "{} config  {}", file.kind, file.path.display());
        if !file.present {
            let _ = writeln!(text, "  not present");
            continue;
        }
        let mut any = false;
        for finding in report.findings.iter().filter(|f| f.file == file.path) {
            any = true;
            let glyph = match finding.severity {
                Severity::Error => "\u{2717}",
                Severity::Warning => "\u{26a0}",
            };
            match &finding.key_path {
                Some(key) => {
                    let _ = writeln!(text, "  {glyph} {key}  {}", finding.message);
                }
                None => {
                    let _ = writeln!(text, "  {glyph} {}", finding.message);
                }
            }
            let _ = writeln!(text, "      \u{21b3} {}", finding.remedy);
        }
        if !any {
            let _ = writeln!(text, "  \u{2713} no findings");
        }
    }
    let _ = writeln!(
        text,
        "\n{}",
        summary(
            count(report, Severity::Error),
            count(report, Severity::Warning)
        )
    );
    text
}

/// Options for [`config_migrate`]: the `git paw config migrate` flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConfigMigrateOptions {
    /// `--dry-run`: print the diff and write nothing.
    pub dry_run: bool,
}

/// Rewrites the config file at `path` in the version-2 layout with
/// [`migrate::rewrite_to_current`] and prints one summary line, or with
/// `--dry-run` the unified diff and nothing written. A version-2 file gets
/// one "already version 2" line and is left alone.
///
/// # Errors
///
/// [`PawError::ConfigError`], with nothing written, when the file is missing
/// or unreadable, does not parse, declares a version this git-paw cannot
/// read, or has a contradictory layout; also when the write fails.
pub fn config_migrate(
    path: &Path,
    opts: ConfigMigrateOptions,
    out: &mut dyn Output,
) -> Result<(), PawError> {
    let shown = path.display();
    let original = std::fs::read_to_string(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            PawError::ConfigError(format!("{shown} does not exist; nothing to migrate"))
        } else {
            PawError::ConfigError(format!("{shown}: {e}"))
        }
    })?;
    let rewrite = migrate::rewrite_to_current(&original)
        .map_err(|e| PawError::ConfigError(format!("{shown}: {e}\nnothing was written")))?;
    let Rewrite::Migrated { text, report } = rewrite else {
        out.line(&format!(
            "{shown} is already config version {CURRENT_CONFIG_VERSION}; nothing to do"
        ));
        return Ok(());
    };
    let summary = migrate_summary(&report);
    if opts.dry_run {
        for line in unified_diff(&shown.to_string(), &original, &text).lines() {
            out.line(line);
        }
        out.line(&format!(
            "Dry run: would migrate {shown} to config version {CURRENT_CONFIG_VERSION}: \
             {summary}; nothing was written"
        ));
        return Ok(());
    }
    write_atomically(path, &text)?;
    out.line(&format!(
        "Migrated {shown} to config version {CURRENT_CONFIG_VERSION}: {summary}"
    ));
    Ok(())
}

/// What moved, was dropped and was rewritten, for the summary line.
fn migrate_summary(report: &RewriteReport) -> String {
    let mut parts = Vec::new();
    if !report.moved.is_empty() {
        let moves: Vec<String> = report
            .moved
            .iter()
            .map(|(from, to)| format!("{from} \u{2192} {to}"))
            .collect();
        parts.push(format!("moved {}", moves.join(", ")));
    }
    if !report.dropped.is_empty() {
        parts.push(format!(
            "dropped {} (deprecated in 0.17.0, no effect)",
            report.dropped.join(", ")
        ));
    }
    if !report.rewritten.is_empty() {
        parts.push(format!(
            "rewrote approval value \"auto\" as \"accept-edits\" at {}",
            report.rewritten.join(", ")
        ));
    }
    if report.dashboard {
        parts.push("wrote [dashboard] enabled = true, which version 1 implied".into());
    }
    if parts.is_empty() {
        parts.push("set version = 2; nothing else to move".into());
    }
    parts.join("; ")
}

/// Replaces `path` with `text` through a temporary file in the same
/// directory, so a failed write leaves the original. A symlink is followed,
/// so the file it points at is the one replaced, and its permissions are
/// kept.
fn write_atomically(path: &Path, text: &str) -> Result<(), PawError> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let fail = |what: &str, e: std::io::Error| {
        PawError::ConfigError(format!("{}: {what}: {e}", path.display()))
    };
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = target.with_file_name(format!(".{name}.migrate.tmp"));
    std::fs::write(&tmp, text).map_err(|e| fail("write temporary file", e))?;
    if let Ok(meta) = std::fs::metadata(&target) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    std::fs::rename(&tmp, &target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        fail("replace file", e)
    })
}

/// Lines of context around each change in [`unified_diff`].
const DIFF_CONTEXT: usize = 3;

/// A unified diff from `old` to `new`, both labelled `label`; empty when they
/// are equal. Config files are small, so a plain longest-common-subsequence
/// table is enough.
fn unified_diff(label: &str, old: &str, new: &str) -> String {
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    // lcs[i][j]: length of the longest common subsequence of old_lines[i..]
    // and new_lines[j..].
    let mut lcs = vec![vec![0usize; new_lines.len() + 1]; old_lines.len() + 1];
    for i in (0..old_lines.len()).rev() {
        for j in (0..new_lines.len()).rev() {
            lcs[i][j] = if old_lines[i] == new_lines[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    // Each edit as (tag, old line index, new line index, text).
    let mut ops: Vec<(char, usize, usize, &str)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < old_lines.len() || j < new_lines.len() {
        if i < old_lines.len() && j < new_lines.len() && old_lines[i] == new_lines[j] {
            ops.push((' ', i, j, old_lines[i]));
            i += 1;
            j += 1;
        } else if i < old_lines.len() && (j == new_lines.len() || lcs[i + 1][j] >= lcs[i][j + 1]) {
            ops.push(('-', i, j, old_lines[i]));
            i += 1;
        } else {
            ops.push(('+', i, j, new_lines[j]));
            j += 1;
        }
    }
    let changed: Vec<usize> = (0..ops.len()).filter(|&at| ops[at].0 != ' ').collect();
    if changed.is_empty() {
        return String::new();
    }
    let mut text = format!("--- {label}\n+++ {label}\n");
    let mut at = 0;
    while at < changed.len() {
        let start = changed[at].saturating_sub(DIFF_CONTEXT);
        let mut end = changed[at];
        while at < changed.len() && changed[at] <= end + 2 * DIFF_CONTEXT + 1 {
            end = changed[at];
            at += 1;
        }
        let end = (end + DIFF_CONTEXT + 1).min(ops.len());
        let hunk = &ops[start..end];
        let old_len = hunk.iter().filter(|op| op.0 != '+').count();
        let new_len = hunk.iter().filter(|op| op.0 != '-').count();
        let old_start = hunk[0].1 + usize::from(old_len > 0);
        let new_start = hunk[0].2 + usize::from(new_len > 0);
        let _ = writeln!(text, "@@ -{old_start},{old_len} +{new_start},{new_len} @@");
        for (tag, _, _, line) in hunk {
            let _ = writeln!(text, "{tag}{line}");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::CaptureOutput;
    use tempfile::TempDir;

    struct Files {
        _dir: TempDir,
        global: std::path::PathBuf,
        repo: std::path::PathBuf,
    }

    fn files(global: Option<&str>, repo: Option<&str>) -> Files {
        let dir = TempDir::new().expect("tempdir");
        let global_path = dir.path().join("global.toml");
        let repo_root = dir.path().join("repo");
        std::fs::create_dir_all(repo_root.join(".git-paw")).expect("mkdir");
        if let Some(text) = global {
            std::fs::write(&global_path, text).expect("write global");
        }
        if let Some(text) = repo {
            std::fs::write(crate::config::repo_config_path(&repo_root), text).expect("write repo");
        }
        Files {
            _dir: dir,
            global: global_path,
            repo: repo_root,
        }
    }

    fn check(f: &Files, strict: bool, json: bool) -> (Result<ConfigCheckReport, PawError>, String) {
        let mut out = CaptureOutput::default();
        let result = config_check(
            &f.global,
            Some(&f.repo),
            ConfigCheckOptions { strict, json },
            &mut out,
        );
        (result, out.lines.join("\n"))
    }

    #[test]
    fn the_exit_status_follows_errors_and_strict_warnings() {
        let unknown = "[broker]\nprot = 1\n";
        let broken = "[broker\n";
        for (repo, strict, fails) in [
            ("", false, false),
            ("", true, false),
            (unknown, false, false),
            (unknown, true, true),
            (broken, false, true),
            (broken, true, true),
        ] {
            let f = files(None, Some(repo));
            let (result, _) = check(&f, strict, false);
            assert_eq!(
                matches!(result, Err(PawError::ConfigCheckFailed(_))),
                fails,
                "repo {repo:?} strict {strict}: {result:?}"
            );
        }
    }

    #[test]
    fn a_missing_file_is_listed_as_absent_without_a_finding() {
        let f = files(None, None);
        let (result, text) = check(&f, true, false);
        let report = result.expect("no findings");
        assert!(report.findings.is_empty());
        assert_eq!(
            report
                .files
                .iter()
                .map(|f| (f.kind, f.present))
                .collect::<Vec<_>>(),
            [(ConfigKind::Global, false), (ConfigKind::Repo, false)]
        );
        assert_eq!(text.matches("not present").count(), 2, "{text}");
    }

    #[test]
    fn the_text_report_groups_findings_under_their_file() {
        let f = files(
            Some("[broker]\nprot = 1\n"),
            Some("default_cli = \"clade\"\n"),
        );
        let (_, text) = check(&f, false, false);
        let global_at = text.find("global config").expect("global heading");
        let repo_at = text.find("repo config").expect("repo heading");
        let prot_at = text.find("broker.prot").expect("global finding");
        let cli_at = text.find("default_cli").expect("repo finding");
        assert!(
            global_at < prot_at && prot_at < repo_at && repo_at < cli_at,
            "{text}"
        );
        assert!(text.contains("0 errors \u{00b7} 2 warnings"), "{text}");
    }

    #[test]
    fn the_json_document_is_printed_even_when_a_file_has_an_error() {
        let f = files(None, Some("[broker\n"));
        let (result, text) = check(&f, false, true);
        assert!(matches!(result, Err(PawError::ConfigCheckFailed(_))));
        let doc: serde_json::Value = serde_json::from_str(&text).expect("one JSON document");
        assert_eq!(doc["schema_version"], 1);
        assert_eq!(doc["files"][1]["kind"], "repo");
        assert_eq!(doc["files"][1]["config_version"], serde_json::Value::Null);
        assert_eq!(doc["findings"][0]["severity"], "error");
        assert_eq!(doc["findings"][0]["key_path"], serde_json::Value::Null);
    }

    #[test]
    fn checking_never_modifies_a_file() {
        let global = "[broker]\nprot = 1\n";
        let repo = "[supervisor.auto_approve]\nenabled = true\n";
        let f = files(Some(global), Some(repo));
        let repo_path = crate::config::repo_config_path(&f.repo);
        let before = [
            std::fs::metadata(&f.global)
                .and_then(|m| m.modified())
                .expect("mtime"),
            std::fs::metadata(&repo_path)
                .and_then(|m| m.modified())
                .expect("mtime"),
        ];
        let _ = check(&f, true, false);
        let _ = check(&f, false, true);
        assert_eq!(std::fs::read_to_string(&f.global).expect("read"), global);
        assert_eq!(std::fs::read_to_string(&repo_path).expect("read"), repo);
        let after = [
            std::fs::metadata(&f.global)
                .and_then(|m| m.modified())
                .expect("mtime"),
            std::fs::metadata(&repo_path)
                .and_then(|m| m.modified())
                .expect("mtime"),
        ];
        assert_eq!(before, after);
    }

    #[test]
    fn the_diff_has_one_hunk_per_distant_change_with_unified_headers() {
        let old = (1..=20).fold(String::new(), |mut text, n| {
            let _ = writeln!(text, "line {n}");
            text
        });
        let new = old
            .replace("line 2\n", "line 2 changed\n")
            .replace("line 18\n", "line 18\nline 18b\n");
        let diff = unified_diff("f.toml", &old, &new);
        let headers: Vec<&str> = diff.lines().filter(|l| l.starts_with("@@")).collect();
        assert_eq!(headers, ["@@ -1,5 +1,5 @@", "@@ -16,5 +16,6 @@"], "{diff}");
        assert!(diff.starts_with("--- f.toml\n+++ f.toml\n"), "{diff}");
        assert!(diff.contains("-line 2\n+line 2 changed\n"), "{diff}");
        assert!(diff.contains(" line 18\n+line 18b\n line 19\n"), "{diff}");
        assert_eq!(unified_diff("f.toml", &old, &old), "");
    }
}
