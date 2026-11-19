//! `git paw config check` — validates the global and the repository config
//! files with [`crate::config::validate`] and reports every finding.

use std::fmt::Write as _;
use std::path::Path;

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
}
