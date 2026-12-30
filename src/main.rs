//! The `git-paw` binary: parse, run one command, exit with its code.

#![warn(clippy::unwrap_used, clippy::expect_used)]

fn main() {
    std::process::exit(git_paw::cli::run(std::env::args_os()));
}
