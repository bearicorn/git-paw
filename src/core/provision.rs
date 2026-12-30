//! Worktree locations, ids, port slots and the managed `.env.local` block.

use crate::config::PortsCfg;
use crate::util::slug;

/// The default worktree folder, inside the repository.
pub const DEFAULT_LOCATION: &str = ".git-paw/worktrees";

/// A worktree's path from `[worktree] location`: a template with `{id}` (and
/// `{repo}`) is the path itself; anything else is the folder it goes in.
pub fn worktree_path(location: Option<&str>, repo: &str, id: &str) -> String {
    let loc = location.unwrap_or(DEFAULT_LOCATION);
    let filled = loc.replace("{repo}", repo).replace("{id}", id);
    if loc.contains("{id}") {
        filled
    } else {
        format!("{}/{id}", filled.trim_end_matches('/'))
    }
}

/// A worktree id for a branch, unique among `taken`.
pub fn unique_id(branch: &str, taken: &[String]) -> String {
    let base = slug(branch);
    if !taken.contains(&base) {
        return base;
    }
    (2..=taken.len() + 2)
        .map(|n| format!("{base}-{n}"))
        .find(|c| !taken.contains(c))
        .unwrap_or(base)
}

/// The lowest port slot not in use.
pub fn free_slot(used: &[u32]) -> u32 {
    (0..=u32::try_from(used.len()).unwrap_or(u32::MAX))
        .find(|s| !used.contains(s))
        .unwrap_or(0)
}

/// Each port variable's value in a slot: slot `n` starts at
/// `base + n * stride`, one port per variable.
pub fn port_values(ports: &PortsCfg, slot: u32) -> Vec<(String, String)> {
    let start = ports.base + slot * ports.stride;
    ports
        .vars
        .iter()
        .zip(0u32..)
        .map(|(v, i)| (v.clone(), (start + i).to_string()))
        .collect()
}

/// `KEY=value` lines a hook printed, for the managed block.
pub fn hook_pairs(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .filter_map(|l| {
            let (k, v) = l.trim().split_once('=')?;
            let ok = !k.is_empty()
                && k.chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                && !k.starts_with(|c: char| c.is_ascii_digit());
            ok.then(|| (k.to_string(), v.to_string()))
        })
        .collect()
}

const BEGIN: &str = "# >>> git-paw: managed for this worktree, rewritten by `git paw provision`";
const END: &str = "# <<< git-paw";

/// `.env.local` with git-paw's block holding `pairs`; a key the block sets
/// is commented out wherever else the file sets it.
pub fn env_block(existing: Option<&str>, pairs: &[(String, String)]) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in existing.unwrap_or("").lines() {
        if line == BEGIN {
            inside = true;
            continue;
        }
        if line == END {
            inside = false;
            continue;
        }
        if inside {
            continue;
        }
        let key = line
            .trim_start_matches("export ")
            .split_once('=')
            .map(|(k, _)| k.trim());
        if key.is_some_and(|k| pairs.iter().any(|(p, _)| p == k)) && !line.starts_with('#') {
            out.push_str("# set by git-paw below: ");
            out.push_str(line);
            out.push('\n');
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if pairs.is_empty() {
        return out;
    }
    out.push_str(BEGIN);
    out.push('\n');
    for (k, v) in pairs {
        out.push_str(k);
        out.push('=');
        out.push_str(v);
        out.push('\n');
    }
    out.push_str(END);
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations_are_folders_or_templates() {
        assert_eq!(
            worktree_path(None, "app", "feat-x"),
            ".git-paw/worktrees/feat-x"
        );
        assert_eq!(
            worktree_path(Some("../{repo}-{id}"), "app", "feat-x"),
            "../app-feat-x"
        );
        assert_eq!(worktree_path(Some("/tmp/wt/"), "app", "x"), "/tmp/wt/x");
    }

    #[test]
    fn ids_and_slots_are_the_lowest_free() {
        assert_eq!(unique_id("feat/x", &[]), "feat-x");
        assert_eq!(
            unique_id("feat/x", &["feat-x".into(), "feat-x-2".into()]),
            "feat-x-3"
        );
        assert_eq!(free_slot(&[0, 1, 3]), 2);
        assert_eq!(free_slot(&[]), 0);
        let p = PortsCfg {
            vars: vec!["PORT".into(), "DB_PORT".into()],
            base: 3100,
            stride: 10,
        };
        assert_eq!(
            port_values(&p, 2),
            vec![
                ("PORT".into(), "3120".into()),
                ("DB_PORT".into(), "3121".into())
            ]
        );
    }

    #[test]
    fn the_block_replaces_itself_and_comments_out_copied_keys() {
        let copied = "PORT=8080\nAPI=x\n";
        let pairs = vec![
            ("PORT".to_string(), "3100".to_string()),
            ("DB".to_string(), "db_1".to_string()),
        ];
        let once = env_block(Some(copied), &pairs);
        assert!(
            once.starts_with("# set by git-paw below: PORT=8080\nAPI=x\n# >>> git-paw"),
            "{once}"
        );
        assert!(once.contains("PORT=3100\nDB=db_1\n# <<< git-paw\n"));
        let twice = env_block(Some(&once), &pairs);
        assert_eq!(once, twice);
        assert_eq!(
            hook_pairs("creating db\nDB=app_feat\nlower=no\n9X=no\n"),
            vec![("DB".to_string(), "app_feat".to_string())]
        );
    }
}
