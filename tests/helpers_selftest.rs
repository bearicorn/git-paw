//! Runs the shared test helpers' own tests once, rather than in each of the
//! test binaries that include the helpers.

mod helpers;
#[path = "helpers/selftest.rs"]
mod selftest;
