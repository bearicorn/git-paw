//! The command line: arguments, the dispatch into `app/`, and exit codes.

mod removed;
pub mod wire;

use std::ffi::OsString;

use clap::{CommandFactory, Parser, Subcommand};

use crate::app;
use crate::args::{
    CleanArgs, DoctorArgs, InitArgs, LandArgs, ProvisionArgs, StatusArgs, VerifyArgs,
};
use crate::error::{Exit, PawError};
use crate::output::Output;

/// git-paw: land the branches any agent built.
#[derive(Debug, Parser)]
#[command(
    name = "git-paw",
    bin_name = "git paw",
    version,
    about = "Land the branches any agent built: forecast collisions, order, rebase, re-test once, then fast-forward or push and follow each request until it merges.",
    after_help = "Quick start:\n  git paw init                    write the config; fill in [verify.checks] and the gate\n  git paw land --dry-run          the plan: order, collisions, parents\n  git paw land --all              land them\n  git paw status                  what is held, and the next command for each\n\nRun `git paw` with no command for the next step, and `git paw help agents` for the page an agent session reads.",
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
    #[command(
        after_long_help = "Examples:\n  git paw land --dry-run              the plan for every branch ahead of its target\n  git paw land feat/login feat/api    land these two, in this order\n  git paw land --all --json           land every branch git-paw would take; read the outcome as JSON\n  git paw land fix/typo               land a branch skipped as in use, once you know it is idle"
    )]
    Land(LandArgs),
    /// Run the gate's checks on branches, one at a time, naming each check that fails.
    #[command(
        after_long_help = "Examples:\n  git paw verify                      the gate on the current branch\n  git paw verify feat/login --check test\n  git paw verify feat/a feat/b --json"
    )]
    Verify(VerifyArgs),
    /// Set up a worktree: env files, shared caches, a port slot and hooks; prints its path last.
    #[command(
        after_long_help = "Examples:\n  git paw provision feat/login                    a worktree for an existing or new branch\n  git paw provision --name login --type feature   the branch from [branches.feature] name\n  cd \"$(git paw provision feat/login | tail -n 1)\"\n  git paw provision --remove .git-paw/worktrees/feat-login --delete"
    )]
    Provision(ProvisionArgs),
    /// Branches and requests: held items first, then each branch's state and next command.
    #[command(after_long_help = "Examples:\n  git paw status\n  git paw status feat/login --json")]
    Status(StatusArgs),
    /// Remove worktrees of landed branches, and the branches git-paw created once landed.
    #[command(
        after_long_help = "Examples:\n  git paw clean                       worktrees of landed branches\n  git paw clean feat/spike            stop following a branch that won't land; keeps the branch\n  git paw clean --all --force"
    )]
    Clean(CleanArgs),
    /// Check git, the config, commands and the state git-paw keeps; `--fix` repairs its own.
    #[command(
        after_long_help = "Examples:\n  git paw doctor\n  git paw doctor --fix                repair git-paw's records and clear what v0.23.0 left"
    )]
    Doctor(DoctorArgs),
    /// Write a version 3 config: the repository's file, or with `--local` this clone's.
    #[command(
        after_long_help = "Examples:\n  git paw init                        the repository's .git-paw/config.toml, to commit\n  git paw init --local                this clone's own file, nothing to commit"
    )]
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
        None => app::status::bare(wire::open(false).as_ref().map_err(Clone::clone), out),
        Some(Cmd::Land(a)) => {
            if a.strategy.is_some() {
                return Err(PawError::refused(
                    "`land --strategy` comes in v0.25.x; this release always rebases",
                ));
            }
            app::land::run(&wire::open(!a.dry_run)?, &a, out)
        }
        Some(Cmd::Verify(a)) => app::verify::run(&wire::open(true)?, &a, out),
        Some(Cmd::Provision(a)) => app::provision::run(&wire::open(false)?, &a, out),
        Some(Cmd::Status(a)) => app::status::run(&wire::open(false)?, &a, out),
        Some(Cmd::Clean(a)) => app::clean::run(&wire::open(false)?, &a, out),
        Some(Cmd::Doctor(a)) => {
            if a.live || a.cli.is_some() {
                return Err(PawError::refused(
                    "`doctor --live` is gone with the per-CLI code; `git paw doctor` checks git, the config and its commands",
                ));
            }
            app::doctor::run(&wire::open(false)?, &a, out)
        }
        Some(Cmd::Init(a)) => app::init::run(&wire::open(false)?, &a, out),
        Some(Cmd::Config {
            cmd:
                ConfigCmd::Check {
                    strict,
                    file,
                    json: _,
                },
        }) => app::config_check::run(&wire::open(false)?, strict, file.as_deref(), out),
        Some(Cmd::Config {
            cmd: ConfigCmd::Migrate { .. },
        }) => Err(PawError::refused(
            "`config migrate` is gone: run `git paw doctor --fix`, then `git paw init`, which keeps the old file as config.v2.toml and lists what to carry over, then commit the new file and run `git paw doctor --fix` once more",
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
            // Built first, so the usage line says `git paw land`, not `land`.
            let mut cmd = Cli::command();
            cmd.build();
            match cmd.find_subcommand_mut(name) {
                Some(sub) => {
                    out.line(sub.render_long_help().to_string().trim_end());
                    Ok(Exit::Done)
                }
                None => Err(PawError::refused(format!(
                    "no help topic `{name}`; try `git paw help agents` or `git paw --help`"
                ))),
            }
        }
        None => {
            out.line(Cli::command().render_long_help().to_string().trim_end());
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
