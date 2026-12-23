//! What a killed `land` leaves, at each step it can die in, and how the next
//! run puts it back.

use super::*;
use crate::app::records::{BranchRec, Journal, JournalEntry, write};

/// The journal a `land` that died leaves behind.
fn journal(r: &Repo, f: &Fakes, entry: JournalEntry) {
    let env = r.env(f);
    let left = Journal {
        target: "main".into(),
        pid: 7,
        at: 1,
        entries: vec![entry],
    };
    write(&*env.store, &Journal::rel("main"), &left).unwrap();
}

fn restore(r: &Repo, f: &Fakes) {
    let (mut out, _cap) = text();
    crate::app::land::restore_killed(&r.env(f), &mut out).unwrap();
}

#[test]
fn a_rebase_stopped_on_a_conflict_is_aborted() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "same.txt", "x\n");
    let wt = worktree(&r, "feat/x");
    r.write("same.txt", "main\n");
    r.commit_all("moves");
    let f = Fakes::default();
    let (old, onto) = (r.tip("feat/x"), r.tip("main"));
    let env = r.env(&f);
    env.git.rebase(&wt, &onto, None).unwrap();
    assert!(env.git.rebase_in_progress(&wt).unwrap().is_some());
    let entry = JournalEntry {
        branch: "feat/x".into(),
        worktree: wt.display().to_string(),
        old_tip: old.clone(),
        onto: Some(onto),
        phase: "rebasing".into(),
        ..JournalEntry::default()
    };
    journal(&r, &f, entry);
    restore(&r, &f);
    assert!(env.git.rebase_in_progress(&wt).unwrap().is_none());
    assert_eq!(r.git_in(&wt, &["branch", "--show-current"]), "feat/x");
    assert_eq!(r.tip("feat/x"), old);
}

#[test]
fn a_rebase_that_ended_before_it_was_noted_is_undone() {
    let r = behind();
    let wt = worktree(&r, "feat/x");
    let f = Fakes::default();
    let (old, onto) = (r.tip("feat/x"), r.tip("main"));
    r.env(&f).git.rebase(&wt, &onto, None).unwrap();
    assert_ne!(r.tip("feat/x"), old);
    let entry = JournalEntry {
        branch: "feat/x".into(),
        worktree: wt.display().to_string(),
        old_tip: old.clone(),
        onto: Some(onto),
        phase: "rebasing".into(),
        ..JournalEntry::default()
    };
    journal(&r, &f, entry);
    restore(&r, &f);
    assert_eq!(r.tip("feat/x"), old);
}

#[test]
fn a_branch_that_landed_just_before_the_kill_stays_landed() {
    let r = behind();
    let old = r.tip("feat/x");
    r.git(&["checkout", "-q", "feat/x"]);
    r.git(&["rebase", "-q", "main"]);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--ff-only", "feat/x"]);
    let f = Fakes::default();
    let new = r.tip("feat/x");
    let entry = JournalEntry {
        branch: "feat/x".into(),
        worktree: "/nowhere".into(),
        old_tip: old,
        new_tip: Some(new.clone()),
        phase: "rebased".into(),
        ..JournalEntry::default()
    };
    journal(&r, &f, entry);
    let (mut out, _cap) = text();
    let said = crate::app::land::restore_killed(&r.env(&f), &mut out).unwrap();
    assert!(said[0].contains("had landed on main"), "{said:?}");
    assert_eq!(r.tip("feat/x"), new);
}

#[test]
fn a_land_that_died_while_this_one_asked_is_put_back_before_it_starts() {
    let r = behind();
    let old = r.tip("feat/x");
    r.git(&["checkout", "-q", "feat/x"]);
    r.git(&["rebase", "-q", "main"]);
    r.git(&["checkout", "-q", "main"]);
    assert_ne!(r.tip("feat/x"), old, "rebased");
    let f = Fakes::default();
    let entry = JournalEntry {
        branch: "feat/x".into(),
        worktree: "/nowhere".into(),
        old_tip: old.clone(),
        new_tip: Some(r.tip("feat/x")),
        phase: "rebased".into(),
        ..JournalEntry::default()
    };
    journal(&r, &f, entry);
    let env = r.env(&f);
    let (mut out, _cap) = text();
    crate::app::land::attempt::Journaled::new(&env, "main", &mut out).unwrap();
    assert_eq!(r.tip("feat/x"), old);
}

#[test]
fn a_branch_that_was_pushed_before_the_land_died_stays_pushed() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/x", "x.txt", "x\n");
    let old = r.tip("feat/x");
    main_moves(&r, "m.txt");
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["checkout", "-q", "feat/x"]);
    r.git(&["rebase", "-q", "origin/main"]);
    r.git(&["checkout", "-q", "main"]);
    let new = r.tip("feat/x");
    r.git(&["push", "-q", "-u", "origin", "feat/x"]);
    let entry = JournalEntry {
        branch: "feat/x".into(),
        worktree: "/nowhere".into(),
        old_tip: old,
        new_tip: Some(new.clone()),
        phase: "rebased".into(),
        ..JournalEntry::default()
    };
    let store = r.env(&f).store;
    let mut rec = BranchRec::load(&*store, "feat/x").unwrap();
    rec.unsure = Some(new.clone());
    rec.save(&*store).unwrap();
    journal(&r, &f, entry);
    restore(&r, &f);
    assert_eq!(r.tip("feat/x"), new);
    let rec = BranchRec::load(&*r.env(&f).store, "feat/x").unwrap();
    assert!(rec.pushed.contains(&new), "git-paw's own push");
    assert!(rec.unsure.is_none(), "it did arrive");
}

#[test]
fn doctor_fix_puts_a_killed_land_back() {
    let r = behind();
    let before = r.tip("feat/x");
    killed(&r, &Fakes::default());
    assert_ne!(r.tip("feat/x"), before);
    let (mut out, _cap) = json();
    let fix = crate::args::DoctorArgs {
        fix: true,
        ..crate::args::DoctorArgs::default()
    };
    crate::app::doctor::run(&r.env(&Fakes::default()), &fix, &mut out).unwrap();
    assert_eq!(r.tip("feat/x"), before);
}

#[test]
fn a_branch_that_cannot_be_put_back_now_is_tried_again() {
    let r = behind();
    let before = r.tip("feat/x");
    let f = Fakes::default();
    killed(&r, &f);
    let lock = r.dir.join(".git/refs/heads/feat/x.lock");
    std::fs::write(&lock, "").unwrap();
    restore(&r, &f);
    assert_ne!(r.tip("feat/x"), before, "git was busy with it");
    std::fs::remove_file(&lock).unwrap();
    restore(&r, &f);
    assert_eq!(r.tip("feat/x"), before);
}
