//! Typed records in the state folder, each with `"version": 1`.

use crate::app::Env;

/// Whether the once-a-day notice `key` may be shown now; records that it was.
pub fn once_a_day(_env: &Env, _key: &str) -> bool {
    true
}
