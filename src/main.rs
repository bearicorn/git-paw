//! The `git-paw` binary: parse, run one command, exit with its code.

fn main() {
    std::process::exit(git_paw::cli::run(std::env::args_os()));
}
