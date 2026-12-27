//! Whose commits land: what git-paw lands without a question, what it asks
//! about, and what the answers do.

use super::host::{clean, exists, provision};
use super::later::{by_hand, put};
use super::*;
use crate::app::records::Starts;
use crate::args::{CleanArgs, ProvisionArgs};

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
    r.git(&["update-ref", "refs/remotes/origin/feat/d", "main"]);
    for (new, old, says) in [
        ("feat/b", "feat/a", "feat/b is there already"),
        ("feat/c", "feat/none", "no branch `feat/none`"),
        ("feat/d", "feat/a", "origin/feat/d is there already"),
    ] {
        let why = from(&r, &f, new, old).unwrap_err();
        assert!(matches!(why, PawError::Refused(_)), "{why}");
        assert!(why.to_string().contains(says), "{why}");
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

#[test]
fn a_plan_says_that_what_stays_out_takes_a_rebase() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = from(&r, &f, "feat/b", "feat/a").unwrap();
    commit_in(&r, &b, "b.txt");
    for (one, step) in [("feat/b", "rebase onto main, gate"), ("feat/a", ": gate")] {
        let (mut out, cap) = text();
        let dry = LandArgs {
            dry_run: true,
            json: false,
            ..args(&[one])
        };
        run(&r.env(&f), &dry, &mut out).unwrap();
        let said = cap.stdout();
        assert!(said.contains(step), "{said}");
    }
}

#[test]
fn a_branch_left_out_has_its_list_of_commits_also_when_that_is_empty() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "feat/a"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    let left = &doc["plan"]["left_out"][0];
    assert_eq!(left["commits"], serde_json::json!([]), "{doc}");
}

#[test]
fn a_deleted_setup_tells_in_json_how_to_bring_its_branch_back() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    let tip = r.tip("feat/a");
    let remove = ProvisionArgs {
        remove: Some(a.display().to_string()),
        delete: true,
        ..ProvisionArgs::default()
    };
    for deleted in [true, false] {
        let (mut out, cap) = crate::testing::json();
        crate::app::provision::run(&r.env(&f), &remove, &mut out).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&cap.stdout()).unwrap();
        assert_eq!(doc["deleted_branch"], deleted, "{doc}");
        let back = doc["bring_back"].as_str().unwrap_or_default();
        let step = format!("git branch feat/a {}", &tip[..10]);
        assert_eq!(back.contains(&step), deleted, "{doc}");
    }
}

#[test]
fn a_squash_onto_the_target_after_a_merge_is_asked_about() {
    for merged in [true, false] {
        let (r, f) = (gated(), Fakes::default());
        r.git(&["branch", "staging"]);
        commit_on(&r, "staging", "theirs.txt");
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        if merged {
            by_hand(&a, &["merge", "-q", "--no-edit", "staging"]);
        } else {
            commit_in(&r, &a, "more.txt");
        }
        by_hand(&a, &["reset", "-q", "--soft", "main"]);
        by_hand(&a, &["commit", "-q", "-m", "all"]);
        let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
        let want = [Exit::Done, Exit::NotAttempted][usize::from(merged)];
        assert_eq!(exit, want, "{doc}");
        assert!(!on_main(&r).contains("theirs.txt"));
    }
}

#[test]
fn a_child_put_on_its_landed_parent_by_hand_lands_in_a_later_run() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = from(&r, &f, "feat/b", "feat/a").unwrap();
    commit_in(&r, &b, "b.txt");
    commit_on(&r, "main", "since.txt");
    by_hand(&a, &["rebase", "-q", "main"]);
    by_hand(&b, &["rebase", "-q", "feat/a"]);
    for (one, more) in [
        ("feat/a", None),
        ("feat/b", Some("later.txt")),
        ("feat/b", None),
    ] {
        let (exit, doc) = land(&r, &f, &args(&[one]));
        assert_eq!(exit, Exit::Done, "{doc}");
        if let Some(file) = more {
            commit_in(&r, &b, file);
        }
    }
    assert!(on_main(&r).contains("later.txt"));
}

#[test]
fn what_a_base_left_out_can_be_brought_back_after_a_clean() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    let tip = r.tip("feat/a");
    let part = |dry_run| LandArgs {
        dry_run,
        ..base("feat/a", "feat/a~1")
    };
    let (_, doc) = land(&r, &f, &part(true));
    let same = doc["plan"]["command"].as_str().unwrap();
    assert!(same.contains("--base 'feat/a~1'"), "{same}");
    assert_eq!(land(&r, &f, &part(false)).0, Exit::Done);
    let (mut out, cap) = text();
    crate::app::clean::run(&r.env(&f), &CleanArgs::default(), &mut out).unwrap();
    let said = cap.stdout();
    let step = format!("`git branch feat/a.whole {}`", &tip[..10]);
    assert!(said.contains(&step), "{said}");
    r.git(&["reflog", "expire", "--expire=now", "--all"]);
    r.git(&["gc", "-q", "--prune=now"]);
    assert_eq!(r.git(&["show", &format!("{tip}~1:one.txt")]), "work");
}

#[test]
fn the_steps_of_a_conflict_with_a_part_left_out_end_in_a_landing() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "staging"]);
    commit_on(&r, "staging", "theirs.txt");
    let a = provision(&r, &f, "feat/a");
    by_hand(&a, &["merge", "-q", "staging"]);
    commit_in(&r, &a, "same.txt");
    commit_on(&r, "main", "same.txt");
    let (_, doc) = land(&r, &f, &base("feat/a", "staging"));
    assert_eq!(results(&doc), ["held"], "{doc}");
    let next = doc["outcomes"][0]["next"].as_array().unwrap();
    let step = next
        .iter()
        .any(|n| n == "then: git paw land feat/a --base main");
    assert!(step, "{doc}");
    by_hand(
        &a,
        &["rebase", "-q", "-X", "theirs", "--onto", "main", "staging"],
    );
    let (exit, doc) = land(&r, &f, &base("feat/a", "main"));
    assert_eq!(exit, Exit::Done, "{doc}");
    assert!(!on_main(&r).contains("theirs.txt"));
}

#[test]
fn a_child_moved_onto_a_commit_its_parent_dropped_is_asked_about() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = from(&r, &f, "feat/b", "feat/a").unwrap();
    commit_in(&r, &b, "b.txt");
    commit_in(&r, &a, "lib.txt");
    by_hand(&b, &["rebase", "-q", "feat/a"]);
    commit_in(&r, &b, "uses-lib.txt");
    by_hand(&a, &["reset", "-q", "--hard", "HEAD~1"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let why = doc["plan"]["left_out"][0]["reason"].as_str().unwrap();
    assert!(why.contains("that feat/a doesn't have any more"), "{doc}");
}

#[test]
fn a_commit_changed_in_a_rebase_by_hand_stays_until_main_has_it() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "staging"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    land(&r, &f, &args(&["feat/a"]));
    let more = "touch new.txt && git add new.txt && git commit -q --amend --no-edit";
    by_hand(&a, &["rebase", "-q", "--exec", more, "HEAD~1"]);
    let (exit, doc) = land(&r, &f, &into("feat/a", "staging"));
    assert_eq!(exit, Exit::Done, "{doc}");
    clean(&r, &f);
    assert!(exists(&r, "feat/a") && !on_main(&r).contains("new.txt"));
}

#[test]
fn work_main_undid_isnt_brought_back_by_a_parent_that_merged_it() {
    for how in ["revert", "rm"] {
        let (r, f) = (gated(), Fakes::default());
        let b = provision(&r, &f, "feat/b");
        commit_in(&r, &b, "b.txt");
        let a = from(&r, &f, "feat/a", "feat/b").unwrap();
        commit_in(&r, &a, "a.txt");
        let old = r.tip("feat/a");
        land(&r, &f, &args(&["feat/a"]));
        if how == "revert" {
            r.git(&["revert", "--no-edit", "HEAD"]);
        } else {
            r.git(&["rm", "-q", "a.txt"]);
            r.git(&["commit", "-q", "-m", "drop it"]);
        }
        by_hand(&b, &["merge", "-q", "--no-edit", &old]);
        commit_in(&r, &b, "more.txt");
        let (exit, doc) = land(&r, &f, &args(&["feat/b"]));
        assert_eq!(exit, Exit::NotAttempted, "{how}: {doc}");
        let why = doc["plan"]["left_out"][0]["reason"].as_str().unwrap();
        assert!(why.contains("it holds work that main undid"), "{doc}");
        assert!(!on_main(&r).contains("a.txt"), "{how}");
    }
}

#[test]
fn a_base_the_branch_doesnt_hold_is_refused() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "secret.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    by_hand(&a, &["mv", "secret.txt", "a.txt"]);
    by_hand(&a, &["commit", "-q", "--amend", "--no-edit"]);
    let run = |at: &str| {
        let (mut out, _cap) = text();
        run(&r.env(&f), &base("feat/b", at), &mut out)
    };
    let why = run("feat/a").unwrap_err();
    assert!(matches!(why, PawError::Refused(_)), "{why}");
    assert!(why.to_string().contains("feat/a isn't in feat/b"), "{why}");
    assert_eq!(run("feat/b~1").unwrap(), Exit::Done);
    assert!(on_main(&r).contains("b.txt") && !on_main(&r).contains("secret.txt"));
}

#[test]
fn a_name_others_once_landed_on_says_nothing_of_a_new_branch() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "staging"]);
    commit_on(&r, "staging", "theirs.txt");
    r.git(&["branch", "spike"]);
    let x = provision(&r, &f, "feat/x");
    commit_in(&r, &x, "x.txt");
    land(&r, &f, &into("feat/x", "spike"));
    assert_eq!(land(&r, &f, &args(&["spike"])).0, Exit::Done);
    r.git(&["branch", "-D", "spike"]);
    r.git(&["branch", "spike"]);
    commit_on(&r, "spike", "own.txt");
    r.git(&["checkout", "-q", "spike"]);
    r.git(&["merge", "-q", "--no-edit", "staging"]);
    r.git(&["checkout", "-q", "main"]);
    let (exit, doc) = land(&r, &f, &args(&["spike"]));
    assert_eq!(exit, Exit::NotAttempted, "{doc}");
    assert!(!on_main(&r).contains("theirs.txt"));
}

#[test]
fn a_note_of_a_branch_that_is_gone_isnt_for_one_renamed_to_it() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = from(&r, &f, "feat/b", "feat/a").unwrap();
    r.git(&["worktree", "remove", b.to_str().unwrap()]);
    r.git(&["branch", "-D", "feat/b"]);
    by_hand(&a, &["branch", "-m", "feat/a", "feat/b"]);
    commit_in(&r, &a, "b.txt");
    let (exit, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(exit, Exit::Done, "{doc}");
    assert!(on_main(&r).contains("a.txt"), "{doc}");
}

#[test]
fn reworded_and_squashed_commits_and_an_amended_merge_of_main_need_no_question() {
    for how in ["reword", "squash", "merge"] {
        let (r, f) = (gated(), Fakes::default());
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "one.txt");
        commit_in(&r, &a, "two.txt");
        commit_on(&r, "main", "since.txt");
        if how == "merge" {
            by_hand(&a, &["merge", "-q", "--no-edit", "main"]);
            by_hand(&a, &["commit", "-q", "--amend", "-m", "take main in"]);
        } else {
            let all = "git reset -q --soft HEAD~1 && git commit -q --amend -m new";
            let one = "git commit -q --amend -m new";
            let exec = if how == "squash" { all } else { one };
            by_hand(&a, &["rebase", "-q", "--exec", "true", "main"]);
            by_hand(&a, &["rebase", "-q", "--exec", exec, "HEAD~1"]);
        }
        let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
        assert_eq!(exit, Exit::Done, "{how}: {doc}");
        assert!(on_main(&r).contains("two.txt"));
    }
}

#[test]
fn a_child_keeps_its_commit_that_its_parent_took_in_and_dropped_again() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = from(&r, &f, "feat/b", "feat/a").unwrap();
    commit_in(&r, &b, "one.txt");
    by_hand(&a, &["merge", "-q", "--ff-only", "feat/b"]);
    land(&r, &f, &args(&["feat/a"]));
    commit_in(&r, &b, "two.txt");
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    by_hand(&a, &["reset", "-q", "--hard", "HEAD~1"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    let item = &doc["plan"]["items"][1];
    assert_eq!(subjects(item, "commits"), ["one.txt", "two.txt"], "{doc}");
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
    assert!(files.contains("one.txt"), "{doc}");
}

#[test]
fn a_child_squashed_into_its_parent_sends_only_what_came_after() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = from(&r, &f, "feat/b", "feat/a").unwrap();
    put(&r, &b, "same.txt", "one\n");
    put(&r, &b, "same.txt", "two\n");
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    let other = elsewhere(&r);
    let git = |args: &[&str]| r.git_in(&other, args);
    git(&["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    git(&["merge", "-q", "--squash", "origin/feat/b"]);
    git(&["commit", "-q", "-m", "squashed"]);
    git(&["push", "-q", "origin", "feat/a"]);
    reqs.borrow_mut().get_mut("feat/b").unwrap()["state"] = "merged".into();
    by_hand(&a, &["pull", "-q", "origin", "feat/a"]);
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    commit_in(&r, &b, "more.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/feat/a..origin/feat/b"]);
    assert_eq!(own.trim(), "more.txt", "{doc}");
}

#[test]
fn a_host_plan_tells_what_a_child_loses_and_what_came_into_it() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.git(&["branch", "staging"]);
    commit_on(&r, "staging", "theirs.txt");
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    commit_in(&r, &a, "lib.txt");
    let b = from(&r, &f, "feat/b", "feat/a").unwrap();
    commit_in(&r, &b, "b.txt");
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    by_hand(&a, &["reset", "-q", "--hard", "HEAD~1"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    let item = &doc["plan"]["items"][1];
    assert_eq!(subjects(item, "leaves_out"), ["lib.txt"], "{doc}");
    let other = from(&r, &f, "feat/c", "feat/a").unwrap();
    commit_in(&r, &other, "c.txt");
    by_hand(&other, &["cherry-pick", "staging"]);
    let mut dry = args(&["feat/c"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let asks = &doc["plan"]["items"][0]["asks"];
    assert!(asks[0].as_str().unwrap().contains("cherry-pick"), "{doc}");
}
