//! Host mode over several runs: what `status`, `land` and `clean` make of
//! pushes that were cut off, merges, stacks and requests from others.

use super::safety::{first, hook};
use super::*;
use crate::app::records::BranchRec;
use crate::args::{CleanArgs, ProvisionArgs, StatusArgs, VerifyArgs};
use crate::ports::RunOutput;

pub fn rows(r: &Repo, f: &Fakes) -> serde_json::Value {
    let (mut out, cap) = json();
    let args = StatusArgs {
        json: true,
        ..StatusArgs::default()
    };
    crate::app::status::run(&r.env(f), &args, &mut out).unwrap();
    cap.json()["rows"].clone()
}

pub fn clean(r: &Repo, f: &Fakes) -> (Exit, serde_json::Value) {
    let (mut out, cap) = json();
    let exit = crate::app::clean::run(&r.env(f), &CleanArgs::default(), &mut out).unwrap();
    (exit, cap.json())
}

pub fn provision(r: &Repo, f: &Fakes, branch: &str) -> std::path::PathBuf {
    let (mut out, cap) = text();
    let args = ProvisionArgs {
        target: Some(branch.into()),
        ..ProvisionArgs::default()
    };
    crate::app::provision::run(&r.env(f), &args, &mut out).unwrap();
    cap.stdout().lines().last().unwrap().into()
}

pub fn load(r: &Repo, f: &Fakes, branch: &str) -> BranchRec {
    BranchRec::load(&*r.env(f).store, branch).unwrap()
}

pub fn exists(r: &Repo, branch: &str) -> bool {
    !r.git(&["branch", "--list", branch]).is_empty()
}

pub fn edit(reqs: &Requests, branch: &str, key: &str, value: serde_json::Value) {
    reqs.borrow_mut().get_mut(branch).unwrap()[key] = value;
}

// ---- Which commits a merge took --------------------------------------------

/// `feat/a` with a request on its first commit, then a second commit whose
/// push fails, leaving the remote unreachable for the check after it.
fn a_push_nobody_saw_arrive(f: &Fakes) -> (Repo, Requests) {
    let (r, reqs) = host_repo(f);
    let wt = provision(&r, f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    land(&r, f, &args(&["feat/a"]));
    // A host that never says which commit a request is at.
    let hide = |v: &mut serde_json::Value| v.as_object_mut().unwrap().remove("head");
    hide(reqs.borrow_mut().get_mut("feat/a").unwrap());
    commit_in(&r, &wt, "second.txt");
    let remote = r.tmp.path().join("remote.git");
    let away = r.tmp.path().join("away.git");
    let (from, to) = (remote.display(), away.display());
    hook(&r, "pre-push", &format!("mv '{from}' '{to}'; exit 1"));
    let (_, doc) = land(&r, f, &args(&["feat/a"]));
    assert_ne!(results(&doc), ["pushed"], "{doc}");
    std::fs::rename(&away, &remote).unwrap();
    std::fs::remove_file(r.dir.join(".git/hooks/pre-push")).unwrap();
    (r, reqs)
}

#[test]
fn a_commit_whose_push_was_cut_off_is_not_taken_for_merged() {
    let f = Fakes::default();
    let (r, reqs) = a_push_nobody_saw_arrive(&f);
    let tip = r.tip("feat/a");
    let mut rec = load(&r, &f, "feat/a");
    assert_eq!(rec.unsure.as_ref(), Some(&tip));
    rec.request.as_mut().unwrap().head = None;
    rec.save(&*r.env(&f).store).unwrap();
    // The host merges the first commit and deletes the branch.
    squash_merge(&r, &reqs, "feat/a");
    r.git(&["push", "-q", "origin", "--delete", "feat/a"]);
    let (_, doc) = clean(&r, &f);
    assert!(exists(&r, "feat/a"), "its second commit: {doc}");
    assert_eq!(r.tip("feat/a"), tip);
}

#[test]
fn a_push_that_did_arrive_is_sure_once_the_remote_shows_it() {
    let f = Fakes::default();
    let (r, _reqs) = a_push_nobody_saw_arrive(&f);
    r.git(&["push", "-q", "origin", "feat/a"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert!(load(&r, &f, "feat/a").unsure.is_none(), "{doc}");
}

#[test]
fn a_push_that_never_arrived_goes_again_and_is_no_commit_taken_out() {
    let f = Fakes::default();
    let (r, _reqs) = a_push_nobody_saw_arrive(&f);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["pushed"], "{doc}");
}

#[test]
fn a_merge_that_cannot_be_matched_to_a_commit_deletes_nothing() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    // Someone else pushed other commits under this name, and merged them.
    let theirs = serde_json::json!({
        "state": "merged", "id": "9", "head": "0123456789012345678901234567890123456789",
        "target": "main", "url": "https://host/9",
    });
    reqs.borrow_mut().insert("feat/a".into(), theirs);
    let env = r.env(&f);
    let mut rec = load(&r, &f, "feat/a");
    rec.request = Some(crate::app::records::ReqRec {
        id: Some("9".into()),
        ..crate::app::records::ReqRec::default()
    });
    rec.save(&*env.store).unwrap();
    let (_, doc) = clean(&r, &f);
    assert!(wt.exists() && exists(&r, "feat/a"), "{doc}");
    let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert_ne!(results(&doc), ["landed"], "{doc}");
}

#[test]
fn commits_made_after_the_merge_keep_the_worktree_and_the_branch() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    commit_in(&r, &wt, "after.txt");
    let (_, doc) = clean(&r, &f);
    assert!(wt.exists() && exists(&r, "feat/a"), "{doc}");
    // Once `land` has recorded the merge, the new commit still keeps it.
    land(&r, &f, &every_branch());
    let (_, doc) = clean(&r, &f);
    assert!(wt.exists(), "{doc}");
}

#[test]
fn a_merge_the_records_do_not_have_yet_is_shown_as_one_to_record() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    let row = &rows(&r, &f)[0];
    assert_eq!(row["to_record"], true, "{row}");
    assert_eq!(row["landed"], false, "{row}");
}

// ---- Cleaning a stack --------------------------------------------------------

/// From the bottom up, named so that they sort the other way round, then the
/// same way: the order must come from the stack, not the names.
const STACK: [&str; 3] = ["feat/z", "feat/m", "feat/a"];
const UP: [&str; 3] = ["feat/1", "feat/2", "feat/3"];

/// Three branches on each other, with a request each.
fn three_high(f: &Fakes, more: &str, stack: [&str; 3]) -> (Repo, Requests) {
    let (r, reqs) = host_repo(f);
    if !more.is_empty() {
        let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
        r.config(&config.replace("[land]\n", &format!("[land]\n{more}")));
        r.git(&["push", "-q", "origin", "main"]);
    }
    let mut on = "main";
    for b in stack {
        let wt = provision(&r, f, b);
        r.git_in(&wt, &["merge", "-q", "--ff-only", on]);
        commit_in(&r, &wt, b.trim_start_matches("feat/"));
        on = b;
    }
    let (_, doc) = land(&r, f, &args(&stack));
    assert_eq!(results(&doc), ["requested"; 3], "{doc}");
    (r, reqs)
}

/// Merges the bottom of the stack, records it and cleans it away.
fn next_one_lands(r: &Repo, f: &Fakes, reqs: &Requests, branch: &str) {
    squash_merge(r, reqs, branch);
    let (exit, doc) = land(r, f, &every_branch());
    assert_eq!(exit, Exit::Done, "{branch}: {doc}");
    let (_, doc) = clean(r, f);
    assert!(!exists(r, branch), "{branch}: {doc}");
}

#[test]
fn a_stack_of_three_lands_one_at_a_time_with_a_clean_after_each() {
    for (more, stack) in [("", UP), ("delete_remote = false\n", STACK)] {
        let f = Fakes::default();
        let (r, reqs) = three_high(&f, more, stack);
        let [low, middle, top] = stack;
        next_one_lands(&r, &f, &reqs, low);
        assert_eq!(reqs.borrow()[middle]["target"], "main");
        assert_eq!(reqs.borrow()[top]["target"], middle);
        next_one_lands(&r, &f, &reqs, middle);
        let of = format!("origin/main..origin/{top}");
        assert_eq!(r.git(&["log", "--format=%s", &of]), &top[5..], "{more}");
        next_one_lands(&r, &f, &reqs, top);
        let left = BranchRec::all(&*r.env(&f).store).unwrap();
        assert!(left.is_empty(), "{more}: {left:?}");
        assert_eq!(remote_tip(&r, low).is_empty(), more.is_empty());
    }
}

#[test]
fn a_whole_stack_that_landed_is_cleaned_in_one_run() {
    for stack in [STACK, UP] {
        let f = Fakes::default();
        let (r, reqs) = three_high(&f, "", stack);
        for b in stack {
            squash_merge(&r, &reqs, b);
            land(&r, &f, &every_branch());
        }
        let (exit, doc) = clean(&r, &f);
        assert_eq!(exit, Exit::Done, "{doc}");
        for b in stack {
            assert!(!exists(&r, b) && remote_tip(&r, b).is_empty(), "{b}: {doc}");
        }
        let left = BranchRec::all(&*r.env(&f).store).unwrap();
        assert!(left.is_empty(), "{left:?}");
    }
}

#[test]
fn a_branch_whose_parents_merged_into_each_other_still_goes_to_main() {
    for stack in [STACK, UP] {
        let [low, middle, top] = stack;
        let f = Fakes::default();
        let (r, reqs) = three_high(&f, "", stack);
        // On the host the middle one merges into the bottom one, and that one
        // into main.
        let other = elsewhere(&r);
        let git = |args: &[&str]| r.git_in(&other, args);
        git(&["checkout", "-q", "-B", low, &format!("origin/{low}")]);
        git(&["merge", "-q", "--squash", &format!("origin/{middle}")]);
        git(&["commit", "-q", "-m", "squashed"]);
        git(&["push", "-q", "origin", low]);
        edit(&reqs, middle, "state", "merged".into());
        squash_merge(&r, &reqs, low);
        // The top one's gate fails that day, and the others are cleaned away.
        first(&f, "run-tests", || exits(1, ""));
        land(&r, &f, &every_branch());
        f.procs.0.borrow_mut().scripts.remove(0);
        clean(&r, &f);
        let (exit, doc) = land(&r, &f, &args(&[top]));
        assert_eq!(exit, Exit::Done, "{doc}");
        assert_eq!(reqs.borrow()[top]["target"], "main", "{doc}");
        let of = format!("origin/main..origin/{top}");
        assert_eq!(r.git(&["log", "--format=%s", &of]), &top[5..]);
    }
}

#[test]
fn a_remote_copy_that_could_not_be_deleted_is_tried_again() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &every_branch());
    hook(&r, "pre-push", "exit 1");
    let (exit, doc) = clean(&r, &f);
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert!(!exists(&r, "feat/a") && !remote_tip(&r, "feat/a").is_empty());
    std::fs::remove_file(r.dir.join(".git/hooks/pre-push")).unwrap();
    let (exit, doc) = clean(&r, &f);
    assert_eq!(exit, Exit::Done, "{doc}");
    assert!(remote_tip(&r, "feat/a").is_empty(), "{doc}");
    assert!(BranchRec::all(&*r.env(&f).store).unwrap().is_empty());
}

#[test]
fn a_request_that_cannot_be_read_keeps_everything_and_says_so() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    first(&f, "host", || exits(1, "not logged in"));
    let (exit, doc) = clean(&r, &f);
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert!(doc.to_string().contains("not logged in"), "{doc}");
    assert!(wt.exists() && exists(&r, "feat/a"));
}

// ---- Whose request it is -----------------------------------------------------

#[test]
fn a_forks_request_with_the_same_branch_name_is_never_taken_up() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    let fork = serde_json::json!({
        "state": "open", "id": "66", "head": r.tip("feat/a"), "target": "main",
        "author": "them", "fork": true, "url": "https://host/66",
    });
    reqs.borrow_mut().insert("feat/a".into(), fork);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["requested"], "one of its own: {doc}");
    let url = load(&r, &f, "feat/a").request.and_then(|q| q.url);
    assert_ne!(url.as_deref(), Some("https://host/66"));
}

#[test]
fn the_persons_login_is_remembered_once_their_request_is_cleaned_away() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    edit(&reqs, "feat/a", "author", "me".into());
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &every_branch());
    clean(&r, &f);
    let env = r.env(&f);
    assert!(load(&r, &f, "feat/a").request.is_none());
    assert_eq!(crate::app::records::logins(&env).unwrap(), ["me"]);
}

// ---- The host and the remote, when they misbehave ------------------------------

#[test]
fn host_commands_run_with_a_time_limit_and_one_timeout_is_enough() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    r.branch("feat/b", "b.txt", "b\n");
    let limited = Rc::new(RefCell::new(Vec::new()));
    let l = Rc::clone(&limited);
    let hangs = move |_: &[String], o: &crate::ports::RunOpts| {
        l.borrow_mut().push(o.timeout.is_some());
        RunOutput {
            timed_out: true,
            ..exits(1, "")
        }
    };
    f.procs
        .0
        .borrow_mut()
        .scripts
        .insert(0, (vec!["host".into()], Rc::new(hangs)));
    let (exit, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert_eq!(*limited.borrow(), [true], "the second isn't waited for");
    assert!(detail(&doc, 1).contains("no answer in"), "{doc}");
}

#[test]
fn a_remote_that_is_gone_is_said_on_the_board() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    std::fs::remove_dir_all(r.tmp.path().join("remote.git")).unwrap();
    let rows = rows(&r, &f);
    assert!(rows[0]["request_error"].is_string(), "{rows}");
}

#[test]
fn a_branch_under_bisect_does_not_take_the_remote_commits() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    push_elsewhere(&r, "feat/a", "fix.txt");
    let wt = worktree(&r, "feat/a");
    r.git_in(&wt, &["bisect", "start"]);
    r.git_in(&wt, &["checkout", "-q", "--detach"]);
    let before = r.tip("feat/a");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["skipped"], "{doc}");
    assert_eq!(r.tip("feat/a"), before);
}

#[test]
fn a_child_lands_though_its_squashed_parent_held_a_merge_with_changes_of_its_own() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/parent", "p.txt", "p\n");
    main_moves(&r, "moved.txt");
    r.git(&["pull", "-q", "--ff-only", "origin", "main"]);
    r.git(&["checkout", "-q", "feat/parent"]);
    r.git(&["merge", "-q", "--no-commit", "--no-ff", "main"]);
    r.write("p.txt", "in the merge\n");
    r.commit_all("merge main");
    r.git(&["checkout", "-q", "-b", "feat/child"]);
    r.write("c.txt", "c\n");
    r.commit_all("feat/child");
    r.git(&["checkout", "-q", "main"]);
    let (_, doc) = land(&r, &f, &args(&["feat/parent", "feat/child"]));
    assert_eq!(results(&doc), ["requested", "requested"], "{doc}");
    squash_merge(&r, &reqs, "feat/parent");
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["landed", "pushed"], "{doc}");
}

#[test]
fn verify_asks_the_remotes_target_whether_a_check_failed_there_too() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let broken = |_: &[String], o: &crate::ports::RunOpts| {
        let bad = o.cwd.as_ref().unwrap().join("broken").exists();
        exits(i32::from(bad), "")
    };
    f.procs
        .0
        .borrow_mut()
        .scripts
        .insert(0, (vec!["run-tests".into()], Rc::new(broken)));
    r.branch("feat/x", "broken", "x\n");
    main_moves(&r, "broken");
    r.git(&["fetch", "-q", "origin"]);
    let (mut out, cap) = json();
    let args = VerifyArgs {
        branches: vec!["feat/x".into()],
        json: true,
        ..VerifyArgs::default()
    };
    crate::app::verify::run(&r.env(&f), &args, &mut out).unwrap();
    let doc = cap.json();
    assert_eq!(doc["branches"][0]["base_broken"][0], "test", "{doc}");
}

// ---- A parent that went another way than `clean` -------------------------------

#[test]
fn a_child_lands_after_its_landed_parents_worktree_was_removed_by_its_harness() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let parent = provision(&r, &f, "feat/parent");
    commit_in(&r, &parent, "p.txt");
    let child = provision(&r, &f, "feat/child");
    r.git_in(&child, &["merge", "-q", "--ff-only", "feat/parent"]);
    commit_in(&r, &child, "c.txt");
    land(&r, &f, &args(&["feat/parent", "feat/child"]));
    squash_merge(&r, &reqs, "feat/parent");
    let (mut out, _cap) = text();
    let remove = ProvisionArgs {
        remove: Some(parent.display().to_string()),
        delete: true,
        ..ProvisionArgs::default()
    };
    crate::app::provision::run(&r.env(&f), &remove, &mut out).unwrap();
    assert!(!exists(&r, "feat/parent"), "it had landed");
    child_goes_to_main(&r, &f, &reqs);
}

#[test]
fn a_child_lands_after_its_parent_was_merged_and_deleted_by_hand() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    stacked(&r);
    land(&r, &f, &args(&["feat/parent", "feat/child"]));
    squash_merge(&r, &reqs, "feat/parent");
    r.git(&["branch", "-D", "feat/parent"]);
    let board = rows(&r, &f);
    let next = board[0]["next"].as_str().unwrap();
    assert!(next.contains("rebases it and pushes"), "{board}");
    child_goes_to_main(&r, &f, &reqs);
}

/// Lands `feat/child`, whose parent merged, and checks where it went.
fn child_goes_to_main(r: &Repo, f: &Fakes, reqs: &Requests) {
    let (exit, doc) = land(r, f, &args(&["feat/child"]));
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    assert_eq!(reqs.borrow()["feat/child"]["target"], "main");
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/child"]);
    assert_eq!(own.lines().count(), 1, "only its own commit: {own}");
}

#[test]
fn a_landed_parent_goes_once_its_child_was_deleted_by_hand() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    stacked(&r);
    land(&r, &f, &args(&["feat/parent", "feat/child"]));
    squash_merge(&r, &reqs, "feat/parent");
    r.git(&["branch", "-D", "feat/child"]);
    let (_, doc) = clean(&r, &f);
    let left = BranchRec::all(&*r.env(&f).store).unwrap();
    assert_eq!(left.len(), 1, "the note that the parent landed: {doc}");
    assert!(left[0].cleaned && left[0].pushed.is_empty(), "{doc}");
    assert!(remote_tip(&r, "feat/parent").is_empty(), "{doc}");
}

// ---- What the third review round found -----------------------------------------

pub fn clean_named(r: &Repo, f: &Fakes, names: &[&str]) -> (Exit, serde_json::Value) {
    let (mut out, cap) = json();
    let args = CleanArgs {
        branches: names.iter().map(ToString::to_string).collect(),
        ..CleanArgs::default()
    };
    let exit = crate::app::clean::run(&r.env(f), &args, &mut out).unwrap();
    (exit, cap.json())
}

/// A second branch to land on, here and on the remote.
fn with_release(r: &Repo) {
    r.git(&["branch", "release", "main"]);
    r.git(&["push", "-q", "origin", "release"]);
}

#[test]
fn a_branch_updated_on_the_host_then_squashed_and_deleted_there_has_landed() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    commit_on(&r, "feat/a", "review.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    // The host merges main in, a commit this clone never sees, then squashes
    // the request and deletes the branch.
    main_moves(&r, "moved.txt");
    let other = elsewhere(&r);
    let git = |args: &[&str]| r.git_in(&other, args);
    git(&["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    git(&["merge", "-q", "--no-edit", "origin/main"]);
    let head = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "-B", "main", "origin/main"]);
    git(&["merge", "-q", "--squash", "feat/a"]);
    git(&["commit", "-q", "-m", "squashed"]);
    git(&["push", "-q", "origin", "main", ":feat/a"]);
    edit(&reqs, "feat/a", "state", "merged".into());
    edit(&reqs, "feat/a", "head", head.into());
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert_eq!(doc["outcomes"][0]["next"], serde_json::json!([]), "{doc}");
    assert_eq!(f.procs.ran(&["host", "request"]).len(), 1);
}

#[test]
fn a_request_sent_elsewhere_with_into_stays_there() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    with_release(&r);
    r.branch("feat/a", "a.txt", "a\n");
    let into = LandArgs {
        into: Some("release".into()),
        ..args(&["feat/a"])
    };
    land(&r, &f, &into);
    assert_eq!(reqs.borrow()["feat/a"]["target"], "release");
    land(&r, &f, &every_branch());
    assert_eq!(reqs.borrow()["feat/a"]["target"], "release");
    // Only another `--into` moves it, and that is remembered with no push.
    let back = LandArgs {
        into: Some("main".into()),
        ..args(&["feat/a"])
    };
    let (_, doc) = land(&r, &f, &back);
    assert_eq!(results(&doc), ["up_to_date"], "{doc}");
    assert_eq!(reqs.borrow()["feat/a"]["target"], "main");
    assert_eq!(load(&r, &f, "feat/a").target.as_deref(), Some("main"));
}

#[test]
fn a_held_parent_given_up_by_name_is_no_longer_followed() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    stacked(&r);
    land(&r, &f, &args(&["feat/parent", "feat/child"]));
    edit(&reqs, "feat/parent", "state", "closed".into());
    land(&r, &f, &args(&["feat/parent"]));
    let (_, doc) = clean_named(&r, &f, &["feat/parent"]);
    let kept = doc["cleaned"][0]["kept"].as_str().unwrap();
    assert!(kept.contains("stops following it"), "{doc}");
    let rec = load(&r, &f, "feat/parent");
    assert!(rec.request.is_none() && rec.hold.is_none(), "{rec:?}");
    assert!(exists(&r, "feat/parent"));
}

#[test]
fn new_work_under_a_cleaned_parents_name_is_not_called_landed() {
    let f = Fakes::default();
    let (r, reqs) = three_high(&f, "", UP);
    squash_merge(&r, &reqs, UP[0]);
    clean(&r, &f);
    assert!(load(&r, &f, UP[0]).cleaned, "kept for the ones on it");
    // Its children are gone by hand; the name is used again.
    for b in [UP[1], UP[2]] {
        let wt = r.dir.join(".git-paw/worktrees").join(b.replace('/', "-"));
        r.git(&["worktree", "remove", "--force", wt.to_str().unwrap()]);
        r.git(&["branch", "-D", b]);
    }
    clean(&r, &f);
    r.branch(UP[0], "again.txt", "new\n");
    let (_, doc) = clean(&r, &f);
    assert!(!doc.to_string().contains("branch -D"), "{doc}");
}

#[test]
fn what_clean_did_is_always_said() {
    // A record is all that is left of a branch landed and deleted by hand.
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/a", "a.txt", "a\n");
    let f = Fakes::default();
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["branch", "-d", "feat/a"]);
    let (_, doc) = clean(&r, &f);
    assert_eq!(doc["cleaned"][0]["forgotten"], true, "{doc}");
    // Others still need the record: that is said once, then nothing.
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    stacked(&r);
    land(&r, &f, &args(&["feat/parent", "feat/child"]));
    squash_merge(&r, &reqs, "feat/parent");
    land(&r, &f, &args(&["feat/parent"]));
    let other = elsewhere(&r);
    r.git_in(&other, &["push", "-q", "origin", "--delete", "feat/parent"]);
    r.git(&["fetch", "-q", "--prune", "origin"]);
    r.git(&["branch", "-D", "feat/parent"]);
    let (_, doc) = clean(&r, &f);
    let kept = doc["cleaned"][0]["kept"].as_str().unwrap();
    assert!(kept.contains("stacked on it need"), "{doc}");
    let (_, doc) = clean(&r, &f);
    assert_eq!(doc["cleaned"], serde_json::json!([]), "{doc}");
}

#[test]
fn a_hook_that_fails_does_not_keep_clean_from_the_other_branches() {
    let r = Repo::new();
    r.config(&format!(
        "{GATED}[worktree.hooks]\non_remove = [\"undo\", \"{{branch}}\"]\n"
    ));
    let f = Fakes::default();
    f.procs
        .on(&["undo", "feat/a"], |_, _| exits(1, "no database"));
    for (b, file) in [("feat/a", "a.txt"), ("feat/b", "b.txt")] {
        let wt = provision(&r, &f, b);
        commit_in(&r, &wt, file);
        land(&r, &f, &args(&[b]));
    }
    let (exit, doc) = clean(&r, &f);
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    let kept = doc["cleaned"][0]["kept"].as_str().unwrap();
    assert!(kept.contains("cleaning it failed"), "{doc}");
    assert!(exists(&r, "feat/a") && !exists(&r, "feat/b"), "{doc}");
}

#[test]
fn the_plan_says_a_child_is_rebased_when_its_parent_gets_new_commits() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    stacked(&r);
    land(&r, &f, &args(&["feat/parent", "feat/child"]));
    commit_on(&r, "feat/parent", "more.txt");
    let dry = LandArgs {
        dry_run: true,
        ..args(&["feat/parent", "feat/child"])
    };
    let plan = |r: &Repo| {
        let (_, doc) = land(r, &f, &dry);
        let text = &doc["plan"]["items"][1]["host"]["text"];
        text.as_str().unwrap().to_string()
    };
    assert!(plan(&r).contains("rebase onto"), "{}", plan(&r));
    // And so when the new commit is on the parent's remote copy.
    r.git(&["update-ref", "refs/heads/feat/parent", "feat/parent~1"]);
    push_elsewhere(&r, "feat/parent", "fix.txt");
    assert!(plan(&r).contains("rebase onto"), "{}", plan(&r));
}

#[test]
fn a_merge_status_cannot_match_to_a_commit_is_not_one_to_record() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    let theirs = serde_json::json!({
        "state": "merged", "id": "9", "head": "0123456789012345678901234567890123456789",
        "target": "main", "url": "https://host/9",
    });
    reqs.borrow_mut().insert("feat/a".into(), theirs);
    let mut rec = load(&r, &f, "feat/a");
    rec.request = Some(crate::app::records::ReqRec {
        id: Some("9".into()),
        ..crate::app::records::ReqRec::default()
    });
    rec.save(&*r.env(&f).store).unwrap();
    let row = &rows(&r, &f)[0];
    assert_eq!(row["to_record"], false, "{row}");
    let why = row["request_error"].as_str().unwrap();
    assert!(why.contains("never fetched here"), "{row}");
}

// ---- Gaps the third round's broken-on-purpose code slipped through ---------------

#[test]
fn uncommitted_changes_go_only_with_a_yes() {
    let r = Repo::new();
    r.config(GATED);
    let f = Fakes::default();
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    std::fs::write(wt.join("a.txt"), "typed\n").unwrap();
    f.ask.answering(&["n"]);
    let (exit, doc) = clean_named(&r, &f, &["feat/a"]);
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    let text = std::fs::read_to_string(wt.join("a.txt")).unwrap();
    assert_eq!(text, "typed\n");
    f.ask.answering(&["y"]);
    let (exit, doc) = clean_named(&r, &f, &["feat/a"]);
    assert_eq!(exit, Exit::Done, "{doc}");
    assert!(!wt.exists());
}

#[test]
fn every_reason_something_stays_is_given() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "x.txt", "x\n");
    worktree(&r, "feat/x");
    let f = Fakes::default();
    provision(&r, &f, "feat/x");
    let (_, doc) = clean_named(&r, &f, &["feat/x"]);
    let why = doc["cleaned"][0]["kept"].as_str().unwrap();
    assert!(why.contains("another tool made"), "{why}");
    assert!(why.contains("never landed"), "{why}");
}

#[test]
fn a_remote_copy_the_host_deleted_itself_is_no_failure() {
    for recorded in [true, false] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        let wt = provision(&r, &f, "feat/a");
        commit_in(&r, &wt, "a.txt");
        land(&r, &f, &args(&["feat/a"]));
        squash_merge(&r, &reqs, "feat/a");
        if recorded {
            land(&r, &f, &every_branch());
        }
        let other = elsewhere(&r);
        r.git_in(&other, &["push", "-q", "origin", "--delete", "feat/a"]);
        let (exit, doc) = clean(&r, &f);
        assert_eq!(exit, Exit::Done, "{doc}");
        assert!(doc["cleaned"][0]["kept"].is_null(), "{doc}");
        assert!(BranchRec::all(&*r.env(&f).store).unwrap().is_empty());
    }
}

#[test]
fn a_branch_kept_for_its_children_is_not_cleaned_while_a_landing_runs() {
    let f = Fakes::default();
    let (r, reqs) = three_high(&f, "", UP);
    squash_merge(&r, &reqs, UP[0]);
    clean(&r, &f);
    land(&r, &f, &every_branch());
    let env = r.env(&f);
    let name = format!("target-{}", crate::app::records::branch_key("main"));
    let held = env.store.lock(&name, std::time::Duration::ZERO).unwrap();
    let (exit, doc) = clean(&r, &f);
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert!(!remote_tip(&r, UP[0]).is_empty(), "{doc}");
    drop(held);
    clean(&r, &f);
    assert!(remote_tip(&r, UP[0]).is_empty());
}

#[test]
fn a_removed_worktrees_branch_stays_when_its_request_cannot_be_read() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    first(&f, "host", || exits(1, "not logged in"));
    let (mut out, _cap) = text();
    let remove = ProvisionArgs {
        remove: Some(wt.display().to_string()),
        delete: true,
        ..ProvisionArgs::default()
    };
    crate::app::provision::run(&r.env(&f), &remove, &mut out).unwrap();
    assert!(!wt.exists() && exists(&r, "feat/a"));
}

#[test]
fn a_named_branch_of_two_types_makes_the_run_stop_short() {
    let r = Repo::new();
    r.config(&format!(
        "{GATED}[branches.fix]\nname = \"fix/{{name}}\"\n[branches.other]\nname = \"fix/{{name}}\"\nland = \"release\"\n"
    ));
    r.branch("feat/x", "x.txt", "x\n");
    r.branch("fix/y", "y.txt", "y\n");
    let (exit, doc) = land(&r, &Fakes::default(), &args(&["feat/x", "fix/y"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
}

#[test]
fn a_child_of_parents_the_host_merged_one_after_the_other_goes_to_main() {
    let f = Fakes::default();
    let (r, reqs) = three_high(&f, "", UP);
    let [low, middle, top] = UP;
    let other = elsewhere(&r);
    let git = |args: &[&str]| r.git_in(&other, args);
    git(&["checkout", "-q", "-B", "main", "origin/main"]);
    for b in [low, middle] {
        git(&[
            "merge",
            "-q",
            "--no-ff",
            "--no-edit",
            &format!("origin/{b}"),
        ]);
        edit(&reqs, b, "state", "merged".into());
    }
    git(&["push", "-q", "origin", "main"]);
    // The host moved the middle one's request once the bottom one merged.
    edit(&reqs, middle, "target", "main".into());
    for b in [low, middle] {
        let wt = r.dir.join(".git-paw/worktrees").join(b.replace('/', "-"));
        r.git(&["worktree", "remove", "--force", wt.to_str().unwrap()]);
        r.git(&["branch", "-D", b]);
    }
    let (exit, doc) = land(&r, &f, &args(&[top]));
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(reqs.borrow()[top]["target"], "main", "{doc}");
}

#[test]
fn the_board_tells_a_child_from_its_merged_parent_whatever_their_names() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/z", "z.txt", "z\n");
    r.git(&["checkout", "-q", "-b", "feat/a", "feat/z"]);
    r.write("a.txt", "a\n");
    r.commit_all("a");
    r.git(&["checkout", "-q", "main"]);
    land(&r, &f, &args(&["feat/z", "feat/a"]));
    squash_merge(&r, &reqs, "feat/z");
    let board = rows(&r, &f);
    let child = board.as_array().unwrap().iter();
    let child = child.clone().find(|x| x["branch"] == "feat/a").unwrap();
    let next = child["next"].as_str().unwrap();
    assert!(next.contains("rebases it and pushes"), "{board}");
}

#[test]
fn the_board_says_what_to_do_about_commits_only_the_remote_has() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    push_elsewhere(&r, "feat/a", "fix.txt");
    let next = |r: &Repo| rows(r, &f)[0]["next"].as_str().unwrap().to_string();
    let said = next(&r);
    assert!(said.contains("takes the commits on its remote"), "{said}");
    commit_on(&r, "feat/a", "own.txt");
    let said = next(&r);
    assert!(said.contains("pull the 1 commit(s)"), "{said}");
}

#[test]
fn a_request_the_host_lists_late_is_still_the_one_git_paw_opened() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    let late = Rc::new(std::cell::Cell::new(true));
    let (l, q) = (Rc::clone(&late), Rc::clone(&reqs));
    let state = move |argv: &[String], _: &crate::ports::RunOpts| {
        let mut list: Vec<_> = q.borrow().get(&argv[2]).cloned().into_iter().collect();
        list.retain(|_| !l.get());
        exits(0, &serde_json::to_string(&list).unwrap())
    };
    f.procs
        .0
        .borrow_mut()
        .scripts
        .insert(0, (vec!["host".into(), "state".into()], Rc::new(state)));
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    late.set(false);
    edit(&reqs, "feat/a", "author", "me".into());
    land(&r, &f, &args(&["feat/a"]));
    let me = crate::app::records::logins(&r.env(&f)).unwrap();
    assert_eq!(me, ["me"], "so its author is the person");
}

#[test]
fn a_hook_is_told_when_the_worktree_is_a_scratch_one() {
    let r = behind();
    r.config(&format!(
        "{GATED}[worktree.hooks]\non_create = [\"db\", \"{{purpose}}\"]\n"
    ));
    let f = Fakes::default();
    land(&r, &f, &args(&["feat/x"]));
    assert_eq!(f.procs.ran(&["db"])[0][1], "scratch");
}

#[test]
fn files_that_only_have_changes_are_not_called_conflicted() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "x.txt", "x\n");
    let wt = worktree(&r, "feat/x");
    std::fs::write(wt.join("x.txt"), "typed\n").unwrap();
    let (mut out, cap) = text();
    run(&r.env(&Fakes::default()), &args(&["feat/x"]), &mut out).unwrap();
    let said = cap.stdout();
    assert!(said.contains("  files: x.txt"), "{said}");
}

#[test]
fn a_child_waits_while_the_host_cannot_say_whether_its_deleted_parent_merged() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    stacked(&r);
    land(&r, &f, &args(&["feat/parent", "feat/child"]));
    squash_merge(&r, &reqs, "feat/parent");
    r.git(&["branch", "-D", "feat/parent"]);
    // The host moved the child's request to main when the parent merged.
    edit(&reqs, "feat/child", "target", "main".into());
    let down = |_: &[String], _: &crate::ports::RunOpts| exits(1, "HTTP 502");
    let parent = ["host", "state", "feat/parent"].map(String::from);
    let script = (parent.to_vec(), Rc::new(down) as crate::testing::Script);
    f.procs.0.borrow_mut().scripts.insert(0, script);
    let (exit, doc) = land(&r, &f, &args(&["feat/child"]));
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert!(detail(&doc, 0).contains("HTTP 502"), "{doc}");
    assert_eq!(reqs.borrow()["feat/child"]["target"], "main");
    f.procs.0.borrow_mut().scripts.remove(0);
    child_goes_to_main(&r, &f, &reqs);
}

#[test]
fn a_merge_is_matched_by_the_head_last_seen_on_the_host() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    let fix = push_elsewhere(&r, "feat/a", "fix.txt");
    edit(&reqs, "feat/a", "head", fix.into());
    land(&r, &f, &args(&["feat/a"]));
    main_moves(&r, "moved.txt");
    let other = elsewhere(&r);
    let git = |a: &[&str]| r.git_in(&other, a);
    git(&["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    git(&["merge", "-q", "--no-edit", "origin/main"]);
    let head = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "-B", "main", "origin/main"]);
    git(&["merge", "-q", "--squash", "feat/a"]);
    git(&["commit", "-q", "-m", "squashed"]);
    git(&["push", "-q", "origin", "main", ":feat/a"]);
    edit(&reqs, "feat/a", "state", "merged".into());
    edit(&reqs, "feat/a", "head", head.into());
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(doc["outcomes"][0]["next"], serde_json::json!([]), "{doc}");
}

#[test]
fn new_work_under_a_cleaned_name_gets_a_request_of_its_own() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/parent");
    commit_in(&r, &wt, "p.txt");
    let ch = provision(&r, &f, "feat/child");
    r.git_in(&ch, &["merge", "-q", "--ff-only", "feat/parent"]);
    commit_in(&r, &ch, "c.txt");
    land(&r, &f, &args(&["feat/parent", "feat/child"]));
    squash_merge(&r, &reqs, "feat/parent");
    clean(&r, &f);
    assert!(!exists(&r, "feat/parent"));
    r.git(&["pull", "-q", "--ff-only", "origin", "main"]);
    r.branch("feat/parent", "again.txt", "n\n");
    let (_, doc) = land(&r, &f, &args(&["feat/parent"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
}

#[test]
fn a_branch_sent_elsewhere_with_into_is_rebased_onto_what_moved_there() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    with_release(&r);
    r.branch("feat/a", "a.txt", "a\n");
    land(
        &r,
        &f,
        &LandArgs {
            into: Some("release".into()),
            ..args(&["feat/a"])
        },
    );
    let moved = push_elsewhere(&r, "release", "rel.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["merge-base", "--is-ancestor", &moved, "origin/feat/a"]);
}

#[test]
fn a_line_break_in_a_file_name_starts_no_line_in_the_output() {
    let r = Repo::new();
    r.config(GATED);
    let bad = "x\nnext: rm b";
    r.branch("feat/a", bad, "a\n");
    r.branch("feat/b", bad, "b\n");
    let f = Fakes::default();
    let (mut out, cap) = text();
    run(&r.env(&f), &args(&["feat/a", "feat/b"]), &mut out).unwrap();
    let said = cap.stdout();
    assert!(said.contains("x?next: rm b"), "{said}");
    assert!(
        !said.lines().any(|l| l.trim_start().starts_with("next: rm")),
        "{said}"
    );
    let (mut out, cap) = text();
    crate::app::status::run(&r.env(&f), &StatusArgs::default(), &mut out).unwrap();
    let said = cap.stdout();
    assert!(
        !said.lines().any(|l| l.trim_start().starts_with("next: rm")),
        "{said}"
    );
}

#[test]
fn a_signal_ends_clean_instead_of_the_next_branch() {
    let r = Repo::new();
    r.config(&format!(
        "{GATED}[worktree.hooks]\non_remove = [\"undo\"]\n"
    ));
    let f = Fakes::default();
    for (b, file) in [("feat/a", "a.txt"), ("feat/b", "b.txt")] {
        let wt = provision(&r, &f, b);
        commit_in(&r, &wt, file);
        land(&r, &f, &args(&[b]));
    }
    f.procs.on(&["undo"], |_, _| exits(1, ""));
    let n = f.procs.0.borrow().calls.len();
    f.procs.0.borrow_mut().signal_after = Some((n + 1, 2));
    let (mut out, _cap) = json();
    let e = crate::app::clean::run(&r.env(&f), &CleanArgs::default(), &mut out);
    assert!(e.is_err());
    assert_eq!(f.procs.ran(&["undo"]).len(), 1);
}

#[test]
fn giving_up_new_work_keeps_what_landed_under_its_name() {
    let f = Fakes::default();
    let (r, reqs) = three_high(&f, "", UP);
    squash_merge(&r, &reqs, UP[0]);
    clean(&r, &f);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", UP[0], "main"]);
    commit_on(&r, UP[0], "again.txt");
    clean_named(&r, &f, &[UP[0]]);
    assert!(load(&r, &f, UP[0]).landed);
}

#[test]
fn the_board_says_when_a_branch_has_nothing_to_land() {
    let f = Fakes::default();
    let r = Repo::new();
    r.config(GATED);
    provision(&r, &f, "feat/a");
    let b = rows(&r, &f);
    assert_eq!(b[0]["next"], "nothing to land yet", "{b}");
}

#[test]
fn a_merged_parent_cleaned_before_land_saw_it_is_not_sent_again() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    stacked(&r);
    land(&r, &f, &args(&["feat/parent", "feat/child"]));
    squash_merge(&r, &reqs, "feat/parent");
    clean(&r, &f);
    assert!(exists(&r, "feat/parent"));
    let b = rows(&r, &f);
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(f.procs.ran(&["host", "request"]).len(), 2, "{doc}");
    assert_eq!(
        b.as_array()
            .unwrap()
            .iter()
            .find(|x| x["branch"] == "feat/parent")
            .unwrap()["landed"],
        true,
        "{b}"
    );
}

#[test]
fn a_request_known_only_by_its_link_is_the_one_followed() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    let lists = Rc::new(std::cell::Cell::new(false));
    let (l, q) = (Rc::clone(&lists), Rc::clone(&reqs));
    let state = move |argv: &[String], _: &crate::ports::RunOpts| {
        let mut list: Vec<_> = q.borrow().get(&argv[2]).cloned().into_iter().collect();
        if let Some(mut other) = list.first().cloned() {
            other["id"] = "7".into();
            other["url"] = "https://host/7".into();
            other["target"] = "release".into();
            list.insert(0, other);
        }
        list.retain(|_| l.get());
        exits(0, &serde_json::to_string(&list).unwrap())
    };
    f.procs
        .0
        .borrow_mut()
        .scripts
        .insert(0, (vec!["host".into(), "state".into()], Rc::new(state)));
    land(&r, &f, &args(&["feat/a"]));
    lists.set(true);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(
        load(&r, &f, "feat/a").request.unwrap().id.as_deref(),
        Some("1"),
        "{doc}"
    );
}

#[test]
fn a_child_landed_before_its_parent_is_recorded_as_stacked_on_it() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    stacked(&r);
    land(&r, &f, &args(&["feat/child"]));
    let (_, doc) = land(&r, &f, &args(&["feat/parent", "feat/child"]));
    assert_eq!(
        reqs.borrow()["feat/child"]["target"],
        "feat/parent",
        "{doc}"
    );
    assert_eq!(
        load(&r, &f, "feat/child").parent.as_deref(),
        Some("feat/parent")
    );
}

#[test]
fn into_counts_for_one_run_in_local_mode() {
    let f = Fakes::default();
    let r = Repo::new();
    r.config(GATED);
    r.git(&["branch", "release", "main"]);
    r.branch("feat/a", "a.txt", "a\n");
    land(
        &r,
        &f,
        &LandArgs {
            into: Some("release".into()),
            ..args(&["feat/a"])
        },
    );
    commit_on(&r, "feat/a", "more.txt");
    let (_, doc) = land(
        &r,
        &f,
        &LandArgs {
            dry_run: true,
            ..args(&["feat/a"])
        },
    );
    assert_eq!(doc["plan"]["items"][0]["target"], "main", "{doc}");
}

#[test]
fn a_fix_pushed_after_the_host_merged_and_deleted_the_branch_is_not_lost() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    let fix = commit_in(&r, &wt, "fix.txt");
    // While the gate runs, the host updates the branch, squashes and deletes it.
    let r = Rc::new(r);
    let (r2, q) = (Rc::clone(&r), Rc::clone(&reqs));
    let merge = move |_: &[String], _: &crate::ports::RunOpts| {
        if q.borrow()["feat/a"]["state"] == "open" {
            main_moves(&r2, "moved.txt");
            let other = elsewhere(&r2);
            let git = |a: &[&str]| r2.git_in(&other, a);
            git(&["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
            git(&["merge", "-q", "--no-edit", "origin/main"]);
            let head = git(&["rev-parse", "HEAD"]);
            git(&["checkout", "-q", "-B", "main", "origin/main"]);
            git(&["merge", "-q", "--squash", "feat/a"]);
            git(&["commit", "-q", "-m", "squashed"]);
            git(&["push", "-q", "origin", "main", ":feat/a"]);
            edit(&q, "feat/a", "state", "merged".into());
            edit(&q, "feat/a", "head", head.into());
        }
        exits(0, "")
    };
    let script = (
        vec!["run-tests".to_string()],
        Rc::new(merge) as crate::testing::Script,
    );
    f.procs.0.borrow_mut().scripts.insert(0, script);
    let (exit, doc) = land(&r, &f, &every_branch());
    assert_eq!(reqs.borrow()["feat/a"]["state"], "merged", "the gate ran");
    assert_eq!(exit, Exit::StoppedShort, "the push is refused: {doc}");
    land(&r, &f, &every_branch());
    let (_, doc) = clean(&r, &f);
    assert!(exists(&r, "feat/a") && r.tip("feat/a") == fix, "{doc}");
}

#[test]
fn a_request_whose_branch_was_deleted_goes_where_its_type_lands() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    with_release(&r);
    r.branch("feat/a", "a.txt", "a\n");
    let into = LandArgs {
        into: Some("release".into()),
        ..args(&["feat/a"])
    };
    land(&r, &f, &into);
    r.git(&["push", "-q", "origin", "--delete", "release"]);
    edit(&reqs, "feat/a", "target", "main".into());
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["up_to_date"], "{doc}");
    squash_merge(&r, &reqs, "feat/a");
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["landed"], "{doc}");
}

#[test]
fn the_plan_sees_a_file_added_to_a_folder_another_branch_renamed() {
    let r = Repo::new();
    r.config(GATED);
    r.write("lib/one.txt", "one\n");
    r.write("lib/two.txt", "two\n");
    r.commit_all("lib");
    r.git(&["checkout", "-q", "-b", "feat/rename"]);
    r.git(&["mv", "lib", "core"]);
    r.commit_all("rename");
    r.git(&["checkout", "-q", "main"]);
    r.branch("feat/add", "lib/three.txt", "three\n");
    let dry = LandArgs {
        dry_run: true,
        ..args(&["feat/rename", "feat/add"])
    };
    let (_, doc) = land(&r, &Fakes::default(), &dry);
    let seen = &doc["plan"]["items"][1]["forecast"]["collides_with"];
    assert_eq!(seen[0], "feat/rename", "{doc}");
    // An added file is no renamed folder: such pairs would each be asked about.
    let git = r.env(&Fakes::default()).git;
    assert!(git.deleted_paths("main", "feat/add").unwrap().is_empty());
    assert_eq!(git.deleted_paths("main", "feat/rename").unwrap().len(), 2);
}
