//! Checkbox files: a conflict over ticks alone, in a file `[land] ticks`
//! names, is resolved by keeping every tick.

use crate::util::glob_match;

/// Whether `path` is a checkbox file under the `[land] ticks` globs.
pub fn is_tick_file(path: &str, globs: &[String]) -> bool {
    globs.iter().any(|g| glob_match(g, path))
}

/// Lines with their line endings, so a line-ending change is a change.
fn lines_of(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// Whether `new` is `old` with a `- [ ]` (or `* [ ]`) box ticked as `[x]` or
/// `[X]`, and nothing else changed.
fn is_tick(old: &str, new: &str) -> bool {
    let indent = old.len() - old.trim_start_matches([' ', '\t']).len();
    let (lead, body) = old.split_at(indent);
    let Some(bullet) = body.get(..2).filter(|b| *b == "- " || *b == "* ") else {
        return false;
    };
    let Some(rest) = body[2..].strip_prefix("[ ]") else {
        return false;
    };
    ["[x]", "[X]"]
        .iter()
        .any(|tick| new == format!("{lead}{bullet}{tick}{rest}"))
}

/// Whether `side` differs from `base` only by ticked boxes: the same lines,
/// and every line that differs turns `[ ]` into `[x]`. Unticking, rewording,
/// adding, removing or reordering a line is not.
pub fn is_ticks_only(base: &str, side: &str) -> bool {
    let (base, side) = (lines_of(base), lines_of(side));
    base.len() == side.len() && base.iter().zip(&side).all(|(b, s)| b == s || is_tick(b, s))
}

/// The base with every line ticked that either side ticked. Both sides must
/// be [`is_ticks_only`] against `base`.
pub fn union_ticks(base: &str, ours: &str, theirs: &str) -> String {
    let (ours, theirs) = (lines_of(ours), lines_of(theirs));
    lines_of(base)
        .iter()
        .enumerate()
        .map(|(i, line)| {
            [ours.get(i), theirs.get(i)]
                .into_iter()
                .flatten()
                .find(|side| *side != line)
                .unwrap_or(line)
        })
        .copied()
        .collect()
}

/// The merged text for a conflicted checkbox file whose two sides each
/// changed only ticks; `None` for any other conflict.
pub fn resolve(path: &str, globs: &[String], versions: &[Option<String>; 3]) -> Option<String> {
    let [Some(base), Some(ours), Some(theirs)] = versions else {
        return None;
    };
    (is_tick_file(path, globs) && is_ticks_only(base, ours) && is_ticks_only(base, theirs))
        .then(|| union_ticks(base, ours, theirs))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "# Tasks\n- [ ] one\n- [ ] two\n  * [ ] nested\n";

    #[test]
    fn only_ticks_count_as_ticks_only() {
        let cases = [
            (
                "ticked",
                "# Tasks\n- [x] one\n- [ ] two\n  * [ ] nested\n",
                true,
            ),
            (
                "capital",
                "# Tasks\n- [ ] one\n- [X] two\n  * [ ] nested\n",
                true,
            ),
            (
                "nested",
                "# Tasks\n- [ ] one\n- [ ] two\n  * [x] nested\n",
                true,
            ),
            ("unchanged", BASE, true),
            (
                "reworded",
                "# Tasks\n- [x] one!\n- [ ] two\n  * [ ] nested\n",
                false,
            ),
            (
                "added",
                "# Tasks\n- [ ] one\n- [ ] two\n  * [ ] nested\n- [ ] three\n",
                false,
            ),
            ("unticked", "# Tasks\n- [ ] one\n", false),
        ];
        for (name, side, want) in cases {
            assert_eq!(is_ticks_only(BASE, side), want, "{name}");
        }
        assert!(!is_ticks_only("- [x] a\n", "- [ ] a\n"));
        assert!(!is_ticks_only("1. [ ] a\n", "1. [x] a\n"));
        assert!(!is_ticks_only("- [ ] a\n", "- [ ] a\r\n"));
    }

    #[test]
    fn keeps_every_tick_from_both_sides() {
        let ours = "# Tasks\n- [x] one\n- [ ] two\n  * [ ] nested\n";
        let theirs = "# Tasks\n- [ ] one\n- [ ] two\n  * [x] nested\n";
        let globs = vec!["tasks.md".to_string()];
        let v = [Some(BASE.into()), Some(ours.into()), Some(theirs.into())];
        assert_eq!(
            resolve("openspec/changes/a/tasks.md", &globs, &v).as_deref(),
            Some("# Tasks\n- [x] one\n- [ ] two\n  * [x] nested\n")
        );
        assert_eq!(resolve("README.md", &globs, &v), None);
        let edited = [
            Some(BASE.into()),
            Some("# Other\n".into()),
            Some(theirs.into()),
        ];
        assert_eq!(resolve("tasks.md", &globs, &edited), None);
    }
}
