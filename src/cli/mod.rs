//! The command line: arguments, the dispatch into `app/`, and exit codes.

pub mod output;
mod removed;

use std::ffi::OsString;

use clap::{Args, CommandFactory, Parser, Subcommand};

use crate::app;
use crate::error::{Exit, PawError};
use output::Output;

/// git-paw: land the branches any agent built.
#[derive(Debug, Parser)]
#[command(
    name = "git-paw",
    bin_name = "git paw",
    version,
    about = "Land the branches any agent built: forecast collisions, order, rebase, re-test once, then fast-forward or push and follow each request until it merges.",
    after_help = "Run `git paw` with no command for the next step, and `git paw help agents` for the page an agent session reads.",
    disable_help_subcommand = true
)]
pub struct Cli {
    /// The command; with none, the status and the next step.
    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

/// The commands.
#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// Forecast, order and land branches: fast-forward (local mode) or push and open a request
    /// per branch (host mode); run again later to notice merged requests and restack.
    Land(LandArgs),
    /// Run the gate's checks on branches, one at a time, naming each check that fails.
    Verify(VerifyArgs),
    /// Set up a worktree: env files, shared caches, a port slot and hooks; prints its path last.
    Provision(ProvisionArgs),
    /// Branches and requests: held items first, then each branch's state and next command.
    Status(StatusArgs),
    /// Remove worktrees of landed branches, and the branches git-paw created once landed.
    Clean(CleanArgs),
    /// Check git, the config, commands and the state git-paw keeps; `--fix` repairs its own.
    Doctor(DoctorArgs),
    /// Write a version 3 config: the repository's file, or with `--local` this clone's.
    Init(InitArgs),
    /// Config commands.
    Config {
        /// The config command.
        #[command(subcommand)]
        cmd: ConfigCmd,
    },
    /// Help on a command, or `help agents` for the page an agent session reads.
    Help {
        /// `agents`, or a command name.
        topic: Option<String>,
    },
    /// Print a shell completion script.
    Completions {
        /// The shell.
        shell: clap_complete::Shell,
    },
    /// A removed v0.23.0 command, or a later release's.
    #[command(external_subcommand)]
    Other(Vec<OsString>),
}

/// `git paw land`.
#[derive(Debug, Args, Default)]
pub struct LandArgs {
    /// Branches to land, in this order.
    pub branches: Vec<String>,
    /// Take every branch git-paw would take, without asking.
    #[arg(long)]
    pub all: bool,
    /// Print the plan only.
    #[arg(long)]
    pub dry_run: bool,
    /// Land on this branch instead of each branch's configured target.
    #[arg(long, value_name = "BRANCH")]
    pub into: Option<String>,
    /// Land a named branch a skip held back; never past a refusal.
    #[arg(long)]
    pub force: bool,
    /// Force-push a remote copy you pushed that the rebase rewrites.
    #[arg(long)]
    pub rewrite_remote: bool,
    /// Reserved for v0.25.x.
    #[arg(long, hide = true)]
    pub strategy: Option<String>,
    /// Print one JSON document.
    #[arg(long)]
    pub json: bool,
}

/// `git paw verify`.
#[derive(Debug, Args, Default)]
pub struct VerifyArgs {
    /// Branches to check; the current branch when none is named.
    pub branches: Vec<String>,
    /// Run only this check.
    #[arg(long, value_name = "NAME")]
    pub check: Option<String>,
    /// Print one JSON document.
    #[arg(long)]
    pub json: bool,
}

/// `git paw provision`.
#[derive(Debug, Args, Default)]
pub struct ProvisionArgs {
    /// A branch to make a worktree for, or the path of a worktree another tool made.
    pub target: Option<String>,
    /// Make the branch from a type's template: the `{name}` part.
    #[arg(long, value_name = "SLUG", requires = "kind")]
    pub name: Option<String>,
    /// The branch type for `--name`.
    #[arg(long = "type", value_name = "TYPE", requires = "name")]
    pub kind: Option<String>,
    /// Run `on_remove` and free the port slot of the worktree at this path.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["target", "name"])]
    pub remove: Option<String>,
    /// With `--remove`: also remove the worktree, and its branch once landed.
    #[arg(long, requires = "remove")]
    pub delete: bool,
    /// Print one JSON document.
    #[arg(long)]
    pub json: bool,
}

/// `git paw status`.
#[derive(Debug, Args, Default)]
pub struct StatusArgs {
    /// One branch's report.
    pub branch: Option<String>,
    /// Print one JSON document.
    #[arg(long)]
    pub json: bool,
}

/// `git paw clean`.
#[derive(Debug, Args, Default)]
pub struct CleanArgs {
    /// Branches to clean up; landed ones when none is named.
    pub branches: Vec<String>,
    /// Every worktree git-paw made.
    #[arg(long)]
    pub all: bool,
    /// Don't ask about worktrees with uncommitted changes.
    #[arg(long)]
    pub force: bool,
    /// Print one JSON document.
    #[arg(long)]
    pub json: bool,
}

/// `git paw doctor`.
#[derive(Debug, Args, Default)]
pub struct DoctorArgs {
    /// Repair git-paw's own records and what v0.23.0 left behind.
    #[arg(long)]
    pub fix: bool,
    /// Removed in v0.24.0.
    #[arg(long, hide = true)]
    pub live: bool,
    /// Print one JSON document.
    #[arg(long)]
    pub json: bool,
}

/// `git paw init`.
#[derive(Debug, Args, Default)]
pub struct InitArgs {
    /// Write this clone's local file instead of the repository's.
    #[arg(long)]
    pub local: bool,
}

/// `git paw config`.
#[derive(Debug, Subcommand)]
pub enum ConfigCmd {
    /// Validate the working tree's config without running anything.
    Check {
        /// Fail on any warning, for CI.
        #[arg(long)]
        strict: bool,
        /// Check this file instead of the working tree's.
        #[arg(long, value_name = "PATH")]
        file: Option<String>,
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
    },
    /// Removed in v0.24.0.
    #[command(hide = true)]
    Migrate {
        /// Ignored.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        rest: Vec<String>,
    },
}

/// Parses the arguments, runs the command and returns the exit code.
pub fn run(args: impl IntoIterator<Item = OsString>) -> i32 {
    let cli = match Cli::try_parse_from(args) {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return e.exit_code();
        }
    };
    let json = match &cli.cmd {
        Some(Cmd::Land(a)) => a.json,
        Some(Cmd::Verify(a)) => a.json,
        Some(Cmd::Provision(a)) => a.json,
        Some(Cmd::Status(a)) => a.json,
        Some(Cmd::Clean(a)) => a.json,
        Some(Cmd::Doctor(a)) => a.json,
        Some(Cmd::Config {
            cmd: ConfigCmd::Check { json, .. },
        }) => *json,
        _ => false,
    };
    let mut out = Output::new(json);
    match dispatch(cli.cmd, &mut out) {
        Ok(exit) => exit.code(),
        Err(e) => {
            out.error(&e);
            e.code()
        }
    }
}

fn dispatch(cmd: Option<Cmd>, out: &mut Output) -> Result<Exit, PawError> {
    match cmd {
        None => app::status::bare(out),
        Some(Cmd::Land(a)) => {
            if a.strategy.is_some() {
                return Err(PawError::refused(
                    "`land --strategy` comes in v0.25.x; this release always rebases",
                ));
            }
            app::land::run(&a, out)
        }
        Some(Cmd::Verify(a)) => app::verify::run(&a, out),
        Some(Cmd::Provision(a)) => app::provision::run(&a, out),
        Some(Cmd::Status(a)) => app::status::run(&a, out),
        Some(Cmd::Clean(a)) => app::clean::run(&a, out),
        Some(Cmd::Doctor(a)) => {
            if a.live {
                return Err(PawError::refused(
                    "`doctor --live` is gone with the per-CLI code; `git paw doctor` checks git, the config and its commands",
                ));
            }
            app::doctor::run(&a, out)
        }
        Some(Cmd::Init(a)) => app::init::run(&a, out),
        Some(Cmd::Config {
            cmd:
                ConfigCmd::Check {
                    strict,
                    file,
                    json: _,
                },
        }) => app::config_check::run(strict, file.as_deref(), out),
        Some(Cmd::Config {
            cmd: ConfigCmd::Migrate { .. },
        }) => Err(PawError::refused(
            "`config migrate` is gone: run `git paw doctor --fix`, then `git paw init`, which keeps the old file as config.v2.toml and lists what to carry over",
        )),
        Some(Cmd::Help { topic }) => help(topic.as_deref(), out),
        Some(Cmd::Completions { shell }) => {
            clap_complete::generate(
                shell,
                &mut Cli::command(),
                "git-paw",
                &mut std::io::stdout(),
            );
            Ok(Exit::Done)
        }
        Some(Cmd::Other(words)) => Err(removed::refusal(&words)),
    }
}

fn help(topic: Option<&str>, out: &mut Output) -> Result<Exit, PawError> {
    match topic {
        Some("agents") => {
            out.line(app::help::AGENTS);
            Ok(Exit::Done)
        }
        Some(name) => {
            let mut cmd = Cli::command();
            match cmd.find_subcommand_mut(name) {
                Some(sub) => {
                    let _ = sub.print_long_help();
                    Ok(Exit::Done)
                }
                None => Err(PawError::refused(format!(
                    "no help topic `{name}`; try `git paw help agents` or `git paw --help`"
                ))),
            }
        }
        None => {
            let _ = Cli::command().print_long_help();
            Ok(Exit::Done)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_tree_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_land_with_its_flags() {
        let cli = Cli::try_parse_from(["git-paw", "land", "a", "b", "--dry-run", "--into", "rel"])
            .unwrap();
        let Some(Cmd::Land(a)) = cli.cmd else {
            panic!()
        };
        assert_eq!(a.branches, vec!["a", "b"]);
        assert!(a.dry_run);
        assert_eq!(a.into.as_deref(), Some("rel"));
    }

    #[test]
    fn unknown_commands_reach_the_removed_table() {
        let cli = Cli::try_parse_from(["git-paw", "start", "--cli", "claude"]).unwrap();
        assert!(matches!(cli.cmd, Some(Cmd::Other(_))));
    }

    #[test]
    fn provision_name_needs_a_type() {
        assert!(Cli::try_parse_from(["git-paw", "provision", "--name", "x"]).is_err());
        assert!(
            Cli::try_parse_from(["git-paw", "provision", "--name", "x", "--type", "feature"])
                .is_ok()
        );
    }
}
