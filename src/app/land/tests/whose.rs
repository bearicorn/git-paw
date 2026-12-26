//! Whose commits land: what git-paw lands without a question, what it asks
//! about, and what the answers do.

use super::host::{clean, exists, provision};
use super::later::by_hand;
use super::*;
use crate::app::records::Starts;
use crate::args::ProvisionArgs;

fn gated() -> Repo {
    let r = Repo::new();
    r.config(GATED);
    r
}

/// The files on `main`.
fn on_main(r: &Repo) -> String {
    r.git(&["ls-tree", "--name-only", "main"])
}

fn base(b: &str, at: &str) -> LandArgs {
    LandArgs {
        base: Some(at.into()),
        ..args(&[b])
    }
}

fn into(b: &str, to: &str) -> LandArgs {
    LandArgs {
        into: Some(to.into()),
        ..args(&[b])
    }
}

/// `git paw provision <b> --from <from>`; its worktree, or why it refused.
fn from(r: &Repo, f: &Fakes, b: &str, from: &str) -> Result<std::path::PathBuf, PawError> {
    let new = ProvisionArgs {
        target: Some(b.into()),
        from: Some(from.into()),
        ..ProvisionArgs::default()
    };
    let (mut out, cap) = text();
    crate::app::provision::run(&r.env(f), &new, &mut out)?;
    Ok(cap.stdout().lines().last().unwrap().into())
}

/// The subjects of a plan item's commits.
fn subjects(item: &serde_json::Value, key: &str) -> Vec<String> {
    let list = item[key].as_array().unwrap().iter();
    list.map(|c| c["subject"].as_str().unwrap().to_string())
        .collect()
}

/// `feat/a` with a merge of `staging`, which has work `main` lacks.
fn merged(r: &Repo) {
    r.git(&["branch", "staging"]);
    commit_on(r, "staging", "theirs.txt");
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["checkout", "-q", "feat/a"]);
    r.git(&["merge", "-q", "--no-edit", "staging"]);
    r.git(&["checkout", "-q", "main"]);
}

#[test]
fn a_child_no_one_has_worked_on_yet_is_not_landed_and_cleaned() {
    for how in ["alone", "behind", "with its parent", "in a stack"] {
        let (r, f) = (gated(), Fakes::default());
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        from(&r, &f, "feat/b", "feat/a").unwrap();
        let mut names = vec!["feat/b"];
        if how == "behind" {
            commit_on(&r, "main", "m.txt");
        } else if how != "alone" {
            names.push("feat/a");
        }
        if how == "in a stack" {
            let c = from(&r, &f, "feat/c", "feat/b").unwrap();
            commit_in(&r, &c, "c.txt");
            names.push("feat/c");
        }
        let (_, doc) = land(&r, &f, &args(&names));
        let left = doc["plan"]["left_out"].as_array().unwrap();
        assert_eq!(left.len(), 1, "{how}: {doc}");
        assert_eq!(left[0]["branch"], "feat/b", "{how}: {doc}");
        let why = left[0]["reason"].as_str().unwrap();
        assert!(why.starts_with("nothing to land: all it has"), "{why}");
        assert_eq!(
            results(&doc),
            vec!["landed"; names.len() - 1],
            "{how}: {doc}"
        );
        clean(&r, &f);
        assert!(exists(&r, "feat/b"), "{how}");
        // Worked on, it lands with only that.
        let b = provision(&r, &f, "feat/b");
        commit_in(&r, &b, "b.txt");
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        assert_eq!(results(&doc), ["landed"], "{how}: {doc}");
        let item = &doc["plan"]["items"][0];
        assert_eq!(subjects(item, "commits"), ["b.txt"], "{how}: {doc}");
    }
}

#[test]
fn a_child_no_one_has_worked_on_yet_gets_no_request() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = from(&r, &f, "feat/b", "feat/a").unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(doc["plan"]["left_out"][0]["branch"], "feat/b", "{doc}");
    assert!(reqs.borrow().is_empty());
    commit_in(&r, &b, "b.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["requested", "requested"], "{doc}");
}

#[test]
fn a_child_taken_to_staging_leaves_what_main_has_under_it_out_and_says_so() {
    for mixed in [false, true] {
        let (r, f) = (gated(), Fakes::default());
        r.git(&["branch", "staging"]);
        commit_on(&r, "main", "m.txt");
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        let b = from(&r, &f, "feat/b", "feat/a").unwrap();
        commit_in(&r, &b, "b.txt");
        if mixed {
            // Landed on `main`, its first commit ends up under the parent's.
            land(&r, &f, &args(&["feat/b"]));
            by_hand(&a, &["rebase", "-q", "main"]);
            by_hand(&b, &["rebase", "-q", "feat/a"]);
            commit_in(&r, &b, "more.txt");
        }
        let (_, doc) = land(&r, &f, &into("feat/b", "staging"));
        if mixed {
            let left = &doc["plan"]["left_out"][0];
            let why = left["reason"].as_str().unwrap();
            assert!(why.contains("not all of feat/b"), "{doc}");
            let list = left["commits"].as_array().unwrap();
            assert!(list.iter().any(|c| c["subject"] == "b.txt"), "{doc}");
            continue;
        }
        assert_eq!(results(&doc), ["landed"], "{doc}");
        let item = &doc["plan"]["items"][0];
        assert_eq!(subjects(item, "commits"), ["b.txt"], "{doc}");
        assert_eq!(subjects(item, "leaves_out"), ["m.txt", "a.txt"], "{doc}");
        let files = r.git(&["ls-tree", "--name-only", "staging"]);
        assert!(
            files.contains("b.txt") && !files.contains("m.txt"),
            "{files}"
        );
    }
}

#[test]
fn what_a_child_left_out_lands_later_with_the_branch_it_was_made_on() {
    for together in [false, true] {
        let (r, f) = (gated(), Fakes::default());
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        let b = from(&r, &f, "feat/b", "feat/a").unwrap();
        commit_in(&r, &b, "b.txt");
        let child = from(&r, &f, "feat/c", "feat/b").unwrap();
        commit_in(&r, &child, "c.txt");
        // Rebased by that landing, its old tip holds the work it left out.
        land(&r, &f, &args(&["feat/c"]));
        assert!(!on_main(&r).contains("a.txt"));
        if together {
            // Now `feat/a` holds the work of `feat/b`, which leaves this out.
            r.git_in(&a, &["merge", "-q", "--ff-only", "feat/b"]);
            commit_in(&r, &a, "more.txt");
            f.ask.answering(&["y", "y"]);
        }
        let (_, doc) = land(
            &r,
            &f,
            &args(&["feat/b", "feat/a"][usize::from(!together)..]),
        );
        assert!(results(&doc).iter().all(|x| x == "landed"), "{doc}");
        let files = on_main(&r);
        assert!(files.contains("a.txt"), "{together}: {files} {doc}");
        assert_eq!(files.contains("b.txt"), together, "{files} {doc}");
    }
}

#[test]
fn a_child_provisioned_from_another_lands_with_only_its_own_commits() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = from(&r, &f, "feat/b", "feat/a").unwrap();
    assert!(b.join("a.txt").exists(), "it starts there");
    commit_in(&r, &b, "b.txt");
    let (exit, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!((exit, results(&doc)), (Exit::Done, vec!["landed".into()]));
    let item = &doc["plan"]["items"][0];
    assert_eq!(subjects(item, "commits"), ["b.txt"], "{doc}");
    assert_eq!(subjects(item, "leaves_out"), ["a.txt"], "{doc}");
    assert!(on_main(&r).contains("b.txt") && !on_main(&r).contains("a.txt"));
    // Neither the new name nor the one to start from is taken for the other.
    for (new, old) in [("feat/b", "feat/a"), ("feat/c", "feat/none")] {
        let why = from(&r, &f, new, old).unwrap_err();
        assert!(matches!(why, PawError::Refused(_)), "{why}");
    }
}

#[test]
fn a_base_on_the_command_line_lands_a_part_or_all() {
    for (at, whole) in [("feat/a", false), ("main", true)] {
        let (r, f) = (gated(), Fakes::default());
        r.branch("feat/a", "a.txt", "a\n");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        let (exit, doc) = land(&r, &f, &args(&["feat/b"]));
        assert_eq!(exit, Exit::NotAttempted, "{doc}");
        let left = &doc["plan"]["left_out"][0];
        assert_eq!(left["commits"].as_array().unwrap().len(), 2, "{doc}");
        let why = left["reason"].as_str().unwrap();
        for step in ["--base main;", "--base <commit>"] {
            assert!(why.contains(step), "{why}");
        }
        let (_, doc) = land(&r, &f, &base("feat/b", at));
        assert_eq!(results(&doc), ["landed"], "{doc}");
        let files = on_main(&r);
        assert!(files.contains("b.txt"), "{files}");
        assert_eq!(files.contains("a.txt"), whole, "{files}");
    }
}

#[test]
fn a_base_that_fits_no_branch_is_refused_and_changes_nothing() {
    let (r, f) = (gated(), Fakes::default());
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["checkout", "-q", "--orphan", "apart"]);
    r.commit_all("apart");
    r.git(&["checkout", "-q", "main"]);
    let before = r.tip("main");
    let two = LandArgs {
        base: Some("main".into()),
        ..args(&["feat/a", "apart"])
    };
    let wrong = [
        two,
        base("feat/a", "no-such-commit"),
        base("feat/a", "apart"),
        base("feat/a", "feat/a"),
    ];
    for args in wrong {
        let why = run(&r.env(&f), &args, &mut text().0).unwrap_err();
        assert!(matches!(why, PawError::Refused(_)), "{args:?}: {why}");
        assert!(why.to_string().contains("base"), "{args:?}: {why}");
    }
    assert_eq!(r.tip("main"), before);
}

#[test]
fn an_answer_holds_until_something_else_comes_in() {
    let (r, f) = (gated(), Fakes::default());
    merged(&r);
    f.procs.on(&["run-tests"], |_, _| exits(1, "no"));
    f.ask.answering(&["y"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    f.procs.0.borrow_mut().scripts.clear();
    // Its fix is its own; nobody is there to ask.
    f.ask.0.borrow_mut().terminal = false;
    commit_on(&r, "feat/a", "fix.txt");
    let dry = LandArgs {
        dry_run: true,
        ..args(&["feat/a"])
    };
    let (_, doc) = land(&r, &f, &dry);
    let item = &doc["plan"]["items"][0];
    assert_eq!(subjects(item, "commits").len(), 3, "{doc}");
    // More of `staging` is not.
    commit_on(&r, "staging", "later.txt");
    r.git(&["checkout", "-q", "feat/a"]);
    r.git(&["merge", "-q", "--no-edit", "staging"]);
    r.git(&["checkout", "-q", "main"]);
    let (_, doc) = land(&r, &f, &dry);
    let why = doc["plan"]["left_out"][0]["reason"].to_string();
    assert!(why.contains("it merged staging"), "{doc}");
}

#[test]
fn a_no_leaves_a_branch_and_what_is_built_on_it_and_notes_nothing() {
    let (r, f) = (gated(), Fakes::default());
    merged(&r);
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.branch("feat/c", "c.txt", "c\n");
    f.ask.answering(&["n"]);
    let (exit, doc) = land(&r, &f, &args(&["feat/a", "feat/b", "feat/c"]));
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert_eq!(doc["outcomes"][0]["branch"], "feat/c", "{doc}");
    assert_eq!(f.ask.0.borrow().asked.len(), 1);
    let env = r.env(&f);
    assert!(Starts::load(&*env.store).unwrap().of.is_empty());
}

#[test]
fn the_question_comes_after_the_commits_it_is_about() {
    let (r, f) = (gated(), Fakes::default());
    merged(&r);
    f.ask.answering(&["n"]);
    let (mut out, cap) = text();
    run(&r.env(&f), &args(&["feat/a"]), &mut out).unwrap_err();
    assert_eq!(f.ask.0.borrow().asked, ["Land all 2 commits of feat/a?"]);
    let said = cap.stderr();
    let at = |what: &str| said.find(what).unwrap_or_else(|| panic!("{what}: {said}"));
    let why = at("not all of feat/a is known to be made on it: it merged staging");
    assert!(why < at("theirs.txt"), "{said}");
}

#[test]
fn a_branch_tried_on_staging_lands_alone_unasked() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "staging"]);
    commit_on(&r, "staging", "theirs.txt");
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &into("feat/a", "staging"));
    commit_in(&r, &a, "a2.txt");
    let (_, doc) = land(&r, &f, &into("feat/a", "main"));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let out = subjects(&doc["plan"]["items"][0], "leaves_out");
    assert_eq!(out, ["theirs.txt"], "{doc}");
    let files = on_main(&r);
    assert!(files.contains("a.txt") && files.contains("a2.txt"));
    assert!(!files.contains("theirs"), "{files}");
}

#[test]
fn a_second_trip_to_staging_mixes_the_work_so_it_asks() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "staging"]);
    let a = provision(&r, &f, "feat/a");
    for (theirs, own) in [("one.txt", "a.txt"), ("two.txt", "a2.txt")] {
        commit_on(&r, "staging", theirs);
        commit_in(&r, &a, own);
        let (_, doc) = land(&r, &f, &into("feat/a", "staging"));
        assert_eq!(results(&doc), ["landed"], "{doc}");
    }
    let (_, doc) = land(&r, &f, &into("feat/a", "main"));
    let why = doc["plan"]["left_out"][0]["reason"].to_string();
    assert!(why.contains("mixed with its own"), "{doc}");
}

#[test]
fn a_commit_that_talks_like_a_rebase_is_still_a_commit() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    std::fs::write(a.join("a.txt"), "a\n").unwrap();
    r.git_in(&a, &["add", "a.txt"]);
    let subject = "note (finish): refs/heads/feat/a onto nothing";
    r.git_in(&a, &["commit", "-q", "-m", subject]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
}
