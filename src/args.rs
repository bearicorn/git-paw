//! What each command was asked to do: the arguments `cli/` parses and hands
//! to a use case, which `app/` reads as plain values.

use clap::Args;

/// `git paw land`.
#[derive(Debug, Args, Default)]
pub struct LandArgs {
    /// Branches to land, in this order.
    pub branches: Vec<String>,
    /// Take every branch git-paw would take, without asking whether to land them.
    #[arg(long)]
    pub all: bool,
    /// Print the plan only.
    #[arg(long)]
    pub dry_run: bool,
    /// Land on this branch: one named branch whatever its type says, or
    /// every branch whose type has no `land` of its own.
    #[arg(long, value_name = "BRANCH")]
    pub into: Option<String>,
    /// Land only what the one named branch has after this commit, such as the
    /// last one of the branch it was made from; its target's name lands all of
    /// it. git-paw remembers it for that branch and target.
    #[arg(long, value_name = "COMMIT")]
    pub base: Option<String>,
    /// Land a named branch despite untracked files in its worktree. They stay
    /// there and don't land; the checks may have used them.
    #[arg(long)]
    pub force: bool,
    /// Allow a force-push that rewrites commits git-paw didn't push, or a push
    /// that puts back commits someone took out of the remote copy.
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
    /// Make a new branch from this one, instead of from its type's `base`. It
    /// lands after that one, and only with its own commits.
    #[arg(long, value_name = "BRANCH", conflicts_with = "remove")]
    pub from: Option<String>,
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
    /// Branches to clean up, with their worktrees and, in host mode, their
    /// copies on the remote; landed ones when none is named.
    pub branches: Vec<String>,
    /// Every branch git-paw follows, landed or not; one that hasn't landed
    /// keeps its branch.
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
    /// Removed in v0.24.0.
    #[arg(long, hide = true)]
    pub cli: Option<String>,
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
