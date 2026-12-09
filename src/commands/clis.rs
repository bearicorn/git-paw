//! `git paw list-clis` / `add-cli` / `remove-cli` — the custom-CLI registry
//! handlers.

use crate::config;
use crate::detect;
use crate::error::PawError;
use crate::output::{self, CliEntry, ClisOutput};

use super::helpers::config_to_custom_defs;
use super::{CommandContext, Output};

/// One detected or custom CLI, as [`list_clis`] reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedCli {
    /// The binary name.
    pub name: String,
    /// Where it came from (`detected` or `custom`).
    pub source: String,
}

/// Options for [`list_clis`]: the `git paw list-clis` flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListClisOptions {
    /// `--json`: render JSON instead of the text list.
    pub json: bool,
}

/// Lists all detected and custom AI CLIs, and returns them. With `--json` the
/// list is printed as a [`ClisOutput`] document (an empty roster is an empty
/// array), without the human output's install hint.
///
/// # Errors
///
/// Returns an error when the repository's config cannot be loaded.
pub fn list_clis(
    ctx: &CommandContext,
    opts: ListClisOptions,
    out: &mut dyn Output,
) -> Result<Vec<ListedCli>, PawError> {
    let custom_defs = config_to_custom_defs(ctx.config(out)?);
    let clis = detect::detect_clis(&custom_defs);

    if opts.json {
        let doc = ClisOutput {
            schema_version: output::SCHEMA_VERSION,
            clis: clis
                .iter()
                .map(|cli| CliEntry {
                    name: cli.binary_name.clone(),
                    display_name: cli.display_name.clone(),
                    source: match cli.source {
                        detect::CliSource::Detected => "detected",
                        detect::CliSource::Custom => "custom",
                    },
                    path: cli.path.clone(),
                })
                .collect(),
        };
        output::print_json(out, &doc, true)?;
    } else if clis.is_empty() {
        out.line("No AI CLIs found.");
        out.line("Install one or use `git paw add-cli` to register a custom CLI.");
    } else {
        out.line(&format!("{:<15} {:<10} PATH", "NAME", "SOURCE"));
        for cli in &clis {
            out.line(&format!(
                "{:<15} {:<10} {}",
                cli.binary_name,
                cli.source,
                cli.path.display()
            ));
        }
    }

    Ok(clis
        .iter()
        .map(|cli| ListedCli {
            name: cli.binary_name.clone(),
            source: cli.source.to_string(),
        })
        .collect())
}

/// Options for [`add_cli`]: the `git paw add-cli` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AddCliOptions {
    /// The CLI's name.
    pub name: String,
    /// The command it runs.
    pub command: String,
    /// `--display-name`.
    pub display_name: Option<String>,
}

/// Registers a custom AI CLI in the global config.
///
/// # Errors
///
/// Returns an error when the global config cannot be read or written.
pub fn add_cli(opts: &AddCliOptions, out: &mut dyn Output) -> Result<(), PawError> {
    let name = opts.name.as_str();
    let notice = config::add_custom_cli(name, &opts.command, opts.display_name.as_deref())?;
    out.line(&format!("Added custom CLI '{name}'."));
    if let Some(notice) = notice {
        out.line(&notice);
    }
    Ok(())
}

/// Removes a custom AI CLI from the global config.
///
/// `repo` is the repository the command runs in, when it runs in one: there,
/// an auto-detected CLI that is not a custom one is refused by name.
///
/// # Errors
///
/// Returns an error when the CLI is auto-detected rather than custom, or the
/// config cannot be read or written.
pub fn remove_cli(
    repo: Option<&CommandContext>,
    name: &str,
    out: &mut dyn Output,
) -> Result<(), PawError> {
    // Try to load config to check if it's a custom CLI
    // If we're not in a repo, just attempt removal directly
    if let Some(ctx) = repo {
        let config = ctx.config(out)?;
        if !config.clis.contains_key(name) {
            // Check if it's a known auto-detected CLI
            let detected = detect::detect_known_clis();
            if detected.iter().any(|c| c.binary_name == name) {
                return Err(PawError::CliNotFound(format!(
                    "CLI '{name}' is auto-detected, not a custom CLI. Cannot remove."
                )));
            }
        }
    }

    let notice = config::remove_custom_cli(name)?;
    out.line(&format!("Removed custom CLI '{name}'."));
    if let Some(notice) = notice {
        out.line(&notice);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::CaptureOutput;

    // cli-machine-output: `list-clis --json` lists a configured CLI as
    // `custom`, with its display name and resolved absolute path.
    #[test]
    fn json_lists_a_custom_cli_as_custom() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join(".git-paw")).unwrap();
        std::fs::write(
            repo.path().join(".git-paw/config.toml"),
            "[clis.my-agent]\ncommand = \"cat\"\ndisplay_name = \"My Agent\"\n",
        )
        .unwrap();
        let config = config::load_config_from(&repo.path().join("no-global.toml"), repo.path())
            .unwrap()
            .config;
        let mut out = CaptureOutput::default();
        let listed = list_clis(
            &CommandContext::with_config(repo.path().to_path_buf(), config),
            ListClisOptions { json: true },
            &mut out,
        )
        .unwrap();

        let doc: serde_json::Value = serde_json::from_str(&out.lines.concat()).unwrap();
        assert_eq!(doc["schema_version"], 1);
        let clis = doc["clis"].as_array().unwrap();
        assert_eq!(clis.len(), listed.len());
        for entry in clis {
            for key in ["name", "display_name", "source", "path"] {
                assert!(entry[key].is_string(), "`{key}` is a string: {entry}");
            }
        }
        let mine = clis
            .iter()
            .find(|c| c["name"] == "my-agent")
            .unwrap_or_else(|| panic!("my-agent is listed: {doc}"));
        assert_eq!(mine["source"], "custom");
        assert_eq!(mine["display_name"], "My Agent");
        assert!(
            std::path::Path::new(mine["path"].as_str().unwrap()).is_absolute(),
            "{mine}"
        );
    }
}
