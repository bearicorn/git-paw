//! Implementations of the ports: system git, local files, Unix processes,
//! JSON state files, the system clock and the terminal.

pub mod clock_sys;
pub mod files_fs;
pub mod git_cli;
pub mod procs_unix;
pub mod store_fs;
pub mod term;

/// The variables git sets for its hooks and aliases that say which repository
/// and index to use. git-paw finds its own from the folder it runs in, and
/// neither its git nor a check may work on another one.
const REPO_VARS: [&str; 11] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
    "GIT_NAMESPACE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_SHALLOW_FILE",
];
