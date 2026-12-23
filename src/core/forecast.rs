//! Collisions between branches, from `git merge-tree` results.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

/// The merge of two branches' tips.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pair {
    /// One branch.
    pub a: String,
    /// The other.
    pub b: String,
    /// Paths that conflict, tick-only overlaps already left out.
    pub conflicts: Vec<String>,
    /// Paths both change that merge cleanly: shown, not counted.
    pub overlap: Vec<String>,
}

/// What the forecast says about one branch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Standing {
    /// Paths that conflict with its target.
    pub target_conflicts: Vec<String>,
    /// Branches it collides with.
    pub collides_with: Vec<String>,
    /// Branches it changes a file with that merges cleanly.
    pub overlaps_with: Vec<String>,
    /// Conflicting paths, with its target and with other branches.
    pub conflict_paths: usize,
}

/// Each branch's standing from its conflicts with its target and the
/// pairwise merges.
pub fn standings(
    branches: &[String],
    target_conflicts: &BTreeMap<String, Vec<String>>,
    pairs: &[Pair],
) -> BTreeMap<String, Standing> {
    let mut out: BTreeMap<String, Standing> = BTreeMap::new();
    let mut paths: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for b in branches {
        let tc = target_conflicts.get(b).cloned().unwrap_or_default();
        paths
            .entry(b.clone())
            .or_default()
            .extend(tc.iter().cloned());
        out.insert(
            b.clone(),
            Standing {
                target_conflicts: tc,
                ..Standing::default()
            },
        );
    }
    for p in pairs {
        for (me, other) in [(&p.a, &p.b), (&p.b, &p.a)] {
            let Some(s) = out.get_mut(me) else { continue };
            if !p.conflicts.is_empty() {
                s.collides_with.push(other.clone());
                paths
                    .entry(me.clone())
                    .or_default()
                    .extend(p.conflicts.iter().cloned());
            } else if !p.overlap.is_empty() {
                s.overlaps_with.push(other.clone());
            }
        }
    }
    for (b, s) in &mut out {
        s.conflict_paths = paths.get(b).map_or(0, BTreeSet::len);
        s.collides_with.sort();
        s.overlaps_with.sort();
    }
    out
}

/// Whether two branches can conflict, from the paths each changes: they share
/// one, one has a file where the other has a folder, or one deleted a file in
/// a folder the other changes, as renaming the folder does. Each comes with the
/// paths it deleted.
pub fn may_collide(
    (a, gone_a): (&[String], &[String]),
    (b, gone_b): (&[String], &[String]),
) -> bool {
    let taken = |paths: &[String]| -> BTreeSet<String> {
        let above = |p: &String| -> Vec<String> {
            p.match_indices('/').map(|(i, _)| p[..i].into()).collect()
        };
        paths.iter().flat_map(above).collect()
    };
    let (under_a, under_b) = (taken(a), taken(b));
    let folders = |paths: &[String]| -> BTreeSet<String> {
        let folder = |p: &String| p.rsplit_once('/').map(|(dir, _)| dir.to_string());
        paths.iter().filter_map(folder).collect()
    };
    !overlap(a, b).is_empty()
        || !folders(gone_a).is_disjoint(&folders(b))
        || !folders(gone_b).is_disjoint(&folders(a))
        || a.iter().any(|p| under_b.contains(p))
        || b.iter().any(|p| under_a.contains(p))
}

/// Paths changed on both sides, from each side's changed paths.
pub fn overlap(a: &[String], b: &[String]) -> Vec<String> {
    let b: BTreeSet<&String> = b.iter().collect();
    a.iter().filter(|p| b.contains(p)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_can_collide_only_in_a_path_they_share() {
        let p = |list: &[&str]| -> Vec<String> { list.iter().map(ToString::to_string).collect() };
        let may_collide = |a: &[String], b: &[String]| super::may_collide((a, &[]), (b, &[]));
        assert!(may_collide(&p(&["a/b", "c"]), &p(&["c"])));
        assert!(
            may_collide(&p(&["a"]), &p(&["a/b/c"])),
            "a file and a folder"
        );
        assert!(may_collide(&p(&["a/b/c"]), &p(&["a/b"])));
        let (renamed, gone, added) = (p(&["lib/a", "core/a"]), p(&["lib/a"]), p(&["lib/b"]));
        assert!(super::may_collide((&renamed, &gone), (&added, &[])));
        assert!(super::may_collide((&added, &[]), (&renamed, &gone)));
        assert!(!may_collide(&p(&["lib/a"]), &added), "no folder renamed");
        assert!(!may_collide(&p(&["a/b", "a.txt"]), &p(&["c/b", "a.md"])));
    }

    #[test]
    fn counts_collisions_and_paths_but_not_clean_overlaps() {
        let names: Vec<String> = ["a", "b", "c"].iter().map(|s| (*s).to_string()).collect();
        let mut tc = BTreeMap::new();
        tc.insert("c".to_string(), vec!["x.rs".to_string()]);
        let pairs = vec![
            Pair {
                a: "a".into(),
                b: "b".into(),
                conflicts: vec!["y.rs".into(), "z.rs".into()],
                overlap: vec![],
            },
            Pair {
                a: "a".into(),
                b: "c".into(),
                conflicts: vec![],
                overlap: vec!["README.md".into()],
            },
        ];
        let s = standings(&names, &tc, &pairs);
        assert_eq!(s["a"].collides_with, vec!["b"]);
        assert_eq!(s["a"].overlaps_with, vec!["c"]);
        assert_eq!(s["a"].conflict_paths, 2);
        assert_eq!(s["c"].conflict_paths, 1);
        assert!(s["c"].collides_with.is_empty());
    }
}
