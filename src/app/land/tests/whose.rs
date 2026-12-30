//! Whose commits land: what git-paw lands without a question, what it asks
//! about, and what the answers do.

use super::host::{clean, exists, provision};
use super::later::{by_hand, put};
use super::*;
use crate::app::records::Starts;
use crate::args::{CleanArgs, ProvisionArgs, StatusArgs};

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

/// The commands in the reason of the one branch left out, `<commit>` filled in.
fn printed(doc: &serde_json::Value, commit: &str) -> Vec<LandArgs> {
    let why = doc["plan"]["left_out"][0]["reason"].as_str().unwrap();
    let after = why.split("git paw land ").skip(1);
    let one = |cmd: &str| {
        let words = cmd.split(';').next().unwrap().replace("<commit>", commit);
        let words: Vec<&str> = words.split_whitespace().collect();
        let given = |flag: &str| {
            let at = words.iter().position(|w| *w == flag);
            at.and_then(|i| words.get(i + 1)).map(ToString::to_string)
        };
        LandArgs {
            base: given("--base"),
            into: given("--into"),
            ..args(&[words[0]])
        }
    };
    after.map(one).collect()
}

/// `feat/a` once landed on `staging`, after a commit of somebody else's there, with
/// a copy of a helper's commit since.
fn tried_and_helped(r: &Repo, f: &Fakes) -> std::path::PathBuf {
    r.git(&["branch", "staging"]);
    commit_on(r, "staging", "theirs.txt");
    r.branch("helper", "help.txt", "h\n");
    let a = provision(r, f, "feat/a");
    commit_in(r, &a, "a.txt");
    land(r, f, &into("feat/a", "staging"));
    by_hand(&a, &["cherry-pick", "helper"]);
    a
}

#[test]
fn an_answer_for_one_target_is_none_for_another() {
    for how in ["yes", "the target", "a part"] {
        let (r, f) = (gated(), Fakes::default());
        let a = tried_and_helped(&r, &f);
        let mut again = into("feat/a", "staging");
        match how {
            "yes" => f.ask.answering(&["y"]),
            "the target" => again.base = Some("staging".into()),
            _ => {
                // What `staging` has of the rest isn't in the list of what lands.
                commit_on(&r, "staging", "more-of-theirs.txt");
                by_hand(&a, &["merge", "-q", "--no-edit", "staging"]);
                commit_in(&r, &a, "last.txt");
                again.base = Some("feat/a~2".into());
            }
        }
        let (_, doc) = land(&r, &f, &again);
        assert_eq!(results(&doc), ["landed"], "{how}: {doc}");
        f.ask.0.borrow_mut().terminal = false;
        let (exit, doc) = land(&r, &f, &into("feat/a", "main"));
        assert_eq!(exit, Exit::NotAttempted, "{how}: {doc}");
        let list = doc["plan"]["left_out"][0]["commits"].as_array().unwrap();
        for file in ["theirs.txt", "a.txt"] {
            assert!(list.iter().any(|c| c["subject"] == file), "{how}: {doc}");
        }
        assert!(!on_main(&r).contains("theirs.txt"), "{how}");
    }
}

#[test]
fn an_answer_still_counts_for_its_own_target_after_a_failed_gate() {
    let (r, f) = (gated(), Fakes::default());
    let a = tried_and_helped(&r, &f);
    f.procs
        .0
        .borrow_mut()
        .scripts
        .insert(0, (vec!["run-tests".into()], Rc::new(|_, _| exits(1, ""))));
    f.ask.answering(&["y"]);
    let (_, doc) = land(&r, &f, &into("feat/a", "staging"));
    assert_eq!(results(&doc), ["held"], "{doc}");
    f.procs.0.borrow_mut().scripts.remove(0);
    f.ask.0.borrow_mut().terminal = false;
    commit_in(&r, &a, "fix.txt");
    let (_, doc) = land(&r, &f, &into("feat/a", "staging"));
    assert_eq!(results(&doc), ["landed"], "{doc}");
}

#[test]
fn the_printed_commands_land_where_the_branch_was_sent() {
    for (n, wants) in [(0, "help.txt"), (1, "last.txt")] {
        let (r, f) = (gated(), Fakes::default());
        let a = tried_and_helped(&r, &f);
        commit_in(&r, &a, "last.txt");
        let main = r.tip("main");
        let (exit, doc) = land(&r, &f, &into("feat/a", "staging"));
        assert_eq!(exit, Exit::NotAttempted, "{doc}");
        commit_on(&r, "staging", "since.txt");
        let steps = printed(&doc, "feat/a~1");
        assert_eq!(steps.len(), 2, "{doc}");
        let (_, doc) = land(&r, &f, &steps[n]);
        assert_eq!(results(&doc), ["landed"], "{doc}");
        assert_eq!(r.tip("main"), main, "{doc}");
        let files = r.git(&["ls-tree", "--name-only", "staging"]);
        assert!(files.contains(wants), "{files}");
        assert_eq!(files.contains("help.txt"), n == 0, "{files}");
    }
}

#[test]
fn the_command_after_a_no_lands_where_the_branch_was_sent() {
    let (r, f) = (gated(), Fakes::default());
    let a = tried_and_helped(&r, &f);
    commit_in(&r, &a, "last.txt");
    f.ask.answering(&["n"]);
    let (mut out, cap) = json();
    run(&r.env(&f), &into("feat/a", "staging"), &mut out).unwrap_err();
    let steps = printed(&cap.json(), "feat/a~1");
    assert_eq!(steps[0].into.as_deref(), Some("staging"));
}

#[test]
fn the_last_step_after_a_conflict_on_the_way_to_staging_works_once_that_moved() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "staging"]);
    let p = provision(&r, &f, "feat/p");
    commit_in(&r, &p, "p.txt");
    let a = from(&r, &f, "feat/a", "feat/p").unwrap();
    commit_in(&r, &a, "same.txt");
    commit_on(&r, "staging", "same.txt");
    let (_, doc) = land(&r, &f, &into("feat/a", "staging"));
    assert_eq!(results(&doc), ["held"], "{doc}");
    let next = doc["outcomes"][0]["next"].as_array().unwrap();
    let step = "then: git paw land feat/a --base staging --into staging";
    assert!(next.iter().any(|n| n == step), "{doc}");
    let rebase = ["rebase", "-q", "-X", "theirs", "--onto", "staging"];
    by_hand(&a, &[&rebase[..], &["feat/p"]].concat());
    commit_on(&r, "staging", "since.txt");
    let last = LandArgs {
        into: Some("staging".into()),
        ..base("feat/a", "staging")
    };
    let (exit, doc) = land(&r, &f, &last);
    assert_eq!(exit, Exit::Done, "{doc}");
}

#[test]
fn an_answer_for_a_deleted_branch_is_none_for_the_next_of_its_name() {
    let (r, f) = (gated(), Fakes::default());
    r.branch("feat/k", "theirs.txt", "k\n");
    r.git(&["branch", "staging", "feat/k"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    by_hand(&a, &["merge", "-q", "--no-edit", "feat/k"]);
    f.procs.on(&["run-tests"], |_, _| exits(1, "no"));
    let (_, doc) = land(&r, &f, &base("feat/a", "main"));
    assert_eq!(results(&doc), ["held"], "{doc}");
    f.procs.0.borrow_mut().scripts.clear();
    r.git(&["worktree", "remove", a.to_str().unwrap()]);
    r.git(&["branch", "-D", "feat/a"]);
    r.git(&["branch", "feat/a", "staging"]);
    commit_on(&r, "feat/a", "new.txt");
    let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(exit, Exit::NotAttempted, "{doc}");
    assert!(!on_main(&r).contains("theirs.txt"));
}

#[test]
fn the_start_of_a_deleted_branch_is_none_for_the_next_of_its_name() {
    for how in ["clean", "by hand"] {
        let (r, f) = (gated(), Fakes::default());
        let p = provision(&r, &f, "feat/p");
        commit_in(&r, &p, "p.txt");
        let a = from(&r, &f, "feat/a", "feat/p").unwrap();
        commit_in(&r, &a, "a.txt");
        if how == "clean" {
            land(&r, &f, &args(&["feat/a"]));
            clean(&r, &f);
            let noted = Starts::load(&*r.env(&f).store).unwrap().of;
            assert!(!noted.contains_key("feat/a"));
        } else {
            r.git(&["worktree", "remove", a.to_str().unwrap()]);
            r.git(&["branch", "-D", "feat/a"]);
        }
        assert!(!exists(&r, "feat/a"));
        r.git(&["branch", "feat/a", "main"]);
        commit_on(&r, "feat/a", "new.txt");
        r.git(&["checkout", "-q", "feat/a"]);
        r.git(&["merge", "-q", "--no-edit", "feat/p"]);
        r.git(&["checkout", "-q", "main"]);
        let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
        assert_eq!(exit, Exit::NotAttempted, "{how}: {doc}");
        let why = doc["plan"]["left_out"][0]["reason"].as_str().unwrap();
        assert!(why.contains("it merged feat/p"), "{how}: {doc}");
    }
}

#[test]
fn a_renamed_branch_keeps_what_was_said_of_it_since_and_under_its_old_name() {
    for back in [false, true] {
        let (r, f) = (gated(), Fakes::default());
        r.branch("helper", "help.txt", "h\n");
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        by_hand(&a, &["cherry-pick", "helper"]);
        by_hand(&a, &["branch", "-m", "feat/a", "feat/b"]);
        f.procs.on(&["run-tests"], |_, _| exits(1, "no"));
        land(&r, &f, &base("feat/b", "main"));
        f.procs.0.borrow_mut().scripts.clear();
        if back {
            by_hand(&a, &["branch", "-m", "feat/b", "feat/c"]);
            by_hand(&a, &["branch", "-m", "feat/c", "feat/b"]);
        }
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        assert_eq!(results(&doc), ["landed"], "{back}: {doc}");
    }
}

#[test]
fn a_note_holds_when_git_let_go_of_the_first_lines_of_the_log() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = from(&r, &f, "feat/b", "feat/a").unwrap();
    commit_in(&r, &b, "b.txt");
    r.git(&["reflog", "delete", "refs/heads/feat/b@{1}"]);
    let (exit, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(exit, Exit::Done, "{doc}");
    assert!(!on_main(&r).contains("a.txt"), "{doc}");
}

#[test]
fn all_that_several_bases_left_out_can_be_brought_back_after_a_clean() {
    for second in ["a part", "all"] {
        let (r, f) = (gated(), Fakes::default());
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "one.txt");
        commit_in(&r, &a, "two.txt");
        let first = r.tip("feat/a");
        land(&r, &f, &base("feat/a", "feat/a~1"));
        commit_in(&r, &a, "three.txt");
        commit_in(&r, &a, "four.txt");
        let then = r.tip("feat/a");
        let part = second == "a part";
        // The second landing with a part left out comes a month later, and the clean
        // a month after that; without one, no time passes.
        let month = if part { 40 * 86_400 } else { 0 };
        f.clock.0.set(f.clock.0.get() + month);
        clean(&r, &f);
        assert!(exists(&r, "feat/a"));
        land(
            &r,
            &f,
            &base("feat/a", if part { "feat/a~1" } else { "main" }),
        );
        f.clock.0.set(f.clock.0.get() + month);
        // Git now deletes each commit that nothing keeps.
        r.git(&["reflog", "expire", "--expire=now", "--all"]);
        r.git(&["gc", "-q", "--prune=now"]);
        let mut gone = vec![&first];
        gone.extend(part.then_some(&then));
        for day in [0, 29] {
            f.clock.0.set(f.clock.0.get() + day * 86_400);
            let (mut out, cap) = text();
            crate::app::clean::run(&r.env(&f), &CleanArgs::default(), &mut out).unwrap();
            let said = cap.stdout();
            assert!(!exists(&r, "feat/a"), "{said}");
            for at in &gone {
                assert_eq!(said.contains(&at[..10]), day == 0, "{second}: {said}");
                r.git(&["cat-file", "-e", at]);
            }
            assert_eq!(said.matches("feat/a.whole").count() > 0, day == 0, "{said}");
            // Each under its own name, so that both commands work.
            assert_eq!(said.contains("feat/a.whole2 "), part && day == 0, "{said}");
            // The next branch with its name has none of them.
            assert!(r.git(&["for-each-ref", "refs/paw/left-out"]).is_empty());
        }
        f.clock.0.set(f.clock.0.get() + 2 * 86_400);
        clean(&r, &f);
        assert!(r.git(&["for-each-ref", "refs/paw"]).is_empty(), "{second}");
    }
}

#[test]
fn a_clean_names_nothing_left_out_when_all_of_it_landed() {
    let (r, f) = (gated(), Fakes::default());
    r.branch("helper", "help.txt", "h\n");
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    by_hand(&a, &["cherry-pick", "helper"]);
    commit_on(&r, "main", "since.txt");
    let (_, doc) = land(&r, &f, &base("feat/a", "main"));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let (_, doc) = clean(&r, &f);
    let back = doc["cleaned"][0]["bring_back"].as_str().unwrap();
    assert!(back.contains("git branch feat/a "), "{doc}");
    assert!(!back.contains("left out"), "{doc}");
}

/// `feat/a`, made from `helper`, whose merge commit holds a file no other commit
/// has.
fn on_a_merge_with_a_file(r: &Repo) {
    r.branch("side", "side.txt", "s\n");
    r.branch("helper", "help.txt", "h\n");
    r.git(&["checkout", "-q", "helper"]);
    r.git(&["merge", "-q", "--no-commit", "side"]);
    r.write("hidden.txt", "in the merge\n");
    r.git(&["add", "hidden.txt"]);
    r.git(&["commit", "-q", "-m", "take side in"]);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["branch", "feat/a", "helper"]);
    commit_on(r, "feat/a", "a.txt");
}

#[test]
fn a_merge_that_holds_a_file_of_its_own_is_named_with_any_question_and_listed() {
    let (r, f) = (gated(), Fakes::default());
    on_a_merge_with_a_file(&r);
    f.ask.answering(&["y"]);
    let (mut out, cap) = text();
    let named = LandArgs {
        json: false,
        ..args(&["feat/a"])
    };
    run(&r.env(&f), &named, &mut out).unwrap();
    let said = cap.stderr();
    let merge = &r.tip("helper")[..10];
    for what in [
        "it was made from helper",
        &format!("the merge commit {merge}, which wasn't made on it, holds changes"),
        &format!("  {merge}  take side in"),
    ] {
        assert!(said.contains(what), "{what}: {said}");
    }
    assert_eq!(f.ask.0.borrow().asked, ["Land all 4 commits of feat/a?"]);
    assert!(on_main(&r).contains("hidden.txt"));
}

#[test]
fn a_branch_with_such_a_merge_lands_with_the_command_that_was_printed() {
    for fails_first in [false, true] {
        let (r, f) = (gated(), Fakes::default());
        on_a_merge_with_a_file(&r);
        let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
        assert_eq!(exit, Exit::NotAttempted, "{doc}");
        let mut all = printed(&doc, "").remove(0);
        if fails_first {
            f.procs.on(&["run-tests"], |_, _| exits(1, "no"));
            let (_, doc) = land(&r, &f, &all);
            assert_eq!(results(&doc), ["held"], "{doc}");
            f.procs.0.borrow_mut().scripts.clear();
            all.base = None;
        }
        let (exit, doc) = land(&r, &f, &all);
        assert_eq!(exit, Exit::Done, "{doc}");
        let lands = subjects(&doc["plan"]["items"][0], "commits");
        assert!(lands.contains(&"take side in".into()), "{doc}");
        assert!(on_main(&r).contains("hidden.txt"));
    }
}

#[test]
fn a_base_goes_by_the_branch_or_the_commit_and_not_by_a_tag_of_that_name() {
    let all = "branch, before it, id, remote copy, only there";
    for how in all.split(", ") {
        let (r, f) = (gated(), Fakes::default());
        r.branch("theirs", "one-of-theirs.txt", "1\n");
        commit_on(&r, "theirs", "theirs.txt");
        r.git(&["branch", "feat/a", "theirs"]);
        commit_on(&r, "feat/a", "a.txt");
        r.git(&["update-ref", "refs/remotes/origin/theirs", "theirs"]);
        let id = r.tip("theirs")[..10].to_string();
        let (tag, at) = match how {
            "branch" => ("theirs", "theirs"),
            "before it" => ("theirs", "theirs~1"),
            "id" => (id.as_str(), id.as_str()),
            "only there" => {
                r.git(&["branch", "-q", "-D", "theirs"]);
                ("theirs", "theirs")
            }
            _ => ("origin/theirs", "origin/theirs"),
        };
        r.git(&["update-ref", &format!("refs/tags/{tag}"), "main"]);
        if how != "only there" && how != "remote copy" {
            r.git(&["update-ref", &format!("refs/remotes/origin/{tag}"), "main"]);
        }
        let (_, doc) = land(&r, &f, &base("feat/a", at));
        // One before a tag on `main` is refused.
        assert_eq!(results(&doc), ["landed"], "{how}: {doc}");
        let files = on_main(&r);
        assert!(!files.contains("one-of-theirs.txt"), "{how}: {files}");
        assert_eq!(files.contains("theirs.txt"), how == "before it", "{files}");
    }
}

#[test]
fn head_as_a_base_is_the_one_where_the_command_runs() {
    let ways = ["HEAD~1", "@~1", "@{1}", "HEAD@{1}", "@{-1}", "ORIG_HEAD"];
    let all = ways.iter().flat_map(|at| [(*at, false), (*at, true)]);
    for (at, elsewhere) in all {
        let (r, f) = (gated(), Fakes::default());
        r.branch("theirs", "theirs.txt", "1\n");
        r.git(&["branch", "feat/a", "theirs"]);
        commit_on(&r, "feat/a", "a.txt");
        // As every clone has it.
        r.git(&["update-ref", "refs/remotes/origin/HEAD", "main"]);
        r.git(&["update-ref", "ORIG_HEAD", "main"]);
        commit_on(&r, "main", "since.txt");
        let mut env = r.env(&f);
        if elsewhere {
            env.cwd = r.tmp.path().join("mine");
            r.git(&["worktree", "add", "-q", env.cwd.to_str().unwrap(), "theirs"]);
        } else {
            r.git(&["checkout", "-q", "theirs"]);
        }
        r.git_in(&env.cwd, &["checkout", "-q", "feat/a"]);
        r.git_in(&env.cwd, &["update-ref", "ORIG_HEAD", "theirs"]);
        let (mut out, cap) = json();
        run(&env, &base("feat/a", at), &mut out).unwrap();
        let files = on_main(&r);
        assert!(!files.contains("theirs.txt"), "{at}: {}", cap.stdout());
        assert!(files.contains("a.txt"), "{at}: {}", cap.stdout());
    }
}

#[test]
fn head_in_lower_case_never_means_the_one_of_the_remote() {
    let (r, f) = (gated(), Fakes::default());
    r.branch("feat/a", "theirs.txt", "1\n");
    commit_on(&r, "feat/a", "a.txt");
    // Where the disk ignores case, this is the remote's `HEAD`.
    r.git(&["update-ref", "refs/remotes/origin/head", "main"]);
    commit_on(&r, "main", "since.txt");
    r.git(&["checkout", "-q", "feat/a"]);
    let (mut out, _cap) = json();
    // Where it doesn't, git knows no `head`, and nothing lands.
    let _ = run(&r.env(&f), &base("feat/a", "head~1"), &mut out);
    assert!(!on_main(&r).contains("theirs.txt"));
}

#[test]
fn head_goes_before_a_branch_of_that_name() {
    for (at, name) in [
        ("HEAD~1", "refs/heads/HEAD"),
        ("@~1", "refs/remotes/origin/@"),
    ] {
        let (r, f) = (gated(), Fakes::default());
        r.branch("feat/a", "theirs.txt", "1\n");
        commit_on(&r, "feat/a", "a.txt");
        commit_on(&r, "main", "since.txt");
        r.git(&["update-ref", name, "main"]);
        r.git(&["checkout", "-q", "feat/a"]);
        let (_, doc) = land(&r, &f, &base("feat/a", at));
        assert_eq!(results(&doc), ["landed"], "{doc}");
        assert!(!on_main(&r).contains("theirs.txt"), "{doc}");
    }
}

#[test]
fn the_command_a_plan_prints_lands_the_same_in_another_folder() {
    let (r, f) = (gated(), Fakes::default());
    r.branch("theirs", "theirs.txt", "1\n");
    r.git(&["branch", "feat/a", "theirs"]);
    commit_on(&r, "feat/a", "a.txt");
    let id = r.tip("theirs")[..10].to_string();
    let mut env = r.env(&f);
    env.cwd = r.tmp.path().join("mine");
    r.git(&["worktree", "add", "-q", env.cwd.to_str().unwrap(), "feat/a"]);
    r.git_in(&env.cwd, &["update-ref", "ORIG_HEAD", "theirs"]);
    for (at, printed) in [
        ("HEAD~1", id.as_str()),
        ("@~1", &id),
        ("@{1}", &id),
        ("ORIG_HEAD", &id),
        ("theirs", "theirs"),
        ("main", "main"),
    ] {
        let (mut out, cap) = json();
        let plan = LandArgs {
            dry_run: true,
            ..base("feat/a", at)
        };
        run(&env, &plan, &mut out).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&cap.stdout()).unwrap();
        let command = format!("git paw land feat/a --base {printed}");
        assert_eq!(doc["plan"]["command"], command, "{at}");
    }
}

#[test]
fn a_tag_can_still_be_a_base() {
    let (r, f) = (gated(), Fakes::default());
    r.branch("theirs", "theirs.txt", "1\n");
    r.git(&["branch", "feat/a", "theirs"]);
    commit_on(&r, "feat/a", "a.txt");
    r.git(&["tag", "start", "theirs"]);
    let (_, doc) = land(&r, &f, &base("feat/a", "start"));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert!(!on_main(&r).contains("theirs.txt"));
}

#[test]
fn a_branch_put_back_in_its_worktree_after_a_failed_gate_lands_alone_unasked() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "staging"]);
    commit_on(&r, "staging", "theirs.txt");
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let was = r.tip("feat/a");
    f.procs.on(&["run-tests"], |_, _| exits(1, "no"));
    let (_, doc) = land(&r, &f, &into("feat/a", "staging"));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert_eq!(r.tip("feat/a"), was, "{doc}");
    f.procs.0.borrow_mut().scripts.clear();
    let (exit, doc) = land(&r, &f, &into("feat/a", "main"));
    assert_eq!(exit, Exit::Done, "{doc}");
    assert!(!on_main(&r).contains("theirs.txt"));
}

#[test]
fn a_parent_that_landed_with_its_child_has_landed_too() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    commit_on(&r, "main", "since.txt");
    let (_, doc) = land(&r, &f, &base("feat/b", "main"));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(results(&doc), ["landed"], "{doc}");
    clean(&r, &f);
    assert!(!exists(&r, "feat/a"));
}

#[test]
fn a_base_sends_only_what_comes_after_it() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "one.txt", "1\n");
    commit_on(&r, "feat/a", "two.txt");
    let start = r.tip("feat/a~1");
    let (_, doc) = land(&r, &f, &base("feat/a", &start));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    let sent = || r.git(&["log", "--format=%s", "origin/main..origin/feat/a"]);
    assert_eq!(sent(), "two.txt", "{doc}");
    commit_on(&r, "feat/a", "three.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(sent(), "three.txt\ntwo.txt", "{doc}");
}

#[test]
fn a_config_on_main_that_git_cant_read_stops_a_landing() {
    let (r, f) = (gated(), Fakes::default());
    r.branch("feat/a", "a.txt", "a\n");
    f.procs.on(&["run-tests"], |_, _| exits(1, "no"));
    let blob = r.git(&["rev-parse", "main:.git-paw/config.toml"]);
    let at = r.dir.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
    std::fs::remove_file(at).unwrap();
    let main = r.tip("main");
    let why = run(&r.env(&f), &args(&["feat/a"]), &mut text().0).unwrap_err();
    let why = why.to_string();
    assert!(why.contains("main:.git-paw/config.toml can't be"), "{why}");
    assert_eq!(r.tip("main"), main);
}

#[test]
fn a_question_also_names_such_a_merge_under_the_branch() {
    let (r, f) = (gated(), Fakes::default());
    on_a_merge_with_a_file(&r);
    let c = from(&r, &f, "feat/c", "helper").unwrap();
    commit_in(&r, &c, "c.txt");
    let (exit, doc) = land(&r, &f, &args(&["feat/c"]));
    assert_eq!(exit, Exit::Done, "{doc}");
    assert!(!on_main(&r).contains("hidden.txt"), "{doc}");
    let d = from(&r, &f, "feat/d", "helper").unwrap();
    commit_in(&r, &d, "d.txt");
    r.branch("more", "more.txt", "m\n");
    by_hand(&d, &["merge", "-q", "--no-edit", "more"]);
    let (exit, doc) = land(&r, &f, &args(&["feat/d"]));
    assert_eq!(exit, Exit::NotAttempted, "{doc}");
    let left = &doc["plan"]["left_out"][0];
    let merge = &r.tip("helper")[..10];
    let why = left["reason"].as_str().unwrap();
    assert!(why.contains(&format!("the merge commit {merge}")), "{doc}");
    assert!(subjects(left, "commits").contains(&"take side in".into()));
}

#[test]
fn the_printed_command_goes_where_the_branch_was_sent_last() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "staging"]);
    r.branch("helper", "help.txt", "h\n");
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    f.procs.on(&["run-tests"], |_, _| exits(1, "no"));
    let (_, doc) = land(&r, &f, &into("feat/a", "staging"));
    assert_eq!(results(&doc), ["held"], "{doc}");
    f.procs.0.borrow_mut().scripts.clear();
    by_hand(&a, &["cherry-pick", "helper"]);
    let staging = r.tip("staging");
    let (exit, doc) = land(&r, &f, &into("feat/a", "main"));
    assert_eq!(exit, Exit::NotAttempted, "{doc}");
    let (_, doc) = land(&r, &f, &printed(&doc, "").remove(0));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert_eq!(r.tip("staging"), staging, "{doc}");
    assert!(on_main(&r).contains("help.txt"), "{doc}");
}

#[test]
fn a_branch_with_only_what_a_base_left_out_has_nothing_to_land() {
    let base_main = "git paw land feat/a --base main";
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    f.procs.on(&["run-tests"], |_, _| exits(1, "no"));
    land(&r, &f, &base("feat/a", "feat/a~1"));
    f.procs.0.borrow_mut().scripts.clear();
    by_hand(&a, &["reset", "-q", "--hard", "HEAD~1"]);
    let was = r.tip("feat/a");
    let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(exit, Exit::NotAttempted, "{doc}");
    let why = doc["plan"]["left_out"][0]["reason"].as_str().unwrap();
    assert!(why.contains(base_main), "{why}");
    clean(&r, &f);
    assert_eq!(r.tip("feat/a"), was);
}

#[test]
fn a_clean_names_what_a_base_left_out_only_once_that_landed() {
    for (then, all) in [("main", true), ("main~1", true), ("", true), ("", false)] {
        let (r, f) = (gated(), Fakes::default());
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "one.txt");
        commit_in(&r, &a, "two.txt");
        f.procs.on(&["run-tests"], |_, _| exits(1, "no"));
        let (_, doc) = land(&r, &f, &base("feat/a", "feat/a~1"));
        assert_eq!(results(&doc), ["held"], "{doc}");
        f.procs.0.borrow_mut().scripts.clear();
        commit_in(&r, &a, "fix.txt");
        if all && then.is_empty() {
            // What it left out went there by itself.
            r.git(&["merge", "-q", "--ff-only", "feat/a~2"]);
        }
        commit_on(&r, "main", "since.txt");
        let was = r.tip("feat/a");
        let again = [base("feat/a", then), args(&["feat/a"])];
        let (_, doc) = land(&r, &f, &again[usize::from(then.is_empty())]);
        assert_eq!(results(&doc), ["landed"], "{doc}");
        assert_eq!(on_main(&r).contains("one.txt"), all, "{doc}");
        let (_, doc) = clean(&r, &f);
        let back = doc["cleaned"][0]["bring_back"].as_str().unwrap();
        let whole = back.matches("feat/a.whole").count();
        assert_eq!(whole, usize::from(!all), "{then}: {doc}");
        assert_eq!(back.contains(&was[..10]), !all, "{then}: {doc}");
    }
}

#[test]
fn a_landing_that_failed_keeps_what_an_earlier_one_left_out() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    let was = r.tip("feat/a");
    land(&r, &f, &base("feat/a", "feat/a~1"));
    commit_in(&r, &a, "three.txt");
    commit_in(&r, &a, "four.txt");
    f.procs.on(&["run-tests"], |_, _| exits(1, "no"));
    let (_, doc) = land(&r, &f, &base("feat/a", "feat/a~1"));
    assert_eq!(results(&doc), ["held"], "{doc}");
    let left = r.git(&[
        "for-each-ref",
        "--format=%(objectname)",
        "refs/paw/left-out",
    ]);
    assert_eq!(left, was);
}

#[test]
fn a_child_that_landed_alone_left_nothing_out_by_a_base() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = from(&r, &f, "feat/b", "feat/a").unwrap();
    commit_in(&r, &b, "b.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert!(!on_main(&r).contains("a.txt"));
    let (_, doc) = clean(&r, &f);
    let back = doc["cleaned"][0]["bring_back"].as_str().unwrap();
    assert!(!back.contains("--base"), "{back}");
}

#[test]
fn a_new_branch_has_nothing_of_a_removed_one_with_its_name() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    let was = r.tip("feat/a");
    land(&r, &f, &base("feat/a", "feat/a~1"));
    super::odd::remove_and_delete(&r, &f, &a).unwrap();
    assert!(!exists(&r, "feat/a"));
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "new.txt");
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = clean(&r, &f);
    let back = doc["cleaned"][0]["bring_back"].as_str().unwrap();
    assert!(!back.contains("--base"), "{back}");
    r.git(&["cat-file", "-e", &was]);
    let kept = r.git(&["for-each-ref", "--format=%(objectname)", "refs/paw/deleted"]);
    assert!(kept.contains(&was), "{kept}");
}

#[test]
fn what_a_base_left_out_of_a_branch_made_by_hand_is_named_and_stays() {
    let (r, f) = (gated(), Fakes::default());
    r.branch("feat/a", "one.txt", "1\n");
    commit_on(&r, "feat/a", "two.txt");
    let was = r.tip("feat/a");
    land(&r, &f, &base("feat/a", "feat/a~1"));
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    land(&r, &f, &args(&["feat/b"]));
    let (_, doc) = clean(&r, &f);
    assert!(!exists(&r, "feat/b"), "{doc}");
    let left = r.git(&[
        "for-each-ref",
        "--format=%(objectname)",
        "refs/paw/left-out",
    ]);
    assert_eq!(left, was);
    let kept = doc["cleaned"][0]["kept"].as_str().unwrap();
    let step = format!("`git branch feat/a.whole {}`", &was[..10]);
    assert!(kept.contains("git branch -D feat/a"), "{doc}");
    assert!(kept.contains(&step), "{doc}");
    let (mut out, cap) = text();
    crate::app::status::run(&r.env(&f), &StatusArgs::default(), &mut out).unwrap();
    assert!(cap.stdout().contains(&step), "{}", cap.stdout());
    // Deleted by hand long after that, it stays as long as one git-paw deletes.
    f.clock.0.set(f.clock.0.get() + 40 * 86_400);
    r.git(&["branch", "-q", "-D", "feat/a"]);
    for (days, there) in [(0, true), (29, true), (2, false)] {
        f.clock.0.set(f.clock.0.get() + days * 86_400);
        clean(&r, &f);
        let kept = r.git(&["for-each-ref", "--format=%(objectname)", "refs/paw"]);
        assert_eq!(kept.contains(&was), there, "{days}: {kept}");
    }
}

#[test]
fn nothing_is_kept_of_a_branch_with_keep_deleted_days_0() {
    let (r, f) = (gated(), Fakes::default());
    r.branch("feat/a", "one.txt", "1\n");
    commit_on(&r, "feat/a", "two.txt");
    land(&r, &f, &base("feat/a", "feat/a~1"));
    assert!(!r.git(&["for-each-ref", "refs/paw"]).is_empty());
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "three.txt");
    commit_in(&r, &b, "four.txt");
    land(&r, &f, &base("feat/b", "feat/b~1"));
    r.config(&format!("{GATED}[land]\nkeep_deleted_days = 0\n"));
    super::odd::remove_and_delete(&r, &f, &b).unwrap();
    assert!(!exists(&r, "feat/b"));
    let refs = r.git(&["for-each-ref", "refs/paw"]);
    assert!(
        refs.contains("feat/a") && !refs.contains("feat/b"),
        "{refs}"
    );
    let (_, doc) = clean(&r, &f);
    assert!(!doc.to_string().contains(".whole"), "{doc}");
    assert!(exists(&r, "feat/a"));
    assert!(r.git(&["for-each-ref", "refs/paw"]).is_empty());
}

#[test]
fn what_a_base_left_out_is_kept_when_the_branch_first_catches_up_with_its_copy() {
    for typed in [true, false] {
        let f = Fakes::default();
        let (r, _reqs) = host_repo(&f);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "one.txt");
        commit_in(&r, &a, "two.txt");
        let one = r.tip("feat/a~1");
        land(&r, &f, &args(&["feat/a"]));
        let mut again = base("feat/a", &one);
        if !typed {
            super::safety::first(&f, "run-tests", || exits(1, ""));
            let (_, doc) = land(&r, &f, &again);
            assert_eq!(results(&doc), ["held"], "{doc}");
            f.procs.0.borrow_mut().scripts.remove(0);
            main_moves(&r, "since.txt");
            again = args(&["feat/a"]);
        }
        // From the person's other computer.
        push_elsewhere(&r, "feat/a", "three.txt");
        again.rewrite_remote = true;
        let (_, doc) = land(&r, &f, &again);
        assert_eq!(results(&doc), ["pushed"], "{doc}");
        let left = r.git(&["for-each-ref", "--contains", &one, "refs/paw/left-out"]);
        assert!(!left.is_empty(), "{typed}: {doc}");
    }
}

#[test]
fn a_clean_names_what_a_base_left_out_of_a_merged_request() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    let was = r.tip("feat/a");
    let (_, doc) = land(&r, &f, &base("feat/a", "feat/a~1"));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = clean(&r, &f);
    assert!(!exists(&r, "feat/a"), "{doc}");
    let back = doc["cleaned"][0]["bring_back"].as_str().unwrap();
    let step = format!("`git branch feat/a.whole {}`", &was[..10]);
    assert!(back.contains(&step), "{doc}");
}

#[test]
fn a_clean_names_what_a_base_left_out_of_a_branch_someone_deleted() {
    for host in [false, true] {
        for named in [false, true] {
            let f = Fakes::default();
            let r = if host { host_repo(&f).0 } else { gated() };
            r.branch("feat/a", "one.txt", "1\n");
            commit_on(&r, "feat/a", "two.txt");
            let was = r.tip("feat/a");
            land(&r, &f, &base("feat/a", "feat/a~1"));
            r.git(&["branch", "-D", "feat/a"]);
            let args = CleanArgs {
                branches: named.then(|| "feat/a".into()).into_iter().collect(),
                ..CleanArgs::default()
            };
            let (mut out, cap) = json();
            crate::app::clean::run(&r.env(&f), &args, &mut out).unwrap();
            let doc: serde_json::Value = serde_json::from_str(&cap.stdout()).unwrap();
            let step = format!("git branch feat/a.whole {}", &was[..10]);
            let says = format!("`{step}` brings back what `--base` left out of it");
            assert_eq!(
                doc["cleaned"][0]["bring_back"], says,
                "{host} {named}: {doc}"
            );
            by_hand(&r.dir, &step.split(' ').skip(1).collect::<Vec<_>>());
            assert_eq!(r.tip("feat/a.whole"), was);
        }
    }
}

#[test]
fn what_a_base_left_out_stays_in_place_until_a_clean_names_it() {
    for child in [false, true] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "one.txt");
        commit_in(&r, &a, "two.txt");
        let was = r.tip("feat/a");
        land(&r, &f, &base("feat/a", "feat/a~1"));
        if child {
            r.git(&["branch", "feat/b", "feat/a"]);
            commit_on(&r, "feat/b", "b.txt");
            land(&r, &f, &args(&["feat/b"]));
        }
        squash_merge(&r, &reqs, "feat/a");
        r.git(&["worktree", "remove", "--force", a.to_str().unwrap()]);
        r.git(&["branch", "-D", "feat/a"]);
        let step = format!("`git branch feat/a.whole {}`", &was[..10]);
        // The first only undoes the setup, or waits for the child to land.
        let named = (0..4).any(|n| {
            let (_, doc) = clean(&r, &f);
            f.clock.0.set(f.clock.0.get() + 40 * 86_400);
            if child && n == 1 {
                land(&r, &f, &args(&["feat/b"]));
                squash_merge(&r, &reqs, "feat/b");
            }
            doc.to_string().contains(&step)
        });
        assert!(named, "{child}");
        by_hand(&r.dir, &["branch", "feat/a.whole", &was[..10]]);
    }
}

#[test]
fn a_clean_that_had_to_stop_names_what_a_base_left_out_the_next_time() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    let was = r.tip("feat/a");
    land(&r, &f, &base("feat/a", "feat/a~1"));
    let env = r.env(&f);
    let notes = env.places.state_dir(&env.home).join("starts.json");
    std::fs::write(&notes, "{").unwrap();
    clean(&r, &f);
    assert!(exists(&r, "feat/a"));
    std::fs::remove_file(&notes).unwrap();
    let (_, doc) = clean(&r, &f);
    let step = format!("`git branch feat/a.whole {}`", &was[..10]);
    assert!(doc["cleaned"].to_string().contains(&step), "{doc}");
}

#[test]
fn a_part_is_not_named_as_left_out_when_the_branch_got_a_commit_before_its_turn() {
    let (r, f) = (gated(), Fakes::default());
    let other = provision(&r, &f, "feat/0");
    commit_in(&r, &other, "other.txt");
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    super::safety::first(&f, "run-tests", || exits(1, ""));
    let (_, doc) = land(&r, &f, &base("feat/a", "feat/a~1"));
    assert_eq!(results(&doc), ["held"], "{doc}");
    f.procs.0.borrow_mut().scripts.remove(0);
    super::safety::first(&f, "run-tests", move || {
        by_hand(&a, &["commit", "-q", "--allow-empty", "-m", "more"]);
        exits(0, "")
    });
    land(&r, &f, &args(&["feat/0", "feat/a"]));
    assert!(r.git(&["for-each-ref", "refs/paw/left-out"]).is_empty());
}

#[test]
fn a_landing_still_says_how_it_went_when_a_kept_name_cannot_be_removed() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "staging"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    let lock = r.dir.join(".git/packed-refs.lock");
    let there = lock.clone();
    super::safety::first(&f, "run-tests", move || {
        std::fs::write(&there, "").unwrap();
        exits(1, "")
    });
    let mut first = into("feat/a", "staging");
    first.base = Some("feat/a~1".into());
    let (_, doc) = land(&r, &f, &first);
    std::fs::remove_file(&lock).unwrap();
    assert_eq!(results(&doc), ["held"], "{doc}");
    f.procs.0.borrow_mut().scripts.remove(0);
    commit_in(&r, &a, "three.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert!(!on_main(&r).contains("three.txt"), "{doc}");
}

#[test]
fn what_a_base_left_out_of_a_branch_checked_out_elsewhere_is_named() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    let was = r.tip("feat/a");
    land(&r, &f, &base("feat/a", "feat/a~1"));
    r.git(&["worktree", "remove", a.to_str().unwrap()]);
    r.git(&["checkout", "-q", "feat/a"]);
    let (_, doc) = clean(&r, &f);
    let kept = doc["cleaned"][0]["kept"].as_str().unwrap();
    let step = format!("`git branch feat/a.whole {}`", &was[..10]);
    assert!(kept.contains("git branch -d feat/a"), "{doc}");
    assert!(kept.contains(&step), "{doc}");
}

#[test]
fn a_damaged_note_keeps_the_branch_that_was_to_be_deleted() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    let env = r.env(&f);
    let notes = env.places.state_dir(&env.home).join("starts.json");
    std::fs::write(notes, "{").unwrap();
    clean(&r, &f);
    assert!(exists(&r, "feat/a"));
}

#[test]
fn a_child_answered_for_staging_lands_unasked_after_its_amended_parent() {
    for amended in [false, true] {
        let (r, f) = (gated(), Fakes::default());
        r.git(&["branch", "staging"]);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        let to = LandArgs {
            into: Some("staging".into()),
            ..base("feat/b", "staging")
        };
        let (_, doc) = land(&r, &f, &to);
        assert_eq!(results(&doc), ["landed"], "{doc}");
        if amended {
            std::fs::write(a.join("a.txt"), "better\n").unwrap();
            by_hand(&a, &["commit", "-q", "-a", "--amend", "-m", "a, better"]);
        }
        commit_on(&r, "main", "since.txt");
        let (exit, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
        assert_eq!(exit, Exit::Done, "{amended}: {doc}");
        assert_eq!(results(&doc), ["landed", "landed"], "{amended}: {doc}");
    }
}

#[test]
fn a_second_merge_with_a_file_after_a_yes_is_named() {
    let (r, f) = (gated(), Fakes::default());
    on_a_merge_with_a_file(&r);
    f.procs.on(&["run-tests"], |_, _| exits(1, "no"));
    let (_, doc) = land(&r, &f, &base("feat/a", "main"));
    assert_eq!(results(&doc), ["held"], "{doc}");
    r.branch("side2", "side2.txt", "s\n");
    r.branch("helper2", "help2.txt", "h\n");
    r.git(&["checkout", "-q", "helper2"]);
    r.git(&["merge", "-q", "--no-commit", "side2"]);
    r.write("hidden2.txt", "in the merge\n");
    r.git(&["add", "hidden2.txt"]);
    r.git(&["commit", "-q", "-m", "take side2 in"]);
    r.git(&["checkout", "-q", "feat/a"]);
    r.git(&["merge", "-q", "--no-edit", "helper2"]);
    r.git(&["checkout", "-q", "main"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    let why = doc["plan"]["left_out"][0]["reason"].as_str().unwrap();
    let merge = &r.tip("helper2")[..10];
    assert!(why.contains(&format!("the merge commit {merge}")), "{why}");
}

#[test]
fn a_part_left_out_twice_gets_one_command() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    let start = r.tip("feat/a~1");
    f.procs.on(&["run-tests"], |_, _| exits(1, "no"));
    land(&r, &f, &base("feat/a", &start));
    f.clock.0.set(f.clock.0.get() + 60);
    commit_in(&r, &a, "fix.txt");
    f.procs.0.borrow_mut().scripts.clear();
    let tip = r.tip("feat/a");
    let (_, doc) = land(&r, &f, &base("feat/a", &start));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let (_, doc) = clean(&r, &f);
    let back = doc["cleaned"][0]["bring_back"].as_str().unwrap();
    assert_eq!(back.matches(".whole").count(), 1, "{back}");
    assert!(back.contains(&tip[..10]), "{back}");
}

#[test]
fn a_name_of_two_types_gets_its_target_in_the_printed_commands() {
    let r = Repo::new();
    r.config(&format!(
        "{GATED}[branches.other]\nname = \"feat/{{name}}\"\nland = \"release\"\n"
    ));
    let f = Fakes::default();
    r.branch("helper", "help.txt", "h\n");
    r.git(&["branch", "feat/a", "helper"]);
    commit_on(&r, "feat/a", "a.txt");
    let (_, doc) = land(&r, &f, &into("feat/a", "main"));
    let steps = printed(&doc, "feat/a~1");
    assert_eq!(steps.len(), 2, "{doc}");
    assert_eq!(steps[0].into.as_deref(), Some("main"), "{doc}");
    let (_, doc) = land(&r, &f, &steps[0]);
    assert_eq!(results(&doc), ["landed"], "{doc}");
}

#[test]
fn a_base_said_for_a_stacked_request_counts_once_its_parent_merged() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "help.txt");
    commit_on(&r, "feat/b", "b.txt");
    super::safety::first(&f, "run-tests", || exits(1, ""));
    let (_, doc) = land(&r, &f, &base("feat/b", "feat/b~1"));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert_eq!(doc["plan"]["items"][0]["target"], "feat/a", "{doc}");
    f.procs.0.borrow_mut().scripts.remove(0);
    squash_merge(&r, &reqs, "feat/a");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
    assert_eq!(own, "b.txt", "{doc}");
}

#[test]
fn all_of_it_after_a_part_that_failed_leaves_nothing_out() {
    for moved in [false, true] {
        let (r, f) = (gated(), Fakes::default());
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "one.txt");
        commit_in(&r, &a, "two.txt");
        f.procs.on(&["run-tests"], |_, _| exits(1, "no"));
        let (_, doc) = land(&r, &f, &base("feat/a", "feat/a~1"));
        assert_eq!(results(&doc), ["held"], "{doc}");
        f.procs.0.borrow_mut().scripts.clear();
        if moved {
            commit_on(&r, "main", "since.txt");
        }
        let (_, doc) = land(&r, &f, &base("feat/a", "main"));
        assert_eq!(results(&doc), ["landed"], "{doc}");
        assert!(on_main(&r).contains("one.txt"));
        let (_, doc) = clean(&r, &f);
        let back = doc["cleaned"][0]["bring_back"].as_str().unwrap();
        assert!(!back.contains("left out"), "{moved}: {back}");
    }
}

#[test]
fn a_child_whose_own_commit_was_reset_away_has_nothing_to_land() {
    for parent_took_it in [false, true] {
        let (r, f) = (gated(), Fakes::default());
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        let b = from(&r, &f, "feat/b", "feat/a").unwrap();
        commit_in(&r, &b, "b.txt");
        commit_on(&r, "main", "since.txt");
        if parent_took_it {
            by_hand(&a, &["merge", "-q", "--ff-only", "feat/b"]);
            let (_, doc) = land(&r, &f, &base("feat/a", "main"));
            assert_eq!(results(&doc), ["landed"], "{doc}");
        }
        by_hand(&b, &["reset", "-q", "--hard", "HEAD~1"]);
        let (exit, doc) = land(&r, &f, &args(&["feat/b"]));
        assert_eq!(exit, Exit::NotAttempted, "{parent_took_it}: {doc}");
        clean(&r, &f);
        assert!(exists(&r, "feat/b"), "{parent_took_it}: {doc}");
    }
}
