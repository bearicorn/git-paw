//! What an earlier run, or someone in between, leaves for the next one:
//! parents that landed before, merges on the host at a bad moment, and work
//! done by hand after a landing stopped.

use super::host::{clean, clean_named, edit, exists, load, provision, rows};
use super::safety::first;
use super::*;
use crate::app::records::{BranchRec, GivenUp, Journal, JournalEntry, Landed, write};
use crate::args::ProvisionArgs;

fn gated() -> Repo {
    let r = Repo::new();
    r.config(GATED);
    r
}

/// Writes a file in a worktree and commits it.
fn put(r: &Repo, wt: &std::path::Path, file: &str, text: &str) {
    std::fs::write(wt.join(file), text).unwrap();
    r.git_in(wt, &["add", file]);
    r.git_in(wt, &["commit", "-q", "-m", file]);
}

/// `feat/a` with a request, and `feat/b` on top of it with one into it.
fn two_high(f: &Fakes) -> (Repo, Requests, [std::path::PathBuf; 2]) {
    let (r, reqs) = host_repo(f);
    let a = provision(&r, f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = provision(&r, f, "feat/b");
    r.git_in(&b, &["merge", "-q", "--ff-only", "feat/a"]);
    commit_in(&r, &b, "b.txt");
    let (_, doc) = land(&r, f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["requested"; 2], "{doc}");
    (r, reqs, [a, b])
}

/// The host merges one branch into another; `how` is the merge's own flag.
fn merge_there(r: &Repo, from: &str, into: &str, how: &str) {
    merge_unseen(r, from, into, how);
    r.git(&["fetch", "-q", "origin"]);
}

/// [`merge_there`], with nothing of it fetched here.
fn merge_unseen(r: &Repo, from: &str, into: &str, how: &str) {
    let other = elsewhere(r);
    let git = |args: &[&str]| r.git_in(&other, args);
    git(&["checkout", "-q", "-B", into, &format!("origin/{into}")]);
    git(&["merge", "-q", how, &format!("origin/{from}")]);
    if how == "--squash" {
        git(&["commit", "-q", "-m", "squashed"]);
    }
    git(&["push", "-q", "origin", into]);
}

// ---- A parent that landed in an earlier run ---------------------------------

#[test]
fn a_child_landed_days_after_its_parent_leaves_the_parents_commits_out() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "same.txt", "one\n");
    put(&r, &a, "same.txt", "two\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.write("other.txt", "moved\n");
    r.commit_all("moves");
    land(&r, &f, &args(&["feat/a"]));
    r.write("same.txt", "three\n");
    r.commit_all("later");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert_eq!(r.git(&["log", "-1", "--format=%s"]), "b.txt");
    let text = std::fs::read_to_string(r.dir.join("same.txt")).unwrap();
    assert_eq!(text, "three\n");
}

#[test]
fn a_child_brings_its_parents_commits_when_that_landing_was_undone() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.write("other.txt", "moved\n");
    r.commit_all("moves");
    let before = r.tip("main");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["reset", "-q", "--hard", &before]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert!(r.dir.join("a.txt").exists(), "b needs it");
}

#[test]
fn a_branch_stays_landed_when_its_release_branch_is_merged_and_deleted() {
    let r = gated();
    let f = Fakes::default();
    let wt = provision(&r, &f, "feat/x");
    commit_in(&r, &wt, "x.txt");
    r.git(&["branch", "release"]);
    let into = LandArgs {
        into: Some("release".into()),
        ..args(&["feat/x"])
    };
    land(&r, &f, &into);
    r.git(&["branch", "gone", "release"]);
    r.git(&["branch", "-D", "release"]);
    clean(&r, &f);
    assert!(wt.exists(), "main doesn't have it yet");
    r.git(&["merge", "-q", "gone"]);
    assert_eq!(rows(&r, &f)[0]["landed"], true);
    clean(&r, &f);
    assert!(!wt.exists() && !exists(&r, "feat/x"));
}

#[test]
fn a_branch_a_type_starts_from_or_lands_on_is_never_rebased() {
    for goes in ["base = \"release\"\nland = \"main\"", "land = \"release\""] {
        let r = Repo::new();
        let hotfix = format!("[branches.hotfix]\nname = \"fix/{{name}}\"\n{goes}\n");
        r.config(&format!("{GATED}{hotfix}"));
        r.branch("release", "r.txt", "r\n");
        r.write("m.txt", "m\n");
        r.commit_all("moves");
        let before = r.tip("release");
        let (_, doc) = land(&r, &Fakes::default(), &args(&["release"]));
        assert_eq!(results(&doc), ["held"], "{doc}");
        assert_eq!(r.tip("release"), before);
    }
}

#[test]
fn a_landed_commit_is_known_when_the_target_moved_it_down_its_file() {
    let r = Repo::new();
    let lines = |top: &str, at_40: &str| {
        let line = |i: usize| {
            if i == 40 {
                at_40.into()
            } else {
                format!("{i}\n")
            }
        };
        top.to_string() + &(1..=80).map(line).collect::<String>()
    };
    r.write("long.txt", &lines("", "40\n"));
    r.config(GATED);
    let f = Fakes::default();
    let wt = provision(&r, &f, "feat/x");
    put(&r, &wt, "long.txt", &lines("", "forty\n"));
    land(&r, &f, &args(&["feat/x"]));
    r.git(&["reset", "-q", "--hard", "HEAD~1"]);
    r.write("long.txt", &lines("two\nmore\n", "40\n"));
    r.commit_all("others");
    r.git(&["cherry-pick", "feat/x"]);
    clean(&r, &f);
    assert!(!wt.exists() && !exists(&r, "feat/x"));
}

#[test]
fn a_landing_leaves_merges_out_whatever_the_git_config_says() {
    let r = gated();
    r.git(&["config", "rebase.rebaseMerges", "true"]);
    r.branch("feat/a", "a.txt", "a\n");
    r.branch("side", "s.txt", "s\n");
    r.git(&["checkout", "-q", "feat/a"]);
    r.git(&["merge", "-q", "--no-edit", "side"]);
    r.git(&["checkout", "-q", "main"]);
    r.write("m.txt", "m\n");
    r.commit_all("moves");
    let (_, doc) = land(&r, &Fakes::default(), &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert_eq!(r.git(&["rev-list", "--merges", "main"]), "");
    assert!(r.dir.join("s.txt").exists() && r.dir.join("a.txt").exists());
}

#[test]
fn the_way_out_of_an_uncommitted_config_fits_what_is_there() {
    let r = Repo::new();
    r.write(".git-paw/config.toml", GATED);
    r.branch("feat/x", "x.txt", "x\n");
    r.git(&["rm", "-q", "--cached", "-r", "--ignore-unmatch", ".git-paw"]);
    let f = Fakes::default();
    for (local, way) in [(false, "init --local"), (true, "move it out of")] {
        r.write(".git-paw/config.toml", GATED);
        let env = r.env(&f);
        if local {
            let file = env.places.local_file(&r.dir);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, GATED).unwrap();
        }
        let (mut out, _cap) = text();
        let err = run(&r.env(&f), &args(&["feat/x"]), &mut out).unwrap_err();
        assert!(err.to_string().contains(way), "{err}");
    }
}

// ---- The same change ---------------------------------------------------------

#[test]
fn a_change_made_twice_counts_twice() {
    let r = gated();
    let text = |one: &str, two: &str| {
        format!("a\na\na\non = {one}\nb\nb\nb\nc\nc\nc\na\na\na\non = {two}\nb\nb\nb\n")
    };
    r.write("f", &text("no", "no"));
    r.commit_all("base");
    r.git(&["checkout", "-q", "-b", "feat/x"]);
    r.write("f", &text("yes", "no"));
    r.commit_all("first");
    r.write("f", &text("yes", "yes"));
    r.commit_all("second");
    r.git(&["checkout", "-q", "main"]);
    r.write("m.txt", "m\n");
    r.commit_all("moves");
    r.git(&["cherry-pick", "feat/x~1"]);
    let git = r.env(&Fakes::default()).git;
    assert_eq!(git.lacking("main", "feat/x", None).unwrap(), 1);
}

#[test]
fn text_with_null_bytes_is_compared_to_its_end() {
    let r = gated();
    let wide = |t: &str| -> Vec<u8> { t.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let file = r.dir.join("w.txt");
    r.write(".gitattributes", "w.txt diff\n");
    std::fs::write(&file, wide("old\n")).unwrap();
    r.commit_all("base");
    for (b, t) in [("one", "new\n"), ("two", "nEW\n")] {
        r.git(&["checkout", "-q", "-b", b, "main"]);
        std::fs::write(&file, wide(t)).unwrap();
        r.commit_all("same");
    }
    let git = r.env(&Fakes::default()).git;
    assert_eq!(git.lacking("one", "two", None).unwrap(), 1);
}

#[test]
fn a_reviewers_amended_image_is_never_pushed_over() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/a");
    let image = |at: &std::path::Path, last: u8, more: &[&str]| {
        std::fs::write(at.join("i.png"), [0, 1, 2, last]).unwrap();
        r.git_in(at, &["add", "i.png"]);
        r.git_in(at, &[&["commit", "-q", "-m", "i"], more].concat());
    };
    image(&wt, 3, &[]);
    land(&r, &f, &args(&["feat/a"]));
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "feat/a"]);
    image(&other, 9, &["--amend"]);
    r.git_in(&other, &["push", "-q", "--force", "origin", "feat/a"]);
    let theirs = remote_tip(&r, "feat/a");
    main_moves(&r, "m.txt");
    let forced = LandArgs {
        rewrite_remote: true,
        ..args(&["feat/a"])
    };
    let (_, doc) = land(&r, &f, &forced);
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert_eq!(remote_tip(&r, "feat/a"), theirs);
}

#[test]
fn work_inside_a_merge_made_after_the_push_is_not_cleaned_away() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    main_moves(&r, "m.txt");
    r.git(&["fetch", "-q", "origin"]);
    let merge = ["merge", "-q", "--no-commit", "--no-ff", "origin/main"];
    r.git_in(&wt, &merge);
    commit_in(&r, &wt, "mine.txt");
    squash_merge(&r, &reqs, "feat/a");
    let (_, doc) = clean(&r, &f);
    assert!(wt.exists() && exists(&r, "feat/a"), "{doc}");
}

// ---- Merges on the host ------------------------------------------------------

#[test]
fn a_child_merged_into_a_parent_that_had_landed_gets_a_new_request() {
    for cleaned in [true, false] {
        merged_too_late(cleaned);
    }
}

fn merged_too_late(cleaned: bool) {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    let c = provision(&r, &f, "feat/c");
    r.git_in(&c, &["merge", "-q", "--ff-only", "feat/b"]);
    commit_in(&r, &c, "c.txt");
    land(&r, &f, &args(&["feat/c"]));
    squash_merge(&r, &reqs, "feat/a");
    merge_there(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    // `clean`, `status` and the plan know, also before `land` saw anything.
    if cleaned {
        let (_, doc) = clean(&r, &f);
        assert!(b.exists() && exists(&r, "feat/b"), "{doc}");
        assert!(!remote_tip(&r, "feat/b").is_empty(), "{doc}");
    }
    let all = rows(&r, &f);
    let row = all
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["branch"] == "feat/b")
        .unwrap();
    assert_eq!(
        (&row["landed"], &row["to_record"]),
        (&false.into(), &false.into())
    );
    assert!(
        row["next"].to_string().contains("opens its request"),
        "{row}"
    );
    let all = ["feat/a", "feat/b", "feat/c"];
    let (_, doc) = land(&r, &f, &args(&all[usize::from(cleaned)..]));
    let went = ["landed", "requested", "pushed"];
    assert_eq!(results(&doc), went[usize::from(cleaned)..], "{doc}");
    assert!(
        doc.to_string().contains("feat/a, which goes no further"),
        "{doc}"
    );
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
    let own = |b: &str, on: &str| r.git(&["log", "--format=%s", &format!("{on}..origin/{b}")]);
    assert_eq!(own("feat/b", "origin/main"), "b.txt");
    assert_eq!(own("feat/c", "origin/feat/b"), "c.txt");
}

#[test]
fn a_branch_given_up_after_a_push_says_how_to_land_it_later() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    merge_there(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    let (_, doc) = clean_named(&r, &f, &["feat/b"]);
    assert!(exists(&r, "feat/b") && !remote_tip(&r, "feat/b").is_empty());
    let how = "git paw land feat/b --rewrite-remote";
    assert!(doc.to_string().contains(how), "{doc}");
}

#[test]
fn a_child_that_went_along_with_its_parent_has_landed_whatever_came_after() {
    // The parent's branch is still there, or was deleted before a fetch.
    for (deleted, reworded) in [(false, true), (false, false), (true, false)] {
        let f = Fakes::default();
        let (r, reqs, _) = two_high(&f);
        merge_there(&r, "feat/b", "feat/a", "--squash");
        edit(&reqs, "feat/b", "state", "merged".into());
        let other = elsewhere(&r);
        let change = |branch: &str| {
            r.git_in(&other, &["checkout", "-q", branch]);
            std::fs::write(other.join("b.txt"), "reworded\n").unwrap();
            r.git_in(&other, &["commit", "-q", "-am", "reword"]);
            r.git_in(&other, &["push", "-q", "origin", branch]);
        };
        if reworded {
            change("feat/a");
        }
        let head = remote_tip(&r, "feat/a");
        edit(&reqs, "feat/a", "head", head.into());
        squash_merge(&r, &reqs, "feat/a");
        if !reworded {
            change("main");
        }
        if deleted {
            r.git_in(&other, &["push", "-q", "origin", ":feat/a"]);
            r.git(&["update-ref", "-d", "refs/remotes/origin/feat/a"]);
        }
        let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
        assert_eq!(results(&doc), ["landed", "landed"], "{doc}");
        clean(&r, &f);
        assert!(!exists(&r, "feat/b"));
    }
}

#[test]
fn a_request_closed_with_its_parents_branch_is_opened_anew_by_name() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    r.git_in(&elsewhere(&r), &["push", "-q", "origin", ":feat/a"]);
    edit(&reqs, "feat/b", "state", "closed".into());
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["landed", "held"], "{doc}");
    assert!(detail(&doc, 1).contains("git paw land feat/b"), "{doc}");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
    assert_eq!(own, "b.txt");
}

/// A `develop` that was on the remote before git-paw, released into `main`.
fn released(f: &Fakes, typed: bool) -> (Repo, Requests) {
    let (r, reqs) = host_repo(f);
    if typed {
        let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
        let on = "[branches.feature]\nbase = \"develop\"\nland = \"develop\"";
        r.config(&config.replace("[branches.feature]", on));
        r.git(&["push", "-q", "origin", "main"]);
    }
    r.branch("develop", "d.txt", "d\n");
    r.git(&["push", "-q", "origin", "develop"]);
    one_feature(&r, f, &reqs, "feat/first");
    r.git(&["fetch", "-q", "origin", "develop:develop"]);
    land(&r, f, &args(&["develop"]));
    squash_merge(&r, &reqs, "develop");
    let (_, doc) = land(&r, f, &args(&["develop"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    (r, reqs)
}

/// A branch from `develop`, landed on it and cleaned away.
fn one_feature(r: &Repo, f: &Fakes, reqs: &Requests, b: &str) {
    let wt = provision(r, f, b);
    r.git_in(&wt, &["reset", "-q", "--hard", "origin/develop"]);
    commit_in(r, &wt, b.trim_start_matches("feat/"));
    let into = LandArgs {
        into: Some("develop".into()),
        ..args(&[b])
    };
    let (_, doc) = land(r, f, &into);
    assert_eq!(results(&doc), ["requested"], "{doc}");
    merge_there(r, b, "develop", "--squash");
    edit(reqs, b, "state", "merged".into());
    let (_, doc) = land(r, f, &args(&[b]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    clean_named(r, f, &[b]);
    assert!(!exists(r, b));
}

#[test]
fn a_branch_others_land_on_outlives_its_own_landing() {
    for typed in [true, false] {
        let f = Fakes::default();
        let (r, reqs) = released(&f, typed);
        let (_, doc) = clean(&r, &f);
        assert!(!remote_tip(&r, "develop").is_empty(), "{doc}");
        assert!(exists(&r, "develop"));
        let next = rows(&r, &f).to_string();
        assert!(!format!("{doc}{next}").contains("branch -D"), "{next}");
        one_feature(&r, &f, &reqs, "feat/next");
    }
}

#[test]
fn a_merge_that_comes_while_land_runs_is_fetched_before_its_child_is_rebased() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    r.branch("feat/0", "0.txt", "0\n");
    // It is on the host's main already, but not fetched here.
    let other = elsewhere(&r);
    r.git_in(&other, &["merge", "-q", "--squash", "origin/feat/a"]);
    r.git_in(&other, &["commit", "-q", "-m", "squashed"]);
    // It arrives, and the request reads as merged, once the first gate runs.
    let q = Rc::clone(&reqs);
    first(&f, "run-tests", move || {
        if q.borrow()["feat/a"]["state"] == "open" {
            by_hand(&other, &["push", "-q", "origin", "HEAD:main"]);
            q.borrow_mut().get_mut("feat/a").unwrap()["state"] = "merged".into();
        }
        exits(0, "")
    });
    let (_, doc) = land(&r, &f, &args(&["feat/0", "feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["requested", "landed", "pushed"], "{doc}");
    assert_eq!(r.git(&["log", "-1", "--format=%s", "feat/b~1"]), "squashed");
}

#[test]
fn the_hosts_merge_of_a_parent_is_nobodys_commit_once_the_parent_moved() {
    let f = Fakes::default();
    let (r, _reqs, _) = two_high(&f);
    main_moves(&r, "m.txt");
    r.git(&["fetch", "-q", "origin"]);
    // "Update branch" on both requests.
    merge_there(&r, "main", "feat/a", "--no-ff");
    merge_there(&r, "feat/a", "feat/b", "--no-ff");
    for m in ["m1.txt", "m2.txt"] {
        let (_, doc) = land(&r, &f, &args(&["feat/a"]));
        assert_eq!(results(&doc), ["pushed"], "{doc}");
        main_moves(&r, m);
    }
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["pushed"; 2], "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/feat/a..origin/feat/b"]);
    assert_eq!(own, "b.txt");
}

#[test]
fn a_child_sits_on_the_newest_of_its_landed_parents_commits() {
    let f = Fakes::default();
    let (r, reqs, [a, b]) = two_high(&f);
    // The parent gains two commits on one line, and the child follows it.
    put(&r, &a, "same.txt", "one\n");
    put(&r, &a, "same.txt", "two\n");
    let mid = r.tip("feat/a");
    r.git_in(&b, &["rebase", "-q", "feat/a"]);
    let mut rec = load(&r, &f, "feat/b");
    rec.parent_tip = Some(mid);
    rec.save(&*r.env(&f).store).unwrap();
    r.git(&["push", "-q", "origin", "feat/a"]);
    squash_merge(&r, &reqs, "feat/a");
    // As `gh pr merge --delete-branch` leaves it.
    r.git(&["worktree", "remove", "--force", a.to_str().unwrap()]);
    r.git(&["branch", "-D", "feat/a"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
    assert_eq!(own, "b.txt");
}

#[test]
fn a_landed_child_does_not_keep_its_parents_remote_copy() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    squash_merge(&r, &reqs, "feat/a");
    merge_there(&r, "feat/b", "main", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    edit(&reqs, "feat/b", "target", "main".into());
    land(&r, &f, &every_branch());
    clean(&r, &f);
    clean(&r, &f);
    assert_eq!(remote_tip(&r, "feat/a"), "");
    let b = load(&r, &f, "feat/b");
    assert!(b.cleaned && b.gate.is_none(), "its check output can go");
}

#[test]
fn a_remote_copy_still_to_delete_is_what_status_says_comes_next() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &every_branch());
    let remote = r.tmp.path().join("remote.git");
    r.git_in(&remote, &["config", "receive.denyDeletes", "true"]);
    clean(&r, &f);
    assert_eq!(rows(&r, &f)[0]["next"], "git paw clean feat/a");
    r.git_in(&remote, &["config", "receive.denyDeletes", "false"]);
    clean(&r, &f);
    assert!(rows(&r, &f)[0]["next"].to_string().contains("nothing"));
}

// ---- Work done by hand once a landing stopped --------------------------------

/// Runs git the way a person does, in `wt`; it may stop at a conflict.
pub fn by_hand(wt: &std::path::Path, args: &[&str]) {
    let _ = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "core.editor=true"])
        .args(args)
        .current_dir(wt)
        .output()
        .unwrap();
}

/// `feat/x` in a worktree, with a commit that conflicts with one on `side`.
fn conflicting(r: &Repo) -> std::path::PathBuf {
    r.branch("feat/x", "same.txt", "x\n");
    r.branch("side", "same.txt", "main\n");
    worktree(r, "feat/x")
}

/// Rebases onto `main` by hand and resolves the conflict.
fn resolve(wt: &std::path::Path) {
    by_hand(wt, &["rebase", "main"]);
    std::fs::write(wt.join("same.txt"), "both\n").unwrap();
    by_hand(wt, &["add", "same.txt"]);
}

#[test]
fn a_rebase_done_by_hand_while_the_gate_ran_survives_its_failure() {
    let r = gated();
    let wt = conflicting(&r);
    let f = Fakes::default();
    let (dir, at) = (r.dir.clone(), wt.clone());
    f.procs.on(&["run-tests"], move |_, _| {
        by_hand(&dir, &["merge", "-q", "--ff-only", "side"]);
        resolve(&at);
        by_hand(&at, &["rebase", "--continue"]);
        exits(1, "")
    });
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert!(detail(&doc, 0).contains("stays as it is"), "{doc}");
    assert_eq!(r.git(&["show", "feat/x:same.txt"]), "both");
}

#[test]
fn what_someone_did_by_hand_after_a_kill_is_not_put_back() {
    // By hand from the start, or only the end of git-paw's own rebase; and one
    // by hand that isn't resolved yet.
    let cases = [
        ("started", true, "both\n"),
        ("rebasing", true, "both\n"),
        ("rebasing", false, "both\n"),
        ("rebasing", true, "half done\n"),
    ];
    for (phase, whole, want) in cases {
        let r = gated();
        let wt = conflicting(&r);
        r.git(&["merge", "-q", "--ff-only", "side"]);
        let f = Fakes::default();
        let env = r.env(&f);
        let left = Journal {
            target: "main".into(),
            pid: 7,
            at: 1,
            entries: vec![JournalEntry {
                branch: "feat/x".into(),
                worktree: wt.display().to_string(),
                old_tip: r.tip("feat/x"),
                phase: phase.into(),
                ..JournalEntry::default()
            }],
        };
        if want == "half done\n" {
            by_hand(&wt, &["rebase", "main"]);
            std::fs::write(wt.join("same.txt"), want).unwrap();
        } else if whole {
            resolve(&wt);
            by_hand(&wt, &["rebase", "--continue"]);
        } else {
            env.git.rebase(&wt, "main", None).unwrap();
            std::fs::write(wt.join("same.txt"), "both\n").unwrap();
            by_hand(&wt, &["add", "same.txt"]);
        }
        write(&*env.store, &Journal::rel("main"), &left).unwrap();
        let (mut out, _cap) = text();
        let said = crate::app::land::restore_killed(&env, &mut out).unwrap();
        let kept = std::fs::read_to_string(wt.join("same.txt")).unwrap();
        assert_eq!(kept, want, "{phase}: {said:?}");
        if want == "both\n" {
            assert!(said[0].contains("stays as it is"), "{said:?}");
        }
    }
}

#[test]
fn a_rebase_killed_along_with_its_git_is_put_back() {
    let r = gated();
    let wt = conflicting(&r);
    r.git(&["merge", "-q", "--ff-only", "side"]);
    let f = Fakes::default();
    let env = r.env(&f);
    let old = r.tip("feat/x");
    env.git.rebase(&wt, "main", None).unwrap();
    // Killed before the conflict, git leaves no such file and no conflict.
    let state = r.git_in(
        &wt,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "rebase-merge",
        ],
    );
    std::fs::remove_file(std::path::Path::new(&state).join("stopped-sha")).unwrap();
    r.git_in(&wt, &["reset", "-q", "--hard"]);
    let left = Journal {
        target: "main".into(),
        entries: vec![JournalEntry {
            branch: "feat/x".into(),
            worktree: wt.display().to_string(),
            old_tip: old.clone(),
            phase: "rebasing".into(),
            ..JournalEntry::default()
        }],
        ..Journal::default()
    };
    write(&*env.store, &Journal::rel("main"), &left).unwrap();
    let (mut out, _cap) = text();
    crate::app::land::restore_killed(&env, &mut out).unwrap();
    assert!(!std::path::Path::new(&state).exists());
    assert_eq!(r.git_in(&wt, &["rev-parse", "HEAD"]), old);
}

// ---- Submodules --------------------------------------------------------------

const FILES: [&str; 2] = ["-c", "protocol.file.allow=always"];

/// `feat/x` in a worktree with `libs/sub` checked out; `more` goes in `.gitmodules`.
fn with_submodule(f: &Fakes, more: &str) -> (Repo, std::path::PathBuf) {
    let r = gated();
    let sub = r.tmp.path().join("sub-origin");
    r.git(&["init", "-q", "-b", "main", sub.to_str().unwrap()]);
    commit_in(&r, &sub, "s.txt");
    let url = format!("file://{}", sub.display());
    let add = ["submodule", "--quiet", "add", &url, "libs/sub"];
    r.git(&[&FILES[..], &add].concat());
    let modules = std::fs::read_to_string(r.dir.join(".gitmodules")).unwrap();
    r.write(".gitmodules", &format!("{modules}{more}"));
    r.commit_all("add sub");
    // The project stays on that commit while the submodule moves on.
    commit_in(&r, &sub, "s2.txt");
    let wt = provision(&r, f, "feat/x");
    let update = ["submodule", "--quiet", "update", "--init"];
    r.git_in(&wt, &[&FILES[..], &update].concat());
    commit_in(&r, &wt, "x.txt");
    (r, wt)
}

#[test]
fn an_edit_in_a_submodule_git_was_told_to_ignore_keeps_the_worktree() {
    let f = Fakes::default();
    let (r, wt) = with_submodule(&f, "\tignore = all\n");
    std::fs::write(wt.join("libs/sub/s.txt"), "edited\n").unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let gone = ProvisionArgs {
        remove: Some(wt.display().to_string()),
        delete: true,
        ..ProvisionArgs::default()
    };
    let (mut out, _cap) = text();
    assert!(crate::app::provision::run(&r.env(&f), &gone, &mut out).is_err());
    let (exit, _) = clean(&r, &f);
    assert_eq!(exit, Exit::StoppedShort);
    assert!(wt.join("libs/sub/s.txt").exists());
}

#[test]
fn a_new_file_in_a_submodule_keeps_the_worktree_when_git_is_told_to_hide_those() {
    let f = Fakes::default();
    let (r, wt) = with_submodule(&f, "");
    let sub = wt.join("libs/sub");
    r.git_in(&sub, &["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(sub.join("new.txt"), "new\n").unwrap();
    land(&r, &f, &args(&["feat/x"]));
    clean(&r, &f);
    assert!(sub.join("new.txt").exists());
}

#[test]
fn a_target_with_an_outdated_submodule_is_told_how_to_update_it() {
    let f = Fakes::default();
    let (r, wt) = with_submodule(&f, "");
    r.git_in(&wt.join("libs/sub"), &["checkout", "-q", "origin/main"]);
    r.git_in(&wt, &["commit", "-q", "-am", "bump"]);
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    r.git(&["checkout", "-q", "-b", "feat/y"]);
    r.git(&["rm", "-q", "--cached", "libs/sub"]);
    r.git(&["commit", "-q", "-m", "drop it"]);
    r.git(&["checkout", "-q", "main"]);
    let (_, doc) = land(&r, &f, &args(&["feat/y"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert!(detail(&doc, 0).contains("git submodule update"), "{doc}");
}

#[test]
fn commits_in_a_submodule_the_branch_dropped_keep_the_worktree() {
    let f = Fakes::default();
    let (r, wt) = with_submodule(&f, "");
    commit_in(&r, &wt.join("libs/sub"), "mine.txt");
    r.git_in(&wt, &["rm", "-q", "-f", "libs/sub"]);
    r.git_in(&wt, &["commit", "-q", "-m", "drop sub"]);
    land(&r, &f, &args(&["feat/x"]));
    let (exit, doc) = clean(&r, &f);
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert!(doc.to_string().contains("on no remote"), "{doc}");
}

#[test]
fn a_stash_or_a_branch_in_a_submodule_keeps_the_worktree() {
    for stash in [true, false] {
        let f = Fakes::default();
        let (r, wt) = with_submodule(&f, "");
        let sub = wt.join("libs/sub");
        if stash {
            std::fs::write(sub.join("s.txt"), "edited\n").unwrap();
            by_hand(&sub, &["stash"]);
            assert!(!r.git_in(&sub, &["stash", "list"]).is_empty());
        } else {
            let at = r.git_in(&sub, &["rev-parse", "HEAD"]);
            r.git_in(&sub, &["switch", "-q", "-c", "wip"]);
            commit_in(&r, &sub, "wip.txt");
            r.git_in(&sub, &["checkout", "-q", "--detach", &at]);
        }
        land(&r, &f, &args(&["feat/x"]));
        let (exit, doc) = clean(&r, &f);
        assert_eq!(exit, Exit::StoppedShort, "{doc}");
        assert!(doc.to_string().contains("on no remote"), "{doc}");
    }
}

#[test]
fn a_shallow_submodule_does_not_keep_the_worktree() {
    let f = Fakes::default();
    let (r, wt) = with_submodule(&f, "\tshallow = true\n");
    let remotes = r.git_in(
        &wt.join("libs/sub"),
        &["branch", "-r", "--contains", "HEAD"],
    );
    assert_eq!(remotes, "", "no remote branch here shows its commit");
    land(&r, &f, &args(&["feat/x"]));
    let (exit, doc) = clean(&r, &f);
    assert_eq!(exit, Exit::Done, "{doc}");
    assert!(!wt.exists());
}

// ---- A name the remote has ---------------------------------------------------

#[test]
fn a_new_branch_never_starts_from_someone_elses_of_that_name() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["push", "-q", "origin", "feat/a"]);
    r.git(&["branch", "-D", "feat/a"]);
    let new = ProvisionArgs {
        name: Some("a".into()),
        kind: Some("feature".into()),
        ..ProvisionArgs::default()
    };
    let (mut out, _cap) = text();
    let err = crate::app::provision::run(&r.env(&f), &new, &mut out).unwrap_err();
    assert_eq!(err.code(), 2);
    assert!(err.to_string().contains("origin/feat/a"), "{err}");
    assert!(!exists(&r, "feat/a"));
    let (mut out, cap) = text();
    let named = ProvisionArgs {
        target: Some("feat/a".into()),
        ..ProvisionArgs::default()
    };
    crate::app::provision::run(&r.env(&f), &named, &mut out).unwrap();
    let said = cap.stderr();
    assert!(said.contains("starts from origin/feat/a"), "{said}");
}

#[test]
fn a_branch_from_a_base_only_the_remote_has_is_the_one_checked_out() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let on = "[branches.feature]\nbase = \"release\"";
    r.config(&config.replace("[branches.feature]", on));
    r.branch("release", "r.txt", "r\n");
    r.git(&["push", "-q", "origin", "main", "release"]);
    r.git(&["branch", "-D", "release"]);
    let wt = provision(&r, &f, "feat/x");
    assert_eq!(r.git_in(&wt, &["branch", "--show-current"]), "feat/x");
    assert_eq!(r.tip("feat/x"), remote_tip(&r, "release"));
    assert!(!exists(&r, "release"));
}

#[test]
fn a_merge_that_cannot_be_fetched_holds_the_branch_and_its_child() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    // The remote goes away while the first gate runs.
    r.branch("feat/0", "0.txt", "0\n");
    let there = r.tmp.path().join("remote.git");
    let away = r.tmp.path().join("away.git");
    let (from, to) = (there.clone(), away.clone());
    first(&f, "run-tests", move || {
        let _ = std::fs::rename(&from, &to);
        exits(0, "")
    });
    let all = args(&["feat/0", "feat/a", "feat/b"]);
    let (_, doc) = land(&r, &f, &all);
    assert_eq!(results(&doc)[1..], ["held"; 2], "{doc}");
    assert!(detail(&doc, 1).contains("couldn't be fetched"), "{doc}");
    // Nothing is lost: the next run goes on from there.
    std::fs::rename(&away, &there).unwrap();
    f.procs.0.borrow_mut().scripts.remove(0);
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["landed", "pushed"], "{doc}");
}

// ---- Whether a merge took the work on ---

/// The host merged `feat/a`, and only then `feat/b` into its old branch.
fn late(f: &Fakes) -> (Repo, Requests) {
    let (r, reqs, _) = two_high(f);
    squash_merge(&r, &reqs, "feat/a");
    merge_there(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    (r, reqs)
}

/// The host deletes a branch, as many do once its request merged.
fn delete_there(r: &Repo, branch: &str) {
    let gone = format!(":{branch}");
    r.git_in(&elsewhere(r), &["push", "-q", "origin", &gone]);
}

/// Runs `clean` and checks that `branch` is still here and on the remote.
fn stays(r: &Repo, f: &Fakes, branch: &str) {
    let (_, doc) = clean(r, f);
    assert!(exists(r, branch), "{doc}");
    assert!(!remote_tip(r, branch).is_empty(), "{doc}");
}

#[test]
fn a_child_named_alone_is_not_landed_when_its_parent_merged_before_it() {
    let f = Fakes::default();
    let (r, reqs) = late(&f);
    // Nothing recorded yet that feat/a merged.
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
    stays(&r, &f, "feat/b");
}

#[test]
fn a_child_waits_while_the_host_cannot_say_whether_its_parent_merged() {
    let f = Fakes::default();
    let (r, _reqs) = late(&f);
    let entry: (Vec<String>, crate::testing::Script) = (
        ["host", "state", "feat/a"].map(String::from).to_vec(),
        Rc::new(|_, _| exits(1, "")),
    );
    f.procs.0.borrow_mut().scripts.insert(0, entry);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert!(detail(&doc, 0).contains("feat/a"), "{doc}");
    stays(&r, &f, "feat/b");
}

#[test]
fn a_child_whose_request_was_never_retargeted_is_not_landed_by_the_old_branch() {
    for cleaned in [false, true] {
        let f = Fakes::default();
        let (r, reqs, _) = two_high(&f);
        let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
        let kept: Vec<&str> = config.lines().filter(|l| !l.contains("retarget")).collect();
        r.config(&kept.join("\n"));
        r.git(&["push", "-q", "origin", "main"]);
        squash_merge(&r, &reqs, "feat/a");
        let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
        assert_eq!(results(&doc), ["landed", "pushed"], "{doc}");
        assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a");
        if cleaned {
            // Its remote copy goes too, and someone brings it back.
            let old = remote_tip(&r, "feat/a");
            clean(&r, &f);
            assert!(!exists(&r, "feat/a"));
            let back = format!("{old}:refs/heads/feat/a");
            if remote_tip(&r, "feat/a").is_empty() {
                r.git_in(&elsewhere(&r), &["push", "-q", "origin", &back]);
            }
        }
        merge_there(&r, "feat/b", "feat/a", "--squash");
        edit(&reqs, "feat/b", "state", "merged".into());
        stays(&r, &f, "feat/b");
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        assert_eq!(results(&doc), ["requested"], "{doc}");
        assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
        stays(&r, &f, "feat/b");
    }
}

#[test]
fn a_reviewers_commit_in_a_late_merge_holds_the_branch_until_it_is_here() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    let head = push_elsewhere(&r, "feat/b", "review.txt");
    squash_merge(&r, &reqs, "feat/a");
    merge_there(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    edit(&reqs, "feat/b", "head", head.into());
    delete_there(&r, "feat/b");
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["landed", "held"], "{doc}");
    assert!(
        detail(&doc, 1).contains("commits this clone lacks"),
        "{doc}"
    );
    // What the hold says works.
    r.git_in(&b, &["cherry-pick", "origin/feat/a"]);
    clean_named(&r, &f, &["feat/b"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
    assert!(files.contains("review.txt"), "{files}");
}

#[test]
fn a_grandchild_waits_for_a_parent_that_merged_too_late() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    let c = provision(&r, &f, "feat/c");
    r.git_in(&c, &["merge", "-q", "--ff-only", "feat/b"]);
    commit_in(&r, &c, "c.txt");
    land(&r, &f, &args(&["feat/b", "feat/c"]));
    assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/b");
    // c into b in time, a into main, and b into a too late.
    merge_there(&r, "feat/c", "feat/b", "--squash");
    edit(&reqs, "feat/c", "state", "merged".into());
    let head = remote_tip(&r, "feat/b");
    squash_merge(&r, &reqs, "feat/a");
    merge_there(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    edit(&reqs, "feat/b", "head", head.into());
    delete_there(&r, "feat/b");
    let all = args(&["feat/a", "feat/b", "feat/c"]);
    let (_, doc) = land(&r, &f, &all);
    assert_eq!(results(&doc), ["landed", "held", "held"], "{doc}");
    stays(&r, &f, "feat/c");
    // Also when feat/b lands later without that work.
    clean_named(&r, &f, &["feat/b"]);
    land(&r, &f, &args(&["feat/b"]));
    stays(&r, &f, "feat/c");
    let (_, doc) = land(&r, &f, &args(&["feat/c"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
}

#[test]
fn a_request_closed_with_its_parents_branch_needs_no_land_in_between() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    delete_there(&r, "feat/a");
    edit(&reqs, "feat/b", "state", "closed".into());
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
}

#[test]
fn a_child_of_a_closed_parent_waits_until_that_is_given_up() {
    for merged in [false, true] {
        let f = Fakes::default();
        let (r, reqs, _) = two_high(&f);
        edit(&reqs, "feat/a", "state", "closed".into());
        if merged {
            merge_there(&r, "feat/b", "feat/a", "--squash");
            edit(&reqs, "feat/b", "state", "merged".into());
        }
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        assert_eq!(results(&doc), ["held"], "{doc}");
        assert!(detail(&doc, 0).contains("git paw clean feat/a"), "{doc}");
        stays(&r, &f, "feat/b");
        clean_named(&r, &f, &["feat/a"]);
        stays(&r, &f, "feat/b");
        let all = rows(&r, &f);
        let b = all
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["branch"] == "feat/b");
        assert_eq!(b.unwrap()["target"], "main", "{all}");
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        let went = if merged { "requested" } else { "up_to_date" };
        assert_eq!(results(&doc), [went], "{doc}");
        assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
        // It says that the given-up commits go along.
        assert_eq!(doc["plan"]["items"][0]["carries"][0], "feat/a", "{doc}");
    }
}

// ---- Requests and long-lived branches ---

#[test]
fn a_request_someone_replaced_is_followed_instead_of_the_closed_one() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    let mut old = reqs.borrow()["feat/a"].clone();
    let mut new = old.clone();
    old["state"] = "closed".into();
    (new["id"], new["url"]) = ("77".into(), "https://host/77".into());
    let both = |new: &serde_json::Value| serde_json::json!([old.clone(), new.clone()]);
    reqs.borrow_mut().insert("feat/a".into(), both(&new));
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["up_to_date"], "{doc}");
    assert_eq!(doc["outcomes"][0]["request"], "https://host/77", "{doc}");
    merge_there(&r, "feat/a", "main", "--squash");
    new["state"] = "merged".into();
    reqs.borrow_mut().insert("feat/a".into(), both(&new));
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
}

#[test]
fn a_branch_landed_on_staging_still_lands_on_main() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:staging"]);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    let on = |into: &str| LandArgs {
        into: Some(into.into()),
        ..args(&["feat/a"])
    };
    land(&r, &f, &on("staging"));
    merge_there(&r, "feat/a", "staging", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    let (_, doc) = land(&r, &f, &on("staging"));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let (_, doc) = land(&r, &f, &on("main"));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    assert_eq!(reqs.borrow()["feat/a"]["target"], "main");
}

#[test]
fn a_release_brings_what_was_merged_on_the_host_since() {
    let f = Fakes::default();
    let (r, reqs) = released(&f, true);
    clean(&r, &f);
    // Nothing new yet, then a feature the local develop hasn't got.
    let (_, doc) = land(&r, &f, &args(&["develop"]));
    assert_eq!(doc["outcomes"], serde_json::json!([]), "{doc}");
    one_feature(&r, &f, &reqs, "feat/next");
    let says = "git paw land develop (takes the commits on its remote copy first)";
    assert!(rows(&r, &f).to_string().contains(says));
    let (_, doc) = land(&r, &f, &args(&["develop"]));
    assert_ne!(doc["outcomes"], serde_json::json!([]), "{doc}");
    assert_eq!(r.tip("develop"), r.git(&["rev-parse", "origin/develop"]));
    // The squash left main ahead, and develop is never rebased onto it.
    assert_eq!(results(&doc), ["held"], "{doc}");
    let how = "merge origin/main into it first";
    assert!(detail(&doc, 0).contains(how), "{doc}");
    assert!(rows(&r, &f).to_string().contains(how));
}

#[test]
fn clean_says_when_it_cannot_tell_whether_merged_work_went_on() {
    let f = Fakes::default();
    let (r, _reqs) = late(&f);
    let down = |_: &[String], _: &crate::ports::RunOpts| exits(1, "HTTP 502");
    let ask = ["host", "state", "feat/a"].map(String::from).to_vec();
    let script = (ask, Rc::new(down) as crate::testing::Script);
    f.procs.0.borrow_mut().scripts.insert(0, script);
    let (exit, doc) = clean_named(&r, &f, &["feat/b"]);
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert!(!doc.to_string().contains("stops following"), "{doc}");
    assert!(exists(&r, "feat/b"));
}

#[test]
fn a_parent_its_child_merged_into_is_cleaned_once_it_landed() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    merge_there(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let head = remote_tip(&r, "feat/a");
    edit(&reqs, "feat/a", "head", head.into());
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &every_branch());
    let (_, doc) = clean(&r, &f);
    assert!(!exists(&r, "feat/a"), "{doc}");
}

#[test]
fn a_commit_made_after_a_child_went_along_leaves_it_landed() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    merge_there(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    let head = remote_tip(&r, "feat/a");
    edit(&reqs, "feat/a", "head", head.into());
    squash_merge(&r, &reqs, "feat/a");
    commit_in(&r, &b, "since.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["landed"; 2], "{doc}");
    let (_, doc) = clean_named(&r, &f, &["feat/b"]);
    let text = doc.to_string();
    assert!(
        text.contains("which has commits that never landed"),
        "{text}"
    );
}

#[test]
fn a_child_closed_while_its_parent_is_open_is_held_by_name() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    edit(&reqs, "feat/b", "state", "closed".into());
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert_eq!(f.procs.ran(&["host", "request"]).len(), 2, "{doc}");
}

#[test]
fn a_branch_only_the_config_names_outlives_its_first_release() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let on = "[branches.feature]\nbase = \"develop\"\nland = \"develop\"";
    r.config(&config.replace("[branches.feature]", on));
    r.git(&["push", "-q", "origin", "main"]);
    r.branch("develop", "d.txt", "d\n");
    let (_, doc) = land(&r, &f, &args(&["develop"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    squash_merge(&r, &reqs, "develop");
    // A bare `land` would leave it out.
    assert!(rows(&r, &f).to_string().contains("git paw land develop"));
    land(&r, &f, &args(&["develop"]));
    let (_, doc) = clean(&r, &f);
    assert!(exists(&r, "develop"), "{doc}");
    assert!(!remote_tip(&r, "develop").is_empty(), "{doc}");
}

// ---- Merged somewhere isn't landed ---

fn without_retarget(r: &Repo) {
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let keep: Vec<&str> = config
        .lines()
        .filter(|l| !l.starts_with("retarget"))
        .collect();
    r.config(&(keep.join("\n") + "\n"));
    r.git(&["push", "-q", "origin", "main"]);
}

#[test]
fn a_merge_into_a_given_up_parent_nobody_moved_the_request_from_is_no_landing() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    without_retarget(&r);
    edit(&reqs, "feat/a", "state", "closed".into());
    clean_named(&r, &f, &["feat/a"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a");
    merge_there(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    clean(&r, &f);
    stays(&r, &f, "feat/b");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
}

#[test]
fn being_in_a_parents_branch_is_no_landing_while_the_host_is_silent() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    merge_there(&r, "feat/b", "feat/a", "--no-ff");
    edit(&reqs, "feat/b", "state", "merged".into());
    first(&f, "host", || exits(1, "HTTP 502"));
    clean(&r, &f);
    assert!(exists(&r, "feat/b"));
    let all = rows(&r, &f);
    let b = all
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["branch"] == "feat/b");
    assert_eq!(b.unwrap()["landed"], false, "{all}");
}

#[test]
fn a_parent_something_was_landed_into_is_still_only_a_parent() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    let wt = provision(&r, &f, "feat/x");
    commit_in(&r, &wt, "x.txt");
    let onto = LandArgs {
        into: Some("feat/a".into()),
        ..args(&["feat/x"])
    };
    land(&r, &f, &onto);
    merge_there(&r, "feat/x", "feat/a", "--squash");
    edit(&reqs, "feat/x", "state", "merged".into());
    let (_, doc) = land(&r, &f, &onto);
    assert_eq!(results(&doc), ["landed"], "{doc}");
    squash_merge(&r, &reqs, "feat/a");
    merge_there(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    let mut all = every_branch();
    all.rewrite_remote = true;
    land(&r, &f, &all);
    clean(&r, &f);
    assert!(exists(&r, "feat/b"));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
}

#[test]
fn a_second_request_into_staging_does_not_land_what_main_turned_down() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:staging"]);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    let mut old = reqs.borrow()["feat/a"].clone();
    let mut new = old.clone();
    old["state"] = "closed".into();
    (new["id"], new["target"]) = ("77".into(), "staging".into());
    new["state"] = "merged".into();
    merge_there(&r, "feat/a", "staging", "--squash");
    reqs.borrow_mut()
        .insert("feat/a".into(), serde_json::json!([old, new]));
    clean(&r, &f);
    stays(&r, &f, "feat/a");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
}

/// `feat/c` on `feat/b` on `feat/a`, each with a request.
fn three_up(f: &Fakes) -> (Repo, Requests) {
    let (r, reqs, _) = two_high(f);
    let c = provision(&r, f, "feat/c");
    r.git_in(&c, &["merge", "-q", "--ff-only", "feat/b"]);
    commit_in(&r, &c, "c.txt");
    let (_, doc) = land(&r, f, &args(&["feat/a", "feat/b", "feat/c"]));
    assert_eq!(results(&doc)[2], "requested", "{doc}");
    (r, reqs)
}

#[test]
fn a_branch_moved_down_its_stack_still_waits_for_what_is_under_it() {
    // Named alone, once both under it merged, or moved while the bottom is open.
    for alone in [false, true] {
        let f = Fakes::default();
        let (r, reqs) = three_up(&f);
        let merge = |b: &str, into: &str| {
            merge_there(&r, b, into, "--squash");
            edit(&reqs, b, "state", "merged".into());
            let head = remote_tip(&r, into);
            if into != "main" && reqs.borrow()[into]["state"] == "open" {
                edit(&reqs, into, "head", head.into());
            }
        };
        merge("feat/b", "feat/a");
        if alone {
            merge("feat/a", "main");
            let (_, doc) = land(&r, &f, &args(&["feat/c"]));
            assert_eq!(results(&doc), ["pushed"], "{doc}");
            assert_eq!(reqs.borrow()["feat/c"]["target"], "main");
            continue;
        }
        land(&r, &f, &every_branch());
        assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/a");
        assert_eq!(load(&r, &f, "feat/c").parent.as_deref(), Some("feat/a"));
        merge("feat/a", "main");
        merge("feat/c", "feat/a");
        let mut all = every_branch();
        all.rewrite_remote = true;
        land(&r, &f, &all);
        clean(&r, &f);
        stays(&r, &f, "feat/c");
        assert_eq!(reqs.borrow()["feat/c"]["target"], "main");
        assert_eq!(reqs.borrow()["feat/c"]["state"], "open");
    }
}

#[test]
fn a_branch_merged_into_main_has_landed_though_its_parent_was_closed() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    edit(&reqs, "feat/a", "state", "closed".into());
    edit(&reqs, "feat/b", "target", "main".into());
    squash_merge(&r, &reqs, "feat/b");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
}

#[test]
fn two_branches_merged_into_each_other_are_kept_and_named() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    merge_there(&r, "feat/b", "feat/a", "--squash");
    merge_there(&r, "feat/a", "feat/b", "--no-ff");
    edit(&reqs, "feat/b", "state", "merged".into());
    edit(&reqs, "feat/a", "state", "merged".into());
    edit(&reqs, "feat/a", "target", "feat/b".into());
    clean(&r, &f);
    assert!(exists(&r, "feat/a") && exists(&r, "feat/b"));
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert!(doc.to_string().contains("merged back"), "{doc}");
}

#[test]
fn a_child_merged_into_its_parents_copy_does_not_turn_the_stack_around() {
    let f = Fakes::default();
    let (r, reqs) = three_up(&f);
    squash_merge(&r, &reqs, "feat/a");
    merge_there(&r, "feat/b", "feat/a", "--no-ff");
    merge_there(&r, "feat/c", "feat/b", "--no-ff");
    edit(&reqs, "feat/b", "state", "merged".into());
    edit(&reqs, "feat/c", "state", "merged".into());
    for _ in 0..2 {
        let (_, doc) = land(&r, &f, &every_branch());
        let text = doc.to_string();
        assert!(!text.contains("nothing is left to push"), "{text}");
        assert!(!text.contains("stacked on feat/c"), "{text}");
    }
    assert!(exists(&r, "feat/b"));
}

#[test]
fn a_hold_on_the_host_goes_once_the_host_is_put_right() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    edit(&reqs, "feat/a", "state", "closed".into());
    land(&r, &f, &args(&["feat/b"]));
    land(&r, &f, &args(&["feat/a"]));
    assert!(load(&r, &f, "feat/b").hold.is_some());
    edit(&reqs, "feat/a", "state", "open".into());
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    let left = ["feat/a", "feat/b"].map(|b| load(&r, &f, b).hold);
    assert_eq!(left, [None, None]);
}

#[test]
fn a_worktree_behind_a_link_is_recorded_where_git_has_it() {
    let r = gated();
    let f = Fakes::default();
    let disk = r.tmp.path().join("disk");
    std::fs::create_dir_all(&disk).unwrap();
    std::fs::create_dir_all(r.dir.join(".git-paw")).unwrap();
    std::os::unix::fs::symlink(&disk, r.dir.join(".git-paw/worktrees")).unwrap();
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    // A commit no branch has.
    r.git_in(&wt, &["checkout", "-q", "--detach"]);
    commit_in(&r, &wt, "loose.txt");
    let (_, doc) = clean_named(&r, &f, &["feat/a"]);
    assert!(wt.join("loose.txt").exists(), "{doc}");
}

#[test]
fn a_branch_with_very_many_files_is_looked_up_too() {
    let r = gated();
    let make = "awk -v b=$(git rev-parse HEAD:.git-paw/config.toml) \
        'BEGIN { for (i = 0; i < 9000; i++) printf \"100644 blob %s\\t%0130d\\n\", b, i }' \
        | git mktree";
    let tree = std::process::Command::new("sh")
        .args(["-c", make])
        .current_dir(&r.dir)
        .output()
        .unwrap();
    let tree = String::from_utf8(tree.stdout).unwrap();
    let commit = |m: &str| r.git(&["commit-tree", tree.trim(), "-p", "HEAD", "-m", m]);
    let (squashed, own) = (commit("squashed"), commit("own"));
    let env = r.env(&Fakes::default());
    assert!(env.git.took_in(&squashed, &own).unwrap());
    assert!(!env.git.took_in("HEAD", &own).unwrap());
}

#[test]
fn a_reviewers_commit_never_fetched_here_holds_the_branch() {
    // Merged and deleted before any fetch, or still on the host to take in.
    for deleted in [true, false] {
        let f = Fakes::default();
        let (r, reqs, _) = two_high(&f);
        let other = elsewhere(&r);
        let git = |a: &[&str]| r.git_in(&other, a);
        git(&["checkout", "-q", "-B", "feat/b", "origin/feat/b"]);
        let head = commit_in(&r, &other, "review.txt");
        for (into, from) in [("main", "origin/feat/a"), ("feat/a", "feat/b")] {
            git(&["checkout", "-q", "-B", into, &format!("origin/{into}")]);
            git(&["merge", "-q", "--squash", from]);
            git(&["commit", "-q", "-m", "squashed"]);
        }
        let b = if deleted { ":feat/b" } else { "feat/b" };
        git(&["push", "-q", "origin", "main", "feat/a", b]);
        for x in ["feat/a", "feat/b"] {
            edit(&reqs, x, "state", "merged".into());
        }
        edit(&reqs, "feat/b", "head", head.into());
        let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
        let lacks = detail(&doc, 1).contains("commits this clone lacks");
        assert_eq!(lacks, deleted, "{doc}");
        assert!(exists(&r, "feat/b"));
    }
}

#[test]
fn a_request_moved_by_hand_to_another_branch_lands_there() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    r.git(&["push", "-q", "origin", "main:integration"]);
    merge_there(&r, "feat/b", "integration", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    edit(&reqs, "feat/b", "target", "integration".into());
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
}

#[test]
fn removing_a_worktree_with_its_branch_keeps_one_others_start_from() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let hot = "[branches.hot]\nname = \"hot/{name}\"\nbase = \"feat/dev\"\n";
    r.config(&format!("{config}\n{hot}"));
    r.git(&["push", "-q", "origin", "main"]);
    let wt = provision(&r, &f, "feat/dev");
    commit_in(&r, &wt, "d.txt");
    land(&r, &f, &args(&["feat/dev"]));
    squash_merge(&r, &reqs, "feat/dev");
    land(&r, &f, &args(&["feat/dev"]));
    let gone = ProvisionArgs {
        remove: Some(wt.display().to_string()),
        delete: true,
        ..ProvisionArgs::default()
    };
    let (mut out, _cap) = text();
    crate::app::provision::run(&r.env(&f), &gone, &mut out).unwrap();
    assert!(!wt.exists() && exists(&r, "feat/dev"));
}

#[test]
fn a_landed_parent_is_not_named_as_going_along() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    main_moves(&r, "m.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let along = &doc["plan"]["items"][0]["carries"];
    assert_eq!(*along, serde_json::json!([]), "{doc}");
}

// ---- What another clone or a person did ---

/// Forgets what git-paw noted of these branches, as in a clone that never
/// landed them.
fn as_new_here(r: &Repo, f: &Fakes, branches: &[&str]) {
    for b in branches {
        BranchRec::remove(&*r.env(f).store, b).unwrap();
    }
}

/// `feat/b` on `feat/a`, as a second clone without `feat/a` has them.
fn only_the_child(f: &Fakes) -> (Repo, Requests, std::path::PathBuf) {
    let (r, reqs, [a, b]) = two_high(f);
    as_new_here(&r, f, &["feat/a", "feat/b"]);
    r.git(&["worktree", "remove", "--force", a.to_str().unwrap()]);
    r.git(&["branch", "-D", "feat/a"]);
    commit_in(&r, &b, "more.txt");
    (r, reqs, b)
}

#[test]
fn a_child_alone_in_a_clone_keeps_its_request_on_its_parent() {
    let f = Fakes::default();
    let (r, reqs, b) = only_the_child(&f);
    // The second time, it is on record here.
    for file in ["x.txt", "y.txt"] {
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        assert_eq!(results(&doc), ["pushed"], "{doc}");
        assert_eq!(doc["plan"]["items"][0]["target"], "feat/a", "{doc}");
        assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a");
        commit_in(&r, &b, file);
    }
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/b"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
    let files = r.git(&["diff", "--name-only", "origin/main", "origin/feat/b"]);
    assert_eq!(files, "b.txt\nmore.txt\nx.txt\ny.txt");
}

#[test]
fn a_child_alone_in_a_clone_waits_for_a_closed_parent() {
    let f = Fakes::default();
    let (r, reqs, _) = only_the_child(&f);
    edit(&reqs, "feat/a", "state", "closed".into());
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a");
    // What the hold says works.
    let how = "git paw land feat/b --into <target>";
    assert!(detail(&doc, 0).contains(how), "{doc}");
    let onto = LandArgs {
        into: Some("main".into()),
        ..args(&["feat/b"])
    };
    let (_, doc) = land(&r, &f, &onto);
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
}

#[test]
fn a_closed_parent_only_another_clone_has_can_be_given_up_here() {
    let f = Fakes::default();
    let (r, reqs, _) = only_the_child(&f);
    land(&r, &f, &args(&["feat/b"]));
    edit(&reqs, "feat/a", "state", "closed".into());
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    clean_named(&r, &f, &["feat/a"]);
    land(&r, &f, &args(&["feat/b"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
}

#[test]
fn a_request_someone_sent_to_a_branch_off_main_goes_back_to_its_target() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:integration"]);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    edit(&reqs, "feat/a", "target", "integration".into());
    land(&r, &f, &args(&["feat/a"]));
    assert_eq!(reqs.borrow()["feat/a"]["target"], "main");
}

#[test]
fn a_clone_that_never_landed_a_stack_sees_a_late_merge_too() {
    // Untouched there, or landed once with nothing to push.
    for landed in [false, true] {
        let f = Fakes::default();
        let (r, reqs, _) = two_high(&f);
        as_new_here(&r, &f, &["feat/a", "feat/b"]);
        if landed {
            let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
            assert_eq!(results(&doc), ["up_to_date", "waiting"], "{doc}");
            assert_eq!(load(&r, &f, "feat/b").parent.as_deref(), Some("feat/a"));
        }
        squash_merge(&r, &reqs, "feat/a");
        merge_there(&r, "feat/b", "feat/a", "--squash");
        edit(&reqs, "feat/b", "state", "merged".into());
        clean(&r, &f);
        clean(&r, &f);
        assert!(exists(&r, "feat/b"), "{landed}");
        let mut all = args(&["feat/b"]);
        all.rewrite_remote = true;
        let (_, doc) = land(&r, &f, &all);
        assert!(results(&doc)[0] != "landed", "{landed} {doc}");
        assert!(load(&r, &f, "feat/b").landed_tip.is_none());
    }
}

#[test]
fn a_hosts_merge_the_branch_has_too_is_nothing_to_undo() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    main_moves(&r, "m.txt");
    merge_there(&r, "main", "feat/a", "--no-ff");
    r.git_in(&wt, &["pull", "-q", "--ff-only", "origin", "feat/a"]);
    let at = r.tip("feat/a");
    edit(&reqs, "feat/a", "head", at.clone().into());
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["up_to_date"], "{doc}");
    assert_eq!(
        (r.tip("feat/a"), remote_tip(&r, "feat/a")),
        (at.clone(), at.clone())
    );
    // New commits go on top of it.
    commit_in(&r, &wt, "b.txt");
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    r.git(&["merge-base", "--is-ancestor", &at, "origin/feat/a"]);
}

#[test]
fn a_child_of_an_older_parent_commit_lands_without_that_ones_commits() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    std::fs::write(a.join("a.txt"), "one\n").unwrap();
    r.git_in(&a, &["add", "a.txt"]);
    r.git_in(&a, &["commit", "-q", "-m", "one"]);
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    std::fs::write(a.join("a.txt"), "one\ntwo\n").unwrap();
    r.git_in(&a, &["commit", "-q", "-am", "two"]);
    r.write("m.txt", "m\n");
    r.git(&["add", "m.txt"]);
    r.git(&["commit", "-q", "-m", "main moves"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["landed", "landed"], "{doc}");
    assert_eq!(
        std::fs::read_to_string(r.dir.join("a.txt")).unwrap(),
        "one\ntwo\n"
    );
}

#[test]
fn a_landed_branch_that_stays_is_not_offered_again() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    clean(&r, &f);
    assert!(exists(&r, "feat/a"));
    let (_, doc) = land(&r, &f, &args(&[]));
    assert_eq!(doc["plan"]["others"], serde_json::json!([]), "{doc}");
}

#[test]
fn a_late_merge_into_a_branch_only_the_host_knows_is_no_landing() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    // A colleague's branch, and one built on it that lands on main.
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["push", "-q", "origin", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    r.git_in(&b, &["merge", "-q", "--ff-only", "feat/a"]);
    r.git(&["branch", "-D", "feat/a"]);
    commit_in(&r, &b, "b.txt");
    land(&r, &f, &args(&["feat/b"]));
    // A commit this clone never sees, and both merges, the second too late.
    let head = push_elsewhere(&r, "feat/a", "review.txt");
    let mut theirs = reqs.borrow()["feat/b"].clone();
    (theirs["id"], theirs["head"]) = ("90".into(), head.into());
    theirs["target"] = "main".into();
    reqs.borrow_mut().insert("feat/a".into(), theirs);
    squash_merge(&r, &reqs, "feat/a");
    edit(&reqs, "feat/b", "target", "feat/a".into());
    merge_unseen(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    stays(&r, &f, "feat/b");
}

#[test]
fn a_merge_into_a_branch_that_is_gone_is_no_landing() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:side"]);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    merge_there(&r, "feat/a", "side", "--squash");
    edit(&reqs, "feat/a", "target", "side".into());
    edit(&reqs, "feat/a", "state", "merged".into());
    delete_there(&r, "side");
    stays(&r, &f, "feat/a");
}

/// `feat/c` on `feat/b` on `feat/a`, in a clone that has only `feat/c` and
/// pushed a commit to it.
fn only_the_top(f: &Fakes) -> (Repo, Requests) {
    let (r, reqs) = three_up(f);
    as_new_here(&r, f, &["feat/a", "feat/b", "feat/c"]);
    for b in ["feat/a", "feat/b"] {
        let wt = r.dir.join(".git-paw/worktrees").join(b.replace('/', "-"));
        r.git(&["worktree", "remove", "--force", wt.to_str().unwrap()]);
        r.git(&["branch", "-D", b]);
    }
    let c = r.dir.join(".git-paw/worktrees/feat-c");
    commit_in(&r, &c, "more.txt");
    let (_, doc) = land(&r, f, &args(&["feat/c"]));
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/b");
    (r, reqs)
}

#[test]
fn the_top_of_a_stack_alone_in_a_clone_goes_down_it_step_by_step() {
    // Landed while the bottom is open, or once that merged too.
    for open in [true, false] {
        let f = Fakes::default();
        let (r, reqs) = only_the_top(&f);
        let mut named = args(&["feat/c"]);
        named.rewrite_remote = true;
        merge_unseen(&r, "feat/b", "feat/a", "--squash");
        edit(&reqs, "feat/b", "state", "merged".into());
        edit(&reqs, "feat/a", "head", remote_tip(&r, "feat/a").into());
        if open {
            let (_, doc) = land(&r, &f, &named);
            assert_eq!(results(&doc), ["pushed"], "{doc}");
            assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/a", "{doc}");
        }
        squash_merge(&r, &reqs, "feat/a");
        if !open {
            land(&r, &f, &named);
            assert_eq!(reqs.borrow()["feat/c"]["target"], "main");
            continue;
        }
        merge_unseen(&r, "feat/c", "feat/a", "--squash");
        edit(&reqs, "feat/c", "state", "merged".into());
        clean(&r, &f);
        stays(&r, &f, "feat/c");
        let (_, doc) = land(&r, &f, &named);
        assert_eq!(results(&doc), ["requested"], "{doc}");
        assert_eq!(reqs.borrow()["feat/c"]["target"], "main");
    }
}

#[test]
fn a_commit_never_fetched_does_not_hide_that_a_stack_led_nowhere() {
    let f = Fakes::default();
    let (r, reqs) = only_the_top(&f);
    let head = push_elsewhere(&r, "feat/a", "review.txt");
    edit(&reqs, "feat/a", "head", head.into());
    squash_merge(&r, &reqs, "feat/a");
    merge_unseen(&r, "feat/c", "feat/b", "--squash");
    edit(&reqs, "feat/c", "state", "merged".into());
    edit(&reqs, "feat/b", "head", remote_tip(&r, "feat/b").into());
    merge_unseen(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    let (_, doc) = clean(&r, &f);
    assert!(exists(&r, "feat/c"), "{doc}");
    assert!(!remote_tip(&r, "feat/c").is_empty(), "{doc}");
    assert!(r.dir.join(".git-paw/worktrees/feat-c").exists(), "{doc}");
    // The way out it names works from this clone.
    let (_, doc) = land(&r, &f, &args(&["feat/c"]));
    assert!(
        detail(&doc, 0).contains("git paw provision feat/b"),
        "{doc}"
    );
}

// ---- What main undid stays undone ---

#[test]
fn main_merged_into_a_stacked_branch_does_not_come_back_once_undone() {
    let f = Fakes::default();
    for host in [false, true] {
        let (r, reqs) = if host {
            let (r, reqs) = host_repo(&f);
            (r, Some(reqs))
        } else {
            (gated(), None)
        };
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        r.git(&["branch", "feat/b", "feat/a"]);
        let b = provision(&r, &f, "feat/b");
        r.write("undone.txt", "x\n");
        r.commit_all("a change");
        r.git_in(&b, &["merge", "-q", "--no-edit", "main"]);
        commit_in(&r, &b, "b.txt");
        r.git(&["revert", "--no-edit", "HEAD"]);
        if let Some(reqs) = &reqs {
            r.git(&["push", "-q", "origin", "main"]);
            land(&r, &f, &args(&["feat/a", "feat/b"]));
            squash_merge(&r, reqs, "feat/a");
        }
        let mut both = args(&["feat/a", "feat/b"]);
        both.force = true;
        both.rewrite_remote = true;
        let (_, doc) = land(&r, &f, &both);
        let on = if host { "origin/feat/b" } else { "main" };
        let files = r.git(&["ls-tree", "--name-only", on]);
        assert!(files.contains("b.txt"), "{doc}");
        assert!(!files.contains("undone.txt"), "{host} {doc}");
    }
}

#[test]
fn a_later_sibling_does_not_bring_back_what_a_parent_landed() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    r.git(&["branch", "feat/s", "feat/a"]);
    commit_in(&r, &a, "two.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    for (b, file) in [("feat/s", "s.txt"), ("feat/b", "b.txt")] {
        let wt = provision(&r, &f, b);
        commit_in(&r, &wt, file);
    }
    r.write("m.txt", "m\n");
    r.commit_all("main moves");
    land(&r, &f, &args(&["feat/a"]));
    let two = r.git(&["log", "-1", "--format=%H", "--", "two.txt"]);
    land(&r, &f, &args(&["feat/s"]));
    r.git(&["revert", "--no-edit", &two]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert!(r.dir.join("b.txt").exists() && !r.dir.join("two.txt").exists());
}

#[test]
fn an_older_parent_commit_undone_since_lands_with_the_child_that_needs_it() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_in(&r, &a, "two.txt");
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    r.write("m.txt", "m\n");
    r.commit_all("main moves");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["revert", "--no-edit", "HEAD", "HEAD~1"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert!(r.dir.join("b.txt").exists() && r.dir.join("one.txt").exists());
}

#[test]
fn a_release_with_main_merged_in_by_someone_else_goes_out() {
    let f = Fakes::default();
    let (r, _) = host_repo(&f);
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let on = "[branches.feature]\nbase = \"develop\"\nland = \"develop\"";
    r.config(&config.replace("[branches.feature]", on));
    r.git(&["push", "-q", "origin", "main"]);
    r.branch("develop", "d.txt", "d\n");
    r.git(&["push", "-q", "origin", "develop"]);
    main_moves(&r, "m.txt");
    merge_there(&r, "main", "develop", "--no-ff");
    r.git(&["fetch", "-q", "origin", "develop:develop"]);
    let (_, doc) = land(&r, &f, &args(&["develop"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
}

#[test]
fn a_branch_landed_on_staging_is_still_offered_for_main() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:staging"]);
    r.branch("feat/a", "a.txt", "a\n");
    let onto = LandArgs {
        into: Some("staging".into()),
        ..args(&["feat/a"])
    };
    land(&r, &f, &onto);
    merge_there(&r, "feat/a", "staging", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    land(&r, &f, &onto);
    clean(&r, &f);
    let (_, doc) = land(&r, &f, &args(&[]));
    let left = doc["plan"]["left_out"][0]["reason"].to_string();
    assert!(left.contains("git paw land feat/a --into main"), "{doc}");
}

#[test]
fn status_names_the_flag_a_push_over_others_commits_needs() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/a");
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    as_new_here(&r, &f, &["feat/a"]);
    main_moves(&r, "m.txt");
    edit(&reqs, "feat/a", "conflicting", true.into());
    let all = rows(&r, &f).to_string();
    assert!(
        all.contains("git paw land feat/a --rewrite-remote"),
        "{all}"
    );
}

// ---- A parent that went on after its child was made ---

/// `feat/b` made from `feat/a`, which then gets another commit.
fn left_behind(r: &Repo, f: &Fakes) -> [std::path::PathBuf; 2] {
    let a = provision(r, f, "feat/a");
    commit_in(r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(r, f, "feat/b");
    commit_in(r, &b, "b.txt");
    commit_in(r, &a, "more.txt");
    [a, b]
}

#[test]
fn a_child_waits_for_a_held_parent_that_has_moved_on() {
    let r = gated();
    let f = Fakes::default();
    let [a, _] = left_behind(&r, &f);
    // Named alone, the plan tells what goes along.
    let mut dry = args(&["feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let along = &doc["plan"]["items"][0]["carries"];
    assert_eq!(*along, serde_json::json!(["feat/a"]), "{doc}");
    std::fs::write(a.join("a.txt"), "not committed\n").unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["held", "held"], "{doc}");
    assert!(!r.dir.join("a.txt").exists());
}

#[test]
fn branches_that_only_share_a_landed_start_are_not_stacked() {
    let r = gated();
    let f = Fakes::default();
    left_behind(&r, &f);
    land(&r, &f, &args(&["feat/a"]));
    let mut dry = args(&["feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let item = &doc["plan"]["items"][0];
    assert_eq!(item["carries"], serde_json::json!([]), "{doc}");
    assert_eq!(item["parent"], serde_json::Value::Null, "{doc}");
}

#[test]
fn a_first_landing_stacks_a_child_on_a_parent_that_has_moved_on() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    left_behind(&r, &f);
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["requested"; 2], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a");
    let own = r.git(&["log", "--format=%s", "origin/feat/a..origin/feat/b"]);
    assert_eq!(own, "b.txt");
}

#[test]
fn a_commit_in_the_middle_of_a_stack_keeps_the_top_on_it() {
    for amend in [false, true] {
        let f = Fakes::default();
        let (r, reqs) = three_up(&f);
        let b = r.dir.join(".git-paw/worktrees/feat-b");
        if amend {
            r.git_in(&b, &["commit", "-q", "--amend", "-m", "amended"]);
        } else {
            commit_in(&r, &b, "again.txt");
        }
        let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b", "feat/c"]));
        assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/b", "{doc}");
        let own = r.git(&["log", "--format=%s", "origin/feat/b..origin/feat/c"]);
        assert_eq!(own, "c.txt", "{doc}");
        r.git(&[
            "merge-base",
            "--is-ancestor",
            "origin/feat/b",
            "origin/feat/c",
        ]);
    }
}

#[test]
fn a_child_made_after_its_parent_was_pushed_goes_into_the_parent() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a");
}

#[test]
fn a_fix_built_on_a_feature_leaves_that_out_of_its_own_target() {
    // Whether the feature's own target had moved, and it was rebased, or not.
    for moved in [false, true] {
        let r = gated();
        let f = Fakes::default();
        let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
        let on = "[branches.feature]\nland = \"develop\"";
        let fix = "[branches.fix]\nname = \"fix/{name}\"\nland = \"release\"\n";
        r.config(&(config.replace("[branches.feature]", on) + fix));
        r.git(&["branch", "develop"]);
        r.git(&["branch", "release"]);
        r.branch("feat/f", "f.txt", "f\n");
        r.git(&["branch", "fix/r", "feat/f"]);
        commit_on(&r, "fix/r", "r.txt");
        if moved {
            commit_on(&r, "develop", "d.txt");
        }
        let (_, doc) = land(&r, &f, &args(&["feat/f", "fix/r"]));
        assert_eq!(results(&doc), ["landed"; 2], "{doc}");
        let files = r.git(&["ls-tree", "--name-only", "release"]);
        assert!(
            files.contains("r.txt") && !files.contains("f.txt"),
            "{files}"
        );
    }
}

#[test]
fn pulling_a_branch_checked_out_nowhere_starts_by_checking_it_out() {
    let f = Fakes::default();
    let (r, _) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    push_elsewhere(&r, "feat/a", "review.txt");
    commit_on(&r, "feat/a", "mine.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    let next = &doc["outcomes"][0]["next"];
    assert!(
        next[0].as_str().unwrap().ends_with("switch feat/a"),
        "{doc}"
    );
    r.git(&["switch", "-q", "feat/a"]);
    r.git(&["pull", "-q", "--rebase", "origin", "feat/a"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["pushed"], "{doc}");
}

#[test]
fn status_names_the_landing_a_late_merge_still_needs() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    as_new_here(&r, &f, &["feat/a", "feat/b"]);
    // The requests are found and followed; git-paw pushed neither branch.
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    squash_merge(&r, &reqs, "feat/a");
    merge_there(&r, "feat/b", "feat/a", "--no-ff");
    edit(&reqs, "feat/b", "state", "merged".into());
    // Skipped: its remote copy may be someone else's.
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    let row = row_of(&r, &f, "feat/b");
    assert_eq!(row["ahead"], 0, "{row}");
    let next = row["next"].as_str().unwrap();
    assert!(next.starts_with("git paw land feat/b"), "{row}");
}

#[test]
fn a_branch_put_between_a_child_and_its_parent_becomes_the_parent() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/c", "feat/a"]);
    let top = provision(&r, &f, "feat/c");
    commit_in(&r, &top, "c.txt");
    land(&r, &f, &args(&["feat/a", "feat/c"]));
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    r.git_in(&top, &["rebase", "-q", "feat/b"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b", "feat/c"]));
    assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/b", "{doc}");
}

// ---- What the host tells of branches this clone has little of ---

fn row_of(r: &Repo, f: &Fakes, b: &str) -> serde_json::Value {
    let all = rows(r, f);
    let found = all.as_array().unwrap().iter().find(|x| x["branch"] == b);
    found.unwrap().clone()
}

#[test]
fn a_request_moved_onto_a_colleagues_landed_branch_is_no_landing() {
    for review in [false, true] {
        for fetched in [false, true] {
            let f = Fakes::default();
            let (r, reqs) = host_repo(&f);
            let other = elsewhere(&r);
            let git = |a: &[&str]| r.git_in(&other, a);
            git(&["checkout", "-q", "-B", "feat/api", "origin/main"]);
            let mut head = commit_in(&r, &other, "api.txt");
            git(&["push", "-q", "origin", "feat/api"]);
            if fetched {
                r.git(&["fetch", "-q", "origin"]);
            }
            let wt = provision(&r, &f, "feat/b");
            commit_in(&r, &wt, "b.txt");
            land(&r, &f, &args(&["feat/b"]));
            edit(&reqs, "feat/b", "target", "feat/api".into());
            let mut q = reqs.borrow()["feat/b"].clone();
            if review {
                head = commit_in(&r, &other, "review.txt");
            }
            git(&["fetch", "-q", "origin"]);
            git(&["checkout", "-q", "-B", "main", "origin/main"]);
            git(&["merge", "-q", "--squash", "feat/api"]);
            git(&["commit", "-q", "-m", "squashed api"]);
            git(&["checkout", "-q", "feat/api"]);
            git(&["merge", "-q", "--squash", "origin/feat/b"]);
            git(&["commit", "-q", "-m", "squashed b"]);
            git(&["push", "-q", "origin", "main", "feat/api"]);
            (q["id"], q["head"], q["target"]) = ("50".into(), head.into(), "main".into());
            q["state"] = "merged".into();
            reqs.borrow_mut().insert("feat/api".into(), q);
            edit(&reqs, "feat/b", "state", "merged".into());
            let (_, doc) = clean(&r, &f);
            assert!(exists(&r, "feat/b"), "{review} {fetched} {doc}");
        }
    }
}

#[test]
fn a_closed_parent_never_checked_out_here_can_be_given_up() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let other = elsewhere(&r);
    let git = |a: &[&str]| r.git_in(&other, a);
    git(&["checkout", "-q", "-B", "feat/a", "origin/main"]);
    let ha = commit_in(&r, &other, "a.txt");
    git(&["checkout", "-q", "-B", "feat/b"]);
    let hb = commit_in(&r, &other, "b.txt");
    git(&["push", "-q", "origin", "feat/a", "feat/b"]);
    r.git(&["fetch", "-q", "origin"]);
    let req = |id: &str, head: &str, target: &str| serde_json::json!({"id": id, "state": "open", "head": head, "target": target, "url": format!("https://host/{id}")});
    reqs.borrow_mut()
        .insert("feat/a".into(), req("1", &ha, "main"));
    reqs.borrow_mut()
        .insert("feat/b".into(), req("2", &hb, "feat/a"));
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "more.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    edit(&reqs, "feat/a", "state", "closed".into());
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    clean_named(&r, &f, &["feat/a"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main", "{doc}");
}

#[test]
fn a_child_alone_in_a_clone_leaves_its_parents_commits_behind() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "same.txt", "one\n");
    put(&r, &a, "same.txt", "two\n");
    let b = provision(&r, &f, "feat/b");
    r.git_in(&b, &["merge", "-q", "--ff-only", "feat/a"]);
    commit_in(&r, &b, "b.txt");
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    as_new_here(&r, &f, &["feat/a", "feat/b"]);
    r.git(&["worktree", "remove", "--force", a.to_str().unwrap()]);
    r.git(&["branch", "-D", "feat/a"]);
    squash_merge(&r, &reqs, "feat/a");
    let mut named = args(&["feat/b"]);
    named.rewrite_remote = true;
    let (_, doc) = land(&r, &f, &named);
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    assert_eq!(
        r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]),
        "b.txt"
    );
}

#[test]
fn status_says_when_a_restack_rewrites_what_others_pushed() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    as_new_here(&r, &f, &["feat/a", "feat/b"]);
    main_moves(&r, "m.txt");
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    let row = row_of(&r, &f, "feat/b");
    assert!(
        row["next"].as_str().unwrap().contains("--rewrite-remote"),
        "{row}"
    );
}

#[test]
fn a_landed_branch_whose_copy_got_a_late_merge_is_there_to_clean() {
    let f = Fakes::default();
    let (r, _) = late(&f);
    land(&r, &f, &args(&["feat/a"]));
    let row = row_of(&r, &f, "feat/a");
    assert!(
        row["next"].as_str().unwrap().starts_with("git paw clean"),
        "{row}"
    );
}

#[test]
fn a_hold_from_a_host_outage_asks_for_no_commit() {
    let f = Fakes::default();
    let (r, _reqs) = late(&f);
    first(&f, "host", || exits(1, "HTTP 502"));
    land(&r, &f, &args(&["feat/b"]));
    let row = row_of(&r, &f, "feat/b");
    assert!(!row["next"].as_str().unwrap().contains("commit"), "{row}");
}

#[test]
fn a_parent_pushed_since_the_last_fetch_is_found() {
    let f = Fakes::default();
    let (r, reqs, _) = only_the_child(&f);
    r.git(&["update-ref", "-d", "refs/remotes/origin/feat/a"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
}

// ---- What a branch takes along ---

/// The branches whose commits the plan says `b` takes along.
fn along(r: &Repo, f: &Fakes, b: &str) -> serde_json::Value {
    let mut dry = args(&[b]);
    dry.dry_run = true;
    land(r, f, &dry).1["plan"]["items"][0]["carries"].clone()
}

#[test]
fn a_child_moved_off_a_given_up_parent_takes_nothing_of_it() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    edit(&reqs, "feat/a", "state", "closed".into());
    clean_named(&r, &f, &["feat/a"]);
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!(["feat/a"]));
    r.git_in(&b, &["rebase", "-q", "--onto", "main", "feat/a"]);
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!([]));
}

#[test]
fn a_fix_tells_of_a_feature_that_landed_on_another_branch() {
    let r = gated();
    let f = Fakes::default();
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let on = "[branches.feature]\nland = \"develop\"";
    r.config(&config.replace("[branches.feature]", on));
    r.git(&["branch", "develop"]);
    r.branch("feat/f", "f.txt", "f\n");
    r.git(&["branch", "fix/r", "feat/f"]);
    commit_on(&r, "fix/r", "r.txt");
    land(&r, &f, &args(&["feat/f"]));
    commit_on(&r, "develop", "since.txt");
    assert_eq!(along(&r, &f, "fix/r"), serde_json::json!(["develop"]));
}

#[test]
fn a_copied_branch_and_the_one_it_was_copied_from_land_side_by_side() {
    let r = gated();
    let f = Fakes::default();
    r.branch("feat/a", "a.txt", "a\n");
    // Its log is copied too, so each seems to have made the first commit.
    r.git(&["branch", "-c", "feat/a", "feat/b"]);
    commit_on(&r, "feat/a", "more.txt");
    commit_on(&r, "feat/b", "b.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b", "feat/a"]));
    assert_eq!(results(&doc), ["landed"; 2], "{doc}");
    assert_eq!(doc["outcomes"][0]["branch"], "feat/b");
}

#[test]
fn a_branch_at_an_older_commit_of_another_lands_before_it() {
    let r = gated();
    let f = Fakes::default();
    r.branch("feat/b", "a.txt", "a\n");
    r.git(&["branch", "feat/a", "feat/b"]);
    commit_on(&r, "feat/b", "more.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b", "feat/a"]));
    assert_eq!(results(&doc), ["landed"; 2], "{doc}");
    assert_eq!(doc["outcomes"][0]["branch"], "feat/a", "{doc}");
}

#[test]
fn a_parent_rebased_by_hand_before_its_child_was_made_is_still_its_parent() {
    let onto_main: [&[&str]; 2] = [
        &["rebase", "-q", "main"],
        &["pull", "-q", "--rebase", ".", "main"],
    ];
    for by_hand in onto_main {
        let r = gated();
        let f = Fakes::default();
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        commit_on(&r, "main", "m.txt");
        r.git_in(&a, by_hand);
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        commit_in(&r, &a, "more.txt");
        assert_eq!(along(&r, &f, "feat/b"), serde_json::json!(["feat/a"]));
    }
}

#[test]
fn a_landed_branch_whose_worktree_another_tool_made_needs_nothing_more() {
    let r = gated();
    let f = Fakes::default();
    let wt = r.dir.join("theirs");
    let path = wt.to_str().unwrap();
    r.git(&["worktree", "add", "-q", "-b", "feat/a", path]);
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    assert_eq!(row_of(&r, &f, "feat/a")["next"], "git paw clean feat/a");
    clean(&r, &f);
    assert_eq!(row_of(&r, &f, "feat/a")["next"], "nothing");
}

#[test]
fn a_request_sent_past_its_parent_stays_there() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    let past = LandArgs {
        into: Some("main".into()),
        ..args(&["feat/b"])
    };
    land(&r, &f, &past);
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
    commit_in(&r, &b, "more.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
}

// ---- Features that land on develop ---

/// Features start from and land on `develop`, which both sides have.
fn to_develop(r: &Repo, host: bool) {
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let on = "[branches.feature]\nbase = \"develop\"\nland = \"develop\"";
    r.config(&config.replace("[branches.feature]", on));
    r.git(&["branch", "develop"]);
    if host {
        r.git(&["push", "-q", "origin", "main", "develop"]);
    }
}

#[test]
fn a_feature_stays_on_develop_while_and_after_that_is_released() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    to_develop(&r, true);
    commit_on(&r, "develop", "d.txt");
    r.git(&["push", "-q", "origin", "develop"]);
    land(&r, &f, &args(&["develop"]));
    let wt = provision(&r, &f, "feat/x");
    commit_in(&r, &wt, "x.txt");
    land(&r, &f, &args(&["feat/x"]));
    assert_eq!(reqs.borrow()["feat/x"]["target"], "develop");
    squash_merge(&r, &reqs, "develop");
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["up_to_date"], "{doc}");
    assert_eq!(reqs.borrow()["feat/x"]["target"], "develop");
}

#[test]
fn features_that_share_only_what_develop_has_are_not_stacked() {
    let r = gated();
    let f = Fakes::default();
    to_develop(&r, false);
    let earlier = provision(&r, &f, "feat/z");
    commit_in(&r, &earlier, "z.txt");
    r.git(&["switch", "-q", "develop"]);
    r.git(&["merge", "-q", "--no-ff", "-m", "z", "feat/z"]);
    r.git(&["switch", "-q", "main"]);
    commit_in(&r, &earlier, "again.txt");
    let x = provision(&r, &f, "feat/x");
    commit_in(&r, &x, "x.txt");
    assert_eq!(along(&r, &f, "feat/x"), serde_json::json!([]));
    std::fs::write(earlier.join("z.txt"), "not committed\n").unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/z", "feat/x"]));
    assert_eq!(results(&doc), ["held", "landed"], "{doc}");
}

#[test]
fn a_release_does_not_call_landed_features_unlanded() {
    let r = gated();
    let f = Fakes::default();
    to_develop(&r, false);
    let wt = provision(&r, &f, "feat/z");
    commit_in(&r, &wt, "z.txt");
    land(&r, &f, &args(&["feat/z"]));
    assert_eq!(along(&r, &f, "develop"), serde_json::json!([]));
}

#[test]
fn a_child_of_two_open_branches_goes_into_neither() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    for b in ["feat/a", "feat/b"] {
        let wt = provision(&r, &f, b);
        commit_in(&r, &wt, &b.replace('/', "-"));
    }
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    let all = provision(&r, &f, "feat/all");
    r.git_in(&all, &["merge", "-q", "-m", "both", "feat/a", "feat/b"]);
    commit_in(&r, &all, "all.txt");
    let told = along(&r, &f, "feat/all");
    assert_eq!(told, serde_json::json!(["feat/a", "feat/b"]));
    land(&r, &f, &args(&["feat/all"]));
    assert_eq!(reqs.borrow()["feat/all"]["target"], "main");
}

#[test]
fn a_child_of_a_stack_goes_into_its_top_though_the_bottom_moved_on() {
    let f = Fakes::default();
    let (r, reqs, [a, _]) = two_high(&f);
    r.git(&["branch", "feat/c", "feat/b"]);
    let c = provision(&r, &f, "feat/c");
    commit_in(&r, &c, "c.txt");
    commit_in(&r, &a, "more.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/c"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/b", "{doc}");
}

#[test]
fn a_child_moved_onto_another_branch_by_hand_goes_into_that_one() {
    // Whether the new parent went on since or not.
    for on in [false, true] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        let b = provision(&r, &f, "feat/b");
        commit_in(&r, &b, "b.txt");
        r.git(&["branch", "feat/c", "feat/a"]);
        let top = provision(&r, &f, "feat/c");
        commit_in(&r, &top, "c.txt");
        let all = args(&["feat/a", "feat/b", "feat/c"]);
        land(&r, &f, &all);
        assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/a");
        r.git_in(&top, &["rebase", "-q", "--onto", "feat/b", "feat/a"]);
        if on {
            commit_in(&r, &b, "more.txt");
        }
        let (_, doc) = land(&r, &f, &all);
        assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/b", "{doc}");
        let own = r.git(&["log", "--format=%s", "origin/feat/b..origin/feat/c"]);
        assert_eq!(own, "c.txt", "{doc}");
    }
}

#[test]
fn a_child_stays_on_its_parent_when_it_takes_in_another_branch() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    let other = provision(&r, &f, "feat/z");
    for file in ["z1.txt", "z2.txt", "z3.txt"] {
        commit_in(&r, &other, file);
    }
    r.git_in(&b, &["merge", "-q", "--no-edit", "feat/z"]);
    land(&r, &f, &args(&["feat/a", "feat/b", "feat/z"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a");
}

#[test]
fn a_stack_whose_two_lower_branches_both_went_on_keeps_its_order() {
    let f = Fakes::default();
    let (r, reqs) = three_up(&f);
    let wt = |b: &str| r.dir.join(".git-paw/worktrees").join(b);
    for file in ["a2.txt", "a3.txt", "a4.txt"] {
        commit_in(&r, &wt("feat-a"), file);
    }
    commit_in(&r, &wt("feat-b"), "b2.txt");
    land(&r, &f, &args(&["feat/a", "feat/b", "feat/c"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a");
    assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/b");
}

#[test]
fn a_parent_that_took_in_its_child_keeps_its_own_target() {
    let f = Fakes::default();
    let (r, reqs, [a, _]) = two_high(&f);
    r.git_in(&a, &["merge", "-q", "--no-ff", "-m", "both", "feat/b"]);
    // Its own request is on record, or was forgotten.
    for forgotten in [false, true] {
        if forgotten {
            let env = r.env(&f);
            let mut rec = load(&r, &f, "feat/a");
            rec.request = None;
            rec.save(&*env.store).unwrap();
        }
        let (_, doc) = land(&r, &f, &args(&["feat/a"]));
        assert_eq!(reqs.borrow()["feat/a"]["target"], "main", "{doc}");
    }
}

#[test]
fn a_fix_for_release_cut_from_main_tells_what_it_brings() {
    let r = gated();
    let f = Fakes::default();
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let fix = "[branches.fix]\nname = \"fix/{name}\"\nbase = \"release\"\nland = \"release\"\n";
    r.config(&(config + fix));
    r.git(&["branch", "release"]);
    commit_on(&r, "main", "unreleased.txt");
    r.branch("fix/r", "r.txt", "r\n");
    commit_on(&r, "main", "since.txt");
    assert_eq!(along(&r, &f, "fix/r"), serde_json::json!(["main"]));
    // What it brings isn't told again of one built on it.
    r.git(&["branch", "fix/top", "fix/r"]);
    commit_on(&r, "fix/top", "top.txt");
    let both = LandArgs {
        dry_run: true,
        ..args(&["fix/r", "fix/top"])
    };
    let (_, doc) = land(&r, &f, &both);
    let top = &doc["plan"]["items"][1];
    assert_eq!(top["branch"], "fix/top", "{doc}");
    assert_eq!(top["carries"], serde_json::json!([]), "{doc}");
    // One cut from its own target brings nothing.
    r.git(&["branch", "fix/s", "release"]);
    commit_on(&r, "fix/s", "s.txt");
    assert_eq!(along(&r, &f, "fix/s"), serde_json::json!([]));
}

#[test]
fn status_says_a_child_waits_for_its_held_parent() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    std::fs::write(a.join("a.txt"), "not committed\n").unwrap();
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    let next = row_of(&r, &f, "feat/b")["next"].clone();
    assert_eq!(next, "waits for feat/a, which is held");
    // Its own hold comes first, and nothing waits once it landed by name.
    std::fs::write(b.join("b.txt"), "not committed\n").unwrap();
    land(&r, &f, &args(&["feat/b"]));
    let next = row_of(&r, &f, "feat/b")["next"].to_string();
    assert!(next.contains("settle what the hold names"), "{next}");
    r.git_in(&b, &["checkout", "-q", "b.txt"]);
    land(&r, &f, &args(&["feat/b"]));
    let next = row_of(&r, &f, "feat/b")["next"].to_string();
    assert!(next.contains("git paw clean feat/b"), "{next}");
}

#[test]
fn a_branch_published_by_hand_is_still_followed_once_git_paw_pushed_it() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    for b in ["feat/a", "feat/b"] {
        r.branch(b, &b.replace('/', "-"), "a\n");
        let how: &[&str] = if b == "feat/a" { &[] } else { &["-u"] };
        r.git(&[&["push", "-q"], how, &["origin", b]].concat());
        let id = if b == "feat/a" { "7" } else { "8" };
        let theirs = serde_json::json!({
            "id": id, "url": format!("https://host/{id}"), "state": "open",
            "target": "main", "head": r.git(&["rev-parse", b]).trim(), "author": null
        });
        reqs.borrow_mut().insert(b.into(), theirs);
        land(&r, &f, &args(&[b]));
        commit_on(&r, b, "more.txt");
        land(&r, &f, &args(&[b]));
        squash_merge(&r, &reqs, b);
    }
    // One that followed its remote copy before may be somebody else's.
    let next = row_of(&r, &f, "feat/b")["next"].to_string();
    assert!(next.contains("land feat/b (records"), "{next}");
    let next = row_of(&r, &f, "feat/a")["next"].to_string();
    assert!(next.contains("land (records"), "{next}");
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["landed"], "{doc}");
}

#[test]
fn status_says_when_a_request_still_has_to_move() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    edit(&reqs, "feat/a", "state", "closed".into());
    clean_named(&r, &f, &["feat/a"]);
    let next = row_of(&r, &f, "feat/b")["next"].clone();
    assert_eq!(next, "git paw land feat/b (moves its request to main)");
}

#[test]
fn clean_names_the_worktree_of_a_branch_renamed_since() {
    let r = gated();
    let f = Fakes::default();
    let wt = provision(&r, &f, "feat/old");
    r.git(&["branch", "-m", "feat/old", "feat/new"]);
    commit_in(&r, &wt, "a.txt");
    land(&r, &f, &args(&["feat/new"]));
    let (_, doc) = clean(&r, &f);
    let told = doc.to_string();
    assert!(told.contains("git worktree remove"), "{told}");
    assert!(told.contains("feat-old"), "{told}");
    // The main checkout is no worktree to remove.
    r.git(&["switch", "-q", "-c", "feat/here"]);
    commit_in(&r, &r.dir, "here.txt");
    land(&r, &f, &args(&["feat/here"]));
    let (_, doc) = clean_named(&r, &f, &["feat/here"]);
    let told = doc.to_string();
    assert!(told.contains("git branch -D feat/here"), "{told}");
    assert!(!told.contains("worktree remove"), "{told}");
}

#[test]
fn a_parents_name_used_before_is_not_taken_as_merged() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    // A colleague uses a name again whose request merged long ago.
    let theirs = push_elsewhere(&r, "main", "base.txt");
    r.git_in(
        &elsewhere(&r),
        &[
            "push",
            "-q",
            "origin",
            &format!("{theirs}:refs/heads/feat/a"),
        ],
    );
    push_elsewhere(&r, "feat/a", "a.txt");
    r.git(&["fetch", "-q", "origin"]);
    let b = provision(&r, &f, "feat/b");
    r.git_in(&b, &["merge", "-q", "--ff-only", "origin/feat/a"]);
    commit_in(&r, &b, "b.txt");
    land(&r, &f, &args(&["feat/b"]));
    let mut old = reqs.borrow()["feat/b"].clone();
    (old["id"], old["head"]) = ("70".into(), "7".repeat(40).into());
    old["state"] = "merged".into();
    reqs.borrow_mut().insert("feat/a".into(), old);
    edit(&reqs, "feat/b", "target", "feat/a".into());
    commit_in(&r, &b, "more.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
}

#[test]
fn a_child_first_landed_after_its_parent_leaves_its_commits_out() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "same.txt", "1\n");
    put(&r, &a, "same.txt", "2\n");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    clean(&r, &f);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    assert_eq!(
        r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]),
        "b.txt"
    );
}

#[test]
fn a_child_landed_alone_goes_into_the_nearest_of_two_parents() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    r.git(&["branch", "feat/c", "feat/b"]);
    let top = provision(&r, &f, "feat/c");
    commit_in(&r, &top, "c.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/c"]));
    assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/b", "{doc}");
}

#[test]
fn a_target_named_for_a_child_wins_over_its_parents_request() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:staging"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    let onto = LandArgs {
        into: Some("staging".into()),
        ..args(&["feat/b"])
    };
    let (_, doc) = land(&r, &f, &onto);
    assert_eq!(reqs.borrow()["feat/b"]["target"], "staging", "{doc}");
}

#[test]
fn a_branch_that_dropped_the_shared_commit_is_no_parent() {
    // The commit both had was taken out of a since.
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    commit_in(&r, &a, "x.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    r.git_in(&a, &["reset", "-q", "--hard", "main"]);
    commit_in(&r, &a, "other.txt");
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!([]));
}

#[test]
fn a_fix_started_from_develop_tells_so_once_develop_moved_on() {
    let r = gated();
    let f = Fakes::default();
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let on = "[branches.feature]\nland = \"develop\"";
    r.config(&config.replace("[branches.feature]", on));
    r.git(&["branch", "develop"]);
    for b in ["feat/one", "feat/two"] {
        r.branch(b, &b.replace('/', "-"), "x\n");
        land(&r, &f, &args(&[b]));
        if b == "feat/one" {
            r.git(&["branch", "fix/r", "develop"]);
            commit_on(&r, "fix/r", "r.txt");
        }
        r.git(&["branch", "-D", b]);
        assert_eq!(along(&r, &f, "fix/r"), serde_json::json!(["develop"]));
    }
    // A release of `develop` itself takes along only its own.
    assert_eq!(along(&r, &f, "develop"), serde_json::json!([]));
}

#[test]
fn a_child_keeps_what_its_parent_landed_only_on_another_branch() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:staging"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let onto = LandArgs {
        into: Some("staging".into()),
        ..args(&["feat/a"])
    };
    land(&r, &f, &onto);
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    merge_there(&r, "feat/a", "staging", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    land(&r, &f, &onto);
    push_elsewhere(&r, "main", "since.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    let sent = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
    assert_eq!(sent, "b.txt\na.txt", "{doc}");
}

#[test]
fn status_names_a_branch_whose_request_a_colleague_opened() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/mine", "m.txt", "m\n");
    land(&r, &f, &args(&["feat/mine"]));
    edit(&reqs, "feat/mine", "author", "me".into());
    land(&r, &f, &args(&["feat/mine"]));
    let x = provision(&r, &f, "feat/x");
    commit_in(&r, &x, "x.txt");
    r.git(&["push", "-q", "origin", "feat/x"]);
    let mut anns = reqs.borrow()["feat/mine"].clone();
    (anns["id"], anns["author"]) = ("9".into(), "ann".into());
    anns["head"] = r.tip("feat/x").into();
    reqs.borrow_mut().insert("feat/x".into(), anns);
    land(&r, &f, &args(&["feat/x"]));
    squash_merge(&r, &reqs, "feat/x");
    let next = row_of(&r, &f, "feat/x")["next"].to_string();
    assert!(next.contains("land feat/x (records"), "{next}");
}

#[test]
fn a_child_shown_alone_or_left_behind_waits_for_its_held_parent_too() {
    for host in [false, true] {
        let f = Fakes::default();
        let r = if host { host_repo(&f).0 } else { gated() };
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        r.git(&["branch", "feat/b", "feat/a"]);
        let b = provision(&r, &f, "feat/b");
        commit_in(&r, &b, "b.txt");
        commit_in(&r, &a, "more.txt");
        std::fs::write(a.join("a.txt"), "not committed\n").unwrap();
        land(&r, &f, &args(&["feat/a", "feat/b"]));
        let waits = "waits for feat/a, which is held";
        assert_eq!(row_of(&r, &f, "feat/b")["next"], waits, "{host}");
        let waiting = row_of(&r, &f, "feat/a")["waiting"].clone();
        assert_eq!(waiting, serde_json::json!(["feat/b"]), "{host}");
        let alone = crate::app::status::board(&r.env(&f), Some("feat/b")).unwrap();
        assert_eq!(alone[0].next, waits, "{host}");
    }
}

#[test]
fn a_second_clones_status_moves_no_request() {
    let f = Fakes::default();
    let (r, _reqs) = three_up(&f);
    as_new_here(&r, &f, &["feat/a", "feat/b", "feat/c"]);
    let next = row_of(&r, &f, "feat/b")["next"].to_string();
    assert!(!next.contains("moves its request"), "{next}");
}

#[test]
fn work_reverted_since_it_landed_is_told_of_when_it_stays_out() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    commit_in(&r, &a, "a2.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["branch", "feat/again", "feat/a"]);
    commit_on(&r, "feat/again", "fix.txt");
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    let dry = LandArgs {
        dry_run: true,
        ..args(&["feat/again"])
    };
    let left_out = |r: &Repo| land(r, &f, &dry).1["plan"]["items"][0]["leaves_out"].clone();
    assert_eq!(left_out(&r), serde_json::json!([]), "main has it");
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
    let landed = r.tip("origin/main");
    put(&r, &other, "a.txt", "changed since\n");
    r.git_in(&other, &["push", "-q", "origin", "main"]);
    assert_eq!(left_out(&r), serde_json::json!([]), "main changed it");
    r.git_in(&other, &["reset", "-q", "--hard", &landed]);
    r.git_in(&other, &["push", "-q", "--force", "origin", "main"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git_in(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
    r.git_in(&other, &["revert", "--no-edit", "HEAD"]);
    r.git_in(&other, &["push", "-q", "origin", "main"]);
    assert_eq!(left_out(&r), serde_json::json!(["feat/a"]));
    // Told of once.
    assert!(land(&r, &f, &dry).1["plan"]["items"][0]["drops"].is_null());
}

#[test]
fn a_fix_cut_from_the_remotes_main_tells_so_though_local_main_is_behind() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let fix = "[branches.fix]\nname = \"fix/{name}\"\nbase = \"release\"\nland = \"release\"\n";
    r.config(&(config + fix));
    r.git(&["push", "-q", "origin", "main", "main:release"]);
    push_elsewhere(&r, "main", "unreleased.txt");
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "--no-track", "fix/r", "origin/main"]);
    commit_on(&r, "fix/r", "r.txt");
    assert_eq!(along(&r, &f, "fix/r"), serde_json::json!(["main"]));
}

#[test]
fn a_child_waits_for_a_held_parent_that_was_tried_on_staging() {
    let r = gated();
    let f = Fakes::default();
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let trial = "[branches.trial]\nname = \"trial/{name}\"\nland = \"staging\"\n";
    r.config(&(config + trial));
    r.git(&["branch", "staging"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let onto = LandArgs {
        into: Some("staging".into()),
        ..args(&["feat/a"])
    };
    land(&r, &f, &onto);
    // What was tried there is still the branch's own.
    assert_eq!(along(&r, &f, "feat/a"), serde_json::json!([]));
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    commit_in(&r, &a, "more.txt");
    std::fs::write(a.join("a.txt"), "not committed\n").unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["held", "held"], "{doc}");
}

#[test]
fn a_release_of_develop_names_no_release_cut_from_it() {
    let r = gated();
    let f = Fakes::default();
    to_develop(&r, false);
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let fix = "[branches.fix]\nname = \"fix/{name}\"\nbase = \"release\"\nland = \"release\"\n";
    r.config(&(config + fix));
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["branch", "release", "develop"]);
    assert_eq!(along(&r, &f, "develop"), serde_json::json!([]));
    // Held itself, it holds up no feature that lands on it.
    r.git(&["branch", "feat/x", "develop"]);
    commit_on(&r, "feat/x", "x.txt");
    commit_on(&r, "main", "hotfix.txt");
    let (_, doc) = land(&r, &f, &args(&["develop"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    let next = row_of(&r, &f, "feat/x")["next"].clone();
    assert_eq!(next, "git paw land feat/x");
}

#[test]
fn a_child_goes_into_its_parent_though_release_has_the_parents_first_work() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let fix = "[branches.fix]\nname = \"fix/{name}\"\nbase = \"release\"\nland = \"release\"\n";
    r.config(&(config + fix));
    r.git(&["push", "-q", "origin", "main", "main:release"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    merge_unseen(&r, "feat/a", "release", "--no-ff");
    commit_in(&r, &a, "more.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["pushed", "requested"], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
}

#[test]
fn a_merge_main_got_since_an_older_landing_holds_no_new_branch() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    merge_there(&r, "feat/a", "main", "--no-ff");
    edit(&reqs, "feat/a", "state", "merged".into());
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    // A colleague's branch resolved a conflict with main by a merge, and is merged.
    let other = elsewhere(&r);
    r.git_in(&other, &["fetch", "-q", "origin"]);
    r.git_in(&other, &["checkout", "-q", "-B", "col", "origin/main"]);
    put(&r, &other, "same.txt", "theirs\n");
    r.git_in(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
    put(&r, &other, "same.txt", "ours\n");
    r.git_in(
        &other,
        &["merge", "-q", "--no-ff", "--no-commit", "-X", "ours", "col"],
    );
    std::fs::write(other.join("same.txt"), "both\n").unwrap();
    r.git_in(&other, &["add", "same.txt"]);
    r.git_in(&other, &["commit", "-q", "-m", "resolved"]);
    r.git_in(&other, &["push", "-q", "origin", "main"]);
    r.git(&["fetch", "-q", "origin"]);
    let b = provision(&r, &f, "feat/b");
    r.git_in(&b, &["merge", "-q", "--ff-only", "origin/main"]);
    commit_in(&r, &b, "b.txt");
    push_elsewhere(&r, "main", "since.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
}

#[test]
fn the_top_of_a_stack_stays_when_the_middle_is_reworded() {
    let f = Fakes::default();
    let (r, reqs) = three_up(&f);
    let wt = |b: &str| r.dir.join(".git-paw/worktrees").join(b);
    commit_in(&r, &wt("feat-a"), "a2.txt");
    r.git_in(
        &wt("feat-b"),
        &["commit", "-q", "--amend", "-m", "b, reworded"],
    );
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b", "feat/c"]));
    assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/b", "{doc}");
}

#[test]
fn a_child_that_took_in_another_branch_stays_on_a_parent_that_went_on() {
    let f = Fakes::default();
    let (r, reqs, [a, b]) = two_high(&f);
    let other = provision(&r, &f, "feat/z");
    for file in ["z1.txt", "z2.txt", "z3.txt"] {
        commit_in(&r, &other, file);
    }
    r.git_in(&b, &["merge", "-q", "--no-edit", "feat/z"]);
    commit_in(&r, &a, "more.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b", "feat/z"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
}

#[test]
fn a_child_of_two_branches_that_both_went_on_names_both() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    let all = provision(&r, &f, "feat/all");
    r.git_in(&all, &["merge", "-q", "-m", "both", "feat/a", "feat/b"]);
    commit_in(&r, &all, "all.txt");
    commit_in(&r, &a, "a2.txt");
    commit_in(&r, &b, "b2.txt");
    assert_eq!(
        along(&r, &f, "feat/all"),
        serde_json::json!(["feat/a", "feat/b"])
    );
}

/// `feat/b` on `feat/a`, and `feat/a` rebased since.
fn rebased_under(r: &Repo, f: &Fakes) -> std::path::PathBuf {
    let a = provision(r, f, "feat/a");
    commit_in(r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(r, f, "feat/b");
    commit_in(r, &b, "b.txt");
    commit_on(r, "main", "since.txt");
    r.git_in(&a, &["rebase", "-q", "main"]);
    a
}

#[test]
fn a_child_of_a_held_parent_rebased_since_is_held_too() {
    let r = gated();
    let f = Fakes::default();
    let a = rebased_under(&r, &f);
    std::fs::write(a.join("a.txt"), "not committed\n").unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["held", "held"], "{doc}");
    r.git_in(&a, &["checkout", "-q", "--", "."]);
    // A landing git-paw took back changes nothing in that.
    let tip = r.tip("feat/a");
    commit_on(&r, "main", "more.txt");
    r.git_in(&a, &["rebase", "-q", "main"]);
    r.git_in(&a, &["reset", "-q", "--keep", &tip]);
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!(["feat/a"]));
    let (_, doc) = land(&r, &f, &args(&["feat/b", "feat/a"]));
    assert_eq!(results(&doc), ["landed", "landed"], "{doc}");
    assert_eq!(doc["outcomes"][0]["branch"], "feat/a", "{doc}");
}

#[test]
fn a_commit_dropped_from_a_branch_makes_it_no_parent() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "for-b.txt");
    let start = r.tip("main");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_in(&r, &a, "a.txt");
    // `a` keeps only its last commit; `b` has the other.
    r.git_in(&a, &["rebase", "-q", "--onto", &start, "HEAD~1"]);
    commit_on(&r, "feat/b", "b.txt");
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!([]));
}

#[test]
fn a_child_goes_into_a_parent_that_landing_rebased() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    push_elsewhere(&r, "main", "since.txt");
    land(&r, &f, &args(&["feat/a"]));
    let next = row_of(&r, &f, "feat/b")["next"].to_string();
    assert!(next.contains("built on feat/a"), "{next}");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/feat/a..origin/feat/b"]);
    assert_eq!(own.lines().count(), 1, "{own}");
}

#[test]
fn clean_keeps_work_whose_target_is_gone_without_landing() {
    for (onward, kept) in [
        (None, true),
        (Some("--squash"), false),
        (Some("--no-ff"), false),
    ] {
        for recorded in [false, true] {
            let f = Fakes::default();
            let (r, reqs) = host_repo(&f);
            r.git(&["push", "-q", "origin", "main:epic"]);
            let a = provision(&r, &f, "feat/a");
            commit_in(&r, &a, "a.txt");
            let onto = LandArgs {
                into: Some("epic".into()),
                ..args(&["feat/a"])
            };
            land(&r, &f, &onto);
            merge_there(&r, "feat/a", "epic", "--squash");
            edit(&reqs, "feat/a", "state", "merged".into());
            if recorded {
                let (_, doc) = land(&r, &f, &args(&["feat/a"]));
                assert_eq!(results(&doc), ["landed"], "{doc}");
            }
            if let Some(how) = onward {
                push_elsewhere(&r, "epic", "epic.txt");
                merge_there(&r, "epic", "main", how);
            } else {
                // `epic` was to land, and never did.
                let mut epic = BranchRec::load(&*r.env(&f).store, "epic").unwrap();
                epic.target = Some("main".into());
                epic.save(&*r.env(&f).store).unwrap();
            }
            if onward == Some("--no-ff") {
                let other = elsewhere(&r);
                r.git_in(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
                put(&r, &other, "a.txt", "changed since\n");
                r.git_in(&other, &["push", "-q", "origin", "main"]);
            }
            r.git_in(
                &elsewhere(&r),
                &["push", "-q", "origin", "--delete", "epic"],
            );
            let (_, doc) = clean(&r, &f);
            let there = r.git(&["branch", "--list", "feat/a"]);
            assert_eq!(
                !there.trim().is_empty(),
                kept,
                "{recorded} {onward:?} {doc}"
            );
            if kept {
                assert!(doc.to_string().contains("epic, which is gone"), "{doc}");
                assert_eq!(row_of(&r, &f, "feat/a")["landed"], false);
                assert!(!doc.to_string().contains("couldn't be read"), "{doc}");
                let named = crate::args::CleanArgs {
                    branches: vec!["feat/a".into()],
                    ..crate::args::CleanArgs::default()
                };
                let mut out = json().0;
                let exit = crate::app::clean::run(&r.env(&f), &named, &mut out).unwrap();
                assert_eq!(exit, Exit::Done);
                assert!(!a.exists(), "given up");
                assert!(!r.git(&["branch", "--list", "feat/a"]).trim().is_empty());
            }
        }
    }
}

#[test]
fn a_request_found_on_the_host_stays_where_into_put_it() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:staging"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    edit(&reqs, "feat/a", "target", "staging".into());
    let onto = LandArgs {
        into: Some("staging".into()),
        ..args(&["feat/a"])
    };
    let (_, doc) = land(&r, &f, &onto);
    assert_eq!(results(&doc), ["up_to_date"], "{doc}");
    land(&r, &f, &args(&["feat/a"]));
    assert_eq!(reqs.borrow()["feat/a"]["target"], "staging");
}

#[test]
fn a_hold_ends_once_the_target_has_the_work() {
    let r = gated();
    let f = Fakes::default();
    to_develop(&r, false);
    commit_on(&r, "develop", "d.txt");
    commit_on(&r, "main", "hotfix.txt");
    let (_, doc) = land(&r, &f, &args(&["develop"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert!(!row_of(&r, &f, "develop")["hold"].is_null());
    r.git(&["merge", "-q", "--no-edit", "develop"]);
    assert!(row_of(&r, &f, "develop")["hold"].is_null());
}

#[test]
fn a_fix_rebased_onto_release_brings_only_its_own_commits_to_main() {
    let r = gated();
    let f = Fakes::default();
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let fix = "[branches.fix]\nname = \"fix/{name}\"\nbase = \"release\"\nland = \"release\"\n";
    r.config(&(config + fix));
    r.git(&["branch", "release"]);
    let wt = provision(&r, &f, "fix/r");
    commit_in(&r, &wt, "one.txt");
    commit_in(&r, &wt, "two.txt");
    r.git(&["checkout", "-q", "release"]);
    r.write("since.txt", "since\n");
    r.commit_all("since");
    r.git(&["checkout", "-q", "main"]);
    let (_, doc) = land(&r, &f, &args(&["fix/r"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    r.git(&["merge", "-q", "--ff-only", "release~2"]);
    let onto = LandArgs {
        into: Some("main".into()),
        dry_run: true,
        ..args(&["fix/r"])
    };
    let (_, doc) = land(&r, &f, &onto);
    assert_eq!(doc["plan"]["items"][0]["carries"], serde_json::json!([]));
}

#[test]
fn a_rebased_branch_is_only_the_parent_of_what_was_made_on_it() {
    let r = gated();
    let f = Fakes::default();
    rebased_under(&r, &f);
    let none = serde_json::json!([]);
    // One started beside it, and one started from the same branch as another.
    r.git(&["branch", "feat/x", "main~1"]);
    commit_on(&r, "feat/x", "x.txt");
    assert_eq!(along(&r, &f, "feat/x"), none);
    r.git(&["branch", "feat/q", "main~1"]);
    commit_on(&r, "feat/q", "q.txt");
    for b in ["feat/one", "feat/two"] {
        r.git(&["branch", b, "feat/q"]);
        commit_on(&r, b, &b.replace('/', "-"));
    }
    r.git(&["checkout", "-q", "feat/two"]);
    r.git(&["rebase", "-q", "main"]);
    r.git(&["checkout", "-q", "main"]);
    assert_eq!(along(&r, &f, "feat/one"), serde_json::json!(["feat/q"]));
    // Work moved to a branch of its own by a reset.
    let c = provision(&r, &f, "feat/c");
    commit_in(&r, &c, "moved.txt");
    r.git(&["branch", "feat/d", "feat/c"]);
    r.git_in(&c, &["reset", "-q", "--hard", "HEAD~1"]);
    commit_in(&r, &c, "c.txt");
    commit_on(&r, "main", "newer.txt");
    r.git_in(&c, &["rebase", "-q", "main"]);
    assert_eq!(along(&r, &f, "feat/d"), none);
}

#[test]
fn what_a_release_branch_has_makes_no_branch_a_parent() {
    let r = gated();
    let f = Fakes::default();
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let to = |b: &str, t: &str| {
        format!("[branches.{b}]\nname = \"{b}/{{name}}\"\nbase = \"{t}\"\nland = \"{t}\"\n")
    };
    r.config(&(config + &to("fix", "release") + &to("dev", "develop")));
    for (target, b) in [("release", "feat/a"), ("develop", "dev/a")] {
        r.git(&["branch", target]);
        r.git(&["branch", b]);
        commit_on(&r, b, &b.replace('/', "-"));
        r.git(&["checkout", "-q", target]);
        r.git(&["merge", "-q", "--no-ff", "--no-edit", b]);
        r.git(&["checkout", "-q", "main"]);
        commit_on(&r, b, &format!("{target}-more"));
    }
    r.git(&["branch", "fix/r", "release"]);
    commit_on(&r, "fix/r", "r.txt");
    assert_eq!(along(&r, &f, "fix/r"), serde_json::json!([]));
    r.git(&["branch", "feat/early", "develop"]);
    commit_on(&r, "feat/early", "early.txt");
    assert_eq!(along(&r, &f, "feat/early"), serde_json::json!(["develop"]));
    let next = |b: &str| row_of(&r, &f, b)["next"].clone();
    assert_eq!(next("feat/early"), "git paw land feat/early");
    r.git(&["branch", "feat/hot"]);
    commit_on(&r, "feat/hot", "hot.txt");
    r.git(&["merge", "-q", "--ff-only", "feat/hot"]);
    r.git(&["branch", "dev/h"]);
    commit_on(&r, "dev/h", "h.txt");
    assert_eq!(next("dev/h"), "git paw land dev/h");
}

#[test]
fn a_child_waits_for_a_held_parent_on_record_that_was_amended() {
    let f = Fakes::default();
    let (r, _reqs, [a, _]) = two_high(&f);
    std::fs::write(a.join("a.txt"), "amended\n").unwrap();
    r.git_in(&a, &["commit", "-q", "-a", "--amend", "-m", "a, again"]);
    std::fs::write(a.join("a.txt"), "not committed\n").unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    let next = row_of(&r, &f, "feat/b")["next"].clone();
    assert_eq!(next, "waits for feat/a, which is held");
}

#[test]
fn the_word_reset_in_a_commit_or_branch_name_hides_no_parent() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/reset");
    r.git_in(
        &a,
        &["commit", "-q", "--allow-empty", "-m", "Reset the password"],
    );
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/reset"]);
    commit_on(&r, "feat/b", "b.txt");
    r.git_in(&a, &["commit", "-q", "--allow-empty", "-m", "reset: more"]);
    commit_on(&r, "main", "since.txt");
    r.git_in(&a, &["rebase", "-q", "main"]);
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!(["feat/reset"]));
}

#[test]
fn the_plan_says_work_stays_out_only_when_it_does() {
    let none = serde_json::json!([]);
    let told = |doc: &serde_json::Value| doc["plan"]["items"][0]["leaves_out"].clone();
    for (how, more, stays_out) in [
        ("revert", true, true),
        ("revert", false, false),
        ("reset", true, false),
        ("reset", false, false),
    ] {
        let r = gated();
        let f = Fakes::default();
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        r.git(&["branch", "feat/again", "feat/a"]);
        if more {
            commit_on(&r, "feat/again", "fix.txt");
        }
        commit_on(&r, "main", "since.txt");
        land(&r, &f, &args(&["feat/a"]));
        if how == "revert" {
            r.git(&["revert", "--no-edit", "HEAD"]);
        } else {
            r.git(&["reset", "-q", "--hard", "HEAD~1"]);
        }
        let (_, doc) = land(&r, &f, &args(&["feat/again"]));
        assert_eq!(results(&doc), ["landed"], "{how} {more} {doc}");
        assert_eq!(told(&doc) != none, stays_out, "{how} {more} {doc}");
        assert_eq!(!r.dir.join("a.txt").exists(), stays_out, "{how} {more}");
    }
    // The same in host mode, for a branch with nothing of its own.
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["branch", "feat/again", "feat/a"]);
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
    r.git_in(&other, &["revert", "--no-edit", "HEAD"]);
    r.git_in(&other, &["push", "-q", "origin", "main"]);
    let (_, doc) = land(&r, &f, &args(&["feat/again"]));
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/again"]);
    assert!(files.contains("a.txt"), "{doc}");
    assert_eq!(told(&doc), none, "{doc}");
}

/// `feat/a` landed, went on, and is held; `feat/b` is on its newer work.
fn went_on_and_held(r: &Repo, a: &std::path::Path) {
    commit_in(r, a, "a2.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(r, "feat/b", "b.txt");
    commit_in(r, a, "a3.txt");
    std::fs::write(a.join("a.txt"), "not committed\n").unwrap();
}

#[test]
fn a_landed_branch_that_went_on_is_a_parent_again() {
    for rebased in [false, true] {
        let r = gated();
        let f = Fakes::default();
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        r.git(&["branch", "feat/old", "feat/a"]);
        commit_on(&r, "feat/old", "old.txt");
        commit_on(&r, "main", "since.txt");
        land(&r, &f, &args(&["feat/a"]));
        went_on_and_held(&r, &a);
        if rebased {
            r.git_in(&a, &["checkout", "-q", "--", "."]);
            commit_on(&r, "main", "newer.txt");
            r.git_in(&a, &["rebase", "-q", "main"]);
            std::fs::write(a.join("a.txt"), "not committed\n").unwrap();
        }
        let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b", "feat/old"]));
        assert_eq!(results(&doc), ["held", "held", "landed"], "{doc}");
        let next = row_of(&r, &f, "feat/b")["next"].clone();
        assert_eq!(next, "waits for feat/a, which is held");
    }
}

#[test]
fn a_child_goes_into_the_second_request_of_a_landed_parent() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    went_on_and_held(&r, &a);
    // Alone it would take the new work along, and says so.
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!(["feat/a"]));
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["held", "held"], "{doc}");
    assert!(!reqs.borrow().contains_key("feat/b"), "{doc}");
    r.git_in(&a, &["checkout", "-q", "--", "."]);
    for _ in 0..2 {
        let (_, doc) = land(&r, &f, &args(&["feat/a"]));
        assert_ne!(results(&doc), ["held"], "{doc}");
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        assert_ne!(results(&doc), ["held"], "{doc}");
        assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
    }
    let own = r.git(&["log", "--format=%s", "origin/feat/a..origin/feat/b"]);
    assert_eq!(own.lines().count(), 1, "{own}");
}

#[test]
fn clean_keeps_work_in_a_target_that_landed_only_before_it() {
    for recorded in [false, true] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        r.git(&["branch", "epic"]);
        commit_on(&r, "epic", "epic.txt");
        land(&r, &f, &args(&["epic"]));
        merge_there(&r, "epic", "main", "--squash");
        edit(&reqs, "epic", "state", "merged".into());
        let (_, doc) = land(&r, &f, &args(&["epic"]));
        assert_eq!(results(&doc), ["landed"], "{doc}");
        let b = provision(&r, &f, "feat/b");
        commit_in(&r, &b, "b.txt");
        let onto = LandArgs {
            into: Some("epic".into()),
            ..args(&["feat/b"])
        };
        land(&r, &f, &onto);
        merge_there(&r, "feat/b", "epic", "--squash");
        edit(&reqs, "feat/b", "state", "merged".into());
        if recorded {
            land(&r, &f, &args(&["feat/b"]));
        }
        r.git_in(
            &elsewhere(&r),
            &["push", "-q", "origin", "--delete", "epic"],
        );
        let (_, doc) = clean(&r, &f);
        assert!(!r.git(&["branch", "--list", "feat/b"]).is_empty(), "{doc}");
    }
}

#[test]
fn a_backup_branch_is_nothing_a_branch_is_built_on() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "backup-a", "feat/a"]);
    assert_eq!(along(&r, &f, "feat/a"), serde_json::json!([]));
    assert_eq!(row_of(&r, &f, "feat/a")["next"], "git paw land feat/a");
}

#[test]
fn develop_is_not_built_on_a_feature_that_landed_on_it() {
    for host in [false, true] {
        let f = Fakes::default();
        let r = if host { host_repo(&f).0 } else { gated() };
        to_develop(&r, host);
        r.branch("feat/a", "a.txt", "a\n");
        if host {
            // Landed there before this clone followed it.
            r.git(&["checkout", "-q", "develop"]);
            r.git(&["merge", "-q", "--ff-only", "feat/a"]);
            r.git(&["push", "-q", "origin", "develop"]);
            r.git(&["checkout", "-q", "main"]);
        } else {
            land(&r, &f, &args(&["feat/a"]));
        }
        commit_on(&r, "main", "hotfix.txt");
        if host {
            r.git(&["push", "-q", "origin", "main"]);
        }
        land(&r, &f, &args(&["develop"]));
        r.git(&["checkout", "-q", "develop"]);
        r.git(&["merge", "-q", "--no-edit", "main"]);
        r.git(&["checkout", "-q", "main"]);
        let next = row_of(&r, &f, "develop")["next"].to_string();
        assert!(!next.contains("built on"), "{host} {next}");
    }
}

#[test]
fn clean_keeps_a_branch_when_the_remote_cannot_be_asked() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    to_develop(&r, true);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    merge_there(&r, "feat/a", "develop", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    land(&r, &f, &args(&["feat/a"]));
    let gone = r.tmp.path().join("gone.git");
    r.git(&["remote", "set-url", "origin", gone.to_str().unwrap()]);
    let (_, doc) = clean(&r, &f);
    assert!(doc.to_string().contains("couldn't be asked"), "{doc}");
    assert!(!r.git(&["branch", "--list", "feat/a"]).trim().is_empty());
}

#[test]
fn clean_takes_work_that_reached_its_own_target_through_a_deleted_branch() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    to_develop(&r, true);
    r.git(&["push", "-q", "origin", "develop:epic"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let onto = LandArgs {
        into: Some("epic".into()),
        ..args(&["feat/a"])
    };
    land(&r, &f, &onto);
    merge_there(&r, "feat/a", "epic", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    merge_unseen(&r, "epic", "develop", "--no-ff");
    r.git_in(
        &elsewhere(&r),
        &["push", "-q", "origin", "--delete", "epic"],
    );
    let (exit, doc) = clean(&r, &f);
    assert_eq!(exit, Exit::Done, "{doc}");
    assert!(!a.exists(), "{doc}");
}

#[test]
fn a_hold_still_shows_once_the_parents_branch_is_gone() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    commit_in(&r, &b, "b2.txt");
    std::fs::write(b.join("b.txt"), "not committed\n").unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    squash_merge(&r, &reqs, "feat/a");
    r.git_in(
        &elsewhere(&r),
        &["push", "-q", "origin", "--delete", "feat/a"],
    );
    assert!(!row_of(&r, &f, "feat/b")["hold"].is_null());
}

#[test]
fn a_commit_split_off_on_the_way_to_a_newer_main_makes_no_stack() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "login.txt");
    r.git(&["branch", "feat/login", "feat/a"]);
    commit_in(&r, &a, "billing.txt");
    r.git(&["branch", "feat/top", "feat/a"]);
    commit_on(&r, "feat/top", "top.txt");
    commit_on(&r, "main", "since.txt");
    r.git_in(&a, &["rebase", "-q", "--onto", "main", "feat/login"]);
    assert_eq!(along(&r, &f, "feat/login"), serde_json::json!([]));
    let top = along(&r, &f, "feat/top");
    assert!(top.as_array().unwrap().contains(&"feat/a".into()), "{top}");
}

#[test]
fn squashing_a_fix_in_place_still_tells_what_it_brings() {
    let r = gated();
    let f = Fakes::default();
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let fix = "[branches.fix]\nname = \"fix/{name}\"\nbase = \"release\"\nland = \"release\"\n";
    r.config(&(config + fix));
    r.git(&["branch", "release"]);
    commit_on(&r, "main", "unreleased.txt");
    let wt = provision(&r, &f, "fix/r");
    r.git_in(&wt, &["reset", "-q", "--hard", "main"]);
    commit_in(&r, &wt, "one.txt");
    r.git_in(
        &wt,
        &["commit", "-q", "--allow-empty", "-m", "fixup! one.txt"],
    );
    let squash = [
        "-c",
        "sequence.editor=true",
        "rebase",
        "-q",
        "-i",
        "--autosquash",
        "release",
    ];
    r.git_in(&wt, &squash);
    assert_eq!(along(&r, &f, "fix/r"), serde_json::json!(["main"]));
}

#[test]
fn a_parent_squashed_or_changed_in_a_rebase_stays_one() {
    for squashed in [true, false] {
        let r = gated();
        let f = Fakes::default();
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        let file = if squashed { "a2.txt" } else { "a.txt" };
        std::fs::write(a.join(file), "two\n").unwrap();
        r.git_in(&a, &["add", file]);
        r.git_in(&a, &["commit", "-q", "-m", "fixup! a.txt"]);
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        commit_on(&r, "main", "since.txt");
        if squashed {
            let squash = [
                "-c",
                "sequence.editor=true",
                "rebase",
                "-q",
                "-i",
                "--autosquash",
                "main",
            ];
            r.git_in(&a, &squash);
        } else {
            r.write("a.txt", "main's\n");
            r.commit_all("a file of main's");
            r.git_in(
                &a,
                &[
                    "-c",
                    "core.editor=true",
                    "rebase",
                    "-q",
                    "-X",
                    "theirs",
                    "main",
                ],
            );
            std::fs::write(a.join("a.txt"), "three\n").unwrap();
            r.git_in(&a, &["commit", "-q", "-a", "--amend", "--no-edit"]);
        }
        assert_eq!(
            along(&r, &f, "feat/b"),
            serde_json::json!(["feat/a"]),
            "{squashed}"
        );
    }
}

#[test]
fn work_undone_after_a_landing_that_rebased_it_is_told_of() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/again", "feat/a"]);
    commit_on(&r, "feat/again", "fix.txt");
    commit_on(&r, "main", "since.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    r.git(&["revert", "--no-edit", "HEAD"]);
    let mut dry = args(&["feat/again"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let out = doc["plan"]["items"][0]["leaves_out"].clone();
    land(&r, &f, &args(&["feat/again"]));
    assert_eq!(out, serde_json::json!(["feat/a"]));
    assert!(!r.dir.join("a.txt").exists());
}

#[test]
fn a_hold_after_into_lands_where_it_was_sent() {
    let f = Fakes::default();
    for host in [false, true] {
        let r = if host { host_repo(&f).0 } else { gated() };
        r.git(&["branch", "release"]);
        commit_on(&r, "release", "only.txt");
        if host {
            r.git(&["push", "-q", "origin", "release"]);
        }
        let x = provision(&r, &f, "feat/x");
        commit_in(&r, &x, "x.txt");
        std::fs::write(x.join("x.txt"), "not committed\n").unwrap();
        let onto = LandArgs {
            into: Some("release".into()),
            ..args(&["feat/x"])
        };
        let (_, doc) = land(&r, &f, &onto);
        assert_eq!(results(&doc), ["held"], "{doc}");
        assert_eq!(row_of(&r, &f, "feat/x")["target"], "release");
        r.git_in(&x, &["checkout", "-q", "--", "."]);
        if host {
            push_elsewhere(&r, "release", "theirs.txt");
        }
        let (_, doc) = land(&r, &f, &args(&["feat/x"]));
        let item = &doc["plan"]["items"][0];
        assert_eq!(item["target"], "release", "{doc}");
        assert_eq!(item["why"], "an earlier --into");
        if host {
            let files = r.git(&["ls-tree", "--name-only", "origin/feat/x"]);
            assert!(files.contains("theirs.txt"), "{doc}");
        }
        assert_eq!(load(&r, &f, "feat/x").into, None);
        // What comes after it lands goes where its type does.
        if !host {
            commit_in(&r, &x, "later.txt");
            let (_, doc) = land(&r, &f, &args(&["feat/x"]));
            assert_eq!(doc["plan"]["items"][0]["target"], "main", "{doc}");
        }
    }
}

#[test]
fn the_top_of_a_stack_goes_into_the_middle_though_the_bottom_went_on() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.git(&["branch", "feat/c", "feat/b"]);
    commit_on(&r, "feat/c", "c.txt");
    commit_in(&r, &a, "a2.txt");
    commit_in(&r, &a, "a3.txt");
    land(&r, &f, &args(&["feat/a", "feat/b", "feat/c"]));
    assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/b");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a");
}

#[test]
fn commits_nobody_pushed_to_a_shared_branch_are_not_pushed_there() {
    for (b, into) in [
        ("main", Some("develop")),
        ("develop", None),
        ("staging", None),
    ] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        to_develop(&r, true);
        r.git(&["branch", "staging"]);
        r.git(&["push", "-q", "origin", "staging"]);
        if b == "staging" {
            // Used by an earlier `--into`.
            let x = provision(&r, &f, "feat/x");
            commit_in(&r, &x, "x.txt");
            let tried = LandArgs {
                into: Some("staging".into()),
                ..args(&["feat/x"])
            };
            land(&r, &f, &tried);
            merge_there(&r, "feat/x", "staging", "--squash");
            edit(&reqs, "feat/x", "state", "merged".into());
            land(&r, &f, &args(&["feat/x"]));
            r.git(&["branch", "-f", "staging", "origin/staging"]);
        }
        let mut it = args(&[b]);
        it.into = into.map(Into::into);
        commit_on(&r, b, "stray.txt");
        let was = remote_tip(&r, b);
        let (_, doc) = land(&r, &f, &it);
        assert_eq!(results(&doc), ["held"], "{b} {doc}");
        assert!(doc.to_string().contains("push them yourself"), "{doc}");
        assert_eq!(remote_tip(&r, b), was, "{b}");
        r.git(&["push", "-q", "origin", b]);
        let (_, doc) = land(&r, &f, &it);
        assert_eq!(results(&doc), ["requested"], "{b} {doc}");
        // An open request takes updates, but not to a branch the config names.
        commit_on(&r, b, "again.txt");
        let (_, doc) = land(&r, &f, &it);
        let then = if b == "staging" { "pushed" } else { "held" };
        assert_eq!(results(&doc), [then], "{b} {doc}");
    }
}

#[test]
fn a_parent_that_went_on_and_was_rebased_gives_its_children_no_conflict() {
    // Landed together, the parent first, or rebased by hand.
    for (host, how) in [(true, 0), (true, 1), (true, 2), (false, 2), (false, 0)] {
        let f = Fakes::default();
        let r = if host { host_repo(&f).0 } else { gated() };
        let a = provision(&r, &f, "feat/a");
        put(&r, &a, "a.txt", "one\n");
        put(&r, &a, "a.txt", "two\n");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        commit_on(&r, "main", "since.txt");
        if host {
            r.git(&["push", "-q", "origin", "main"]);
        }
        if how == 2 {
            r.git_in(&a, &["rebase", "-q", "main"]);
        }
        put(&r, &a, "a.txt", "three\n");
        if how == 1 {
            land(&r, &f, &args(&["feat/a"]));
        }
        let both = args(&["feat/a", "feat/b"][usize::from(how == 1)..]);
        let (_, doc) = land(&r, &f, &both);
        let (on, under) = if host {
            ("origin/feat/b", "origin/feat/a..origin/feat/b")
        } else {
            ("main", "feat/a..main")
        };
        assert_eq!(r.git(&["show", &format!("{on}:a.txt")]).trim(), "three");
        let own = r.git(&["log", "--format=%s", under]);
        assert_eq!(own.trim(), "b.txt", "{host} {how} {doc}");
    }
}

#[test]
fn a_second_clone_restacks_over_a_parent_that_merged_and_is_gone() {
    for (added, tried) in [(false, false), (true, false), (true, true)] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        let a = provision(&r, &f, "feat/a");
        put(&r, &a, "a.txt", "one\n");
        put(&r, &a, "a.txt", "two\n");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        land(&r, &f, &args(&["feat/a", "feat/b"]));
        as_new_here(&r, &f, &["feat/a", "feat/b"]);
        if added {
            let tip = push_elsewhere(&r, "feat/a", "theirs.txt");
            edit(&reqs, "feat/a", "head", tip.into());
            r.git(&["fetch", "-q", "origin"]);
        }
        if tried {
            land(&r, &f, &args(&["feat/b"]));
        }
        squash_merge(&r, &reqs, "feat/a");
        delete_there(&r, "feat/a");
        edit(&reqs, "feat/b", "target", "main".into());
        let mut over = args(&["feat/b"]);
        over.rewrite_remote = true;
        over.dry_run = true;
        let (_, doc) = land(&r, &f, &over);
        let item = &doc["plan"]["items"][0];
        assert_eq!(
            item["carries"],
            serde_json::json!([]),
            "{added} {tried} {doc}"
        );
        over.dry_run = false;
        let (_, doc) = land(&r, &f, &over);
        assert_ne!(results(&doc), ["held"], "{doc}");
        let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
        assert_eq!(own.trim(), "b.txt", "{doc}");
        assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
    }
}

#[test]
fn a_new_branch_under_a_merged_ones_name_is_still_a_parent() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "old.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    delete_there(&r, "feat/a");
    r.git(&["branch", "-D", "feat/a"]);
    as_new_here(&r, &f, &["feat/a"]);
    r.branch("feat/a", "new.txt", "a\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!(["feat/a"]));
}

#[test]
fn a_clone_behind_the_remote_copy_catches_up_with_its_request() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    as_new_here(&r, &f, &["feat/a"]);
    let tip = push_elsewhere(&r, "feat/a", "theirs.txt");
    edit(&reqs, "feat/a", "head", tip.clone().into());
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_ne!(results(&doc), ["held"], "{doc}");
    assert_eq!(r.git(&["rev-parse", "feat/a"]).trim(), tip);
}

#[test]
fn work_a_merged_parent_got_since_is_still_told_of() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    as_new_here(&r, &f, &["feat/a"]);
    squash_merge(&r, &reqs, "feat/a");
    delete_there(&r, "feat/a");
    commit_in(&r, &a, "a2.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!(["feat/a"]));
}

#[test]
fn a_child_keeps_the_commit_its_parent_dropped() {
    for host in [true, false] {
        let f = Fakes::default();
        let r = if host { host_repo(&f).0 } else { gated() };
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "one.txt");
        commit_in(&r, &a, "two.txt");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        commit_on(&r, "main", "since.txt");
        if host {
            r.git(&["push", "-q", "origin", "main"]);
        }
        let without_two = "sequence.editor=sed -i.bak -e 2d";
        r.git_in(&a, &["-c", without_two, "rebase", "-q", "-i", "main"]);
        assert!(!a.join("two.txt").exists());
        commit_in(&r, &a, "three.txt");
        let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
        let on = if host { "origin/feat/b" } else { "main" };
        let files = r.git(&["ls-tree", "--name-only", on]);
        for file in ["one.txt", "two.txt", "three.txt", "b.txt"] {
            assert!(files.contains(file), "{host} {file} {doc}");
        }
    }
}

#[test]
fn a_hold_after_into_a_branch_that_is_gone_goes_where_its_type_does() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:epic"]);
    let x = provision(&r, &f, "feat/x");
    commit_in(&r, &x, "x.txt");
    std::fs::write(x.join("x.txt"), "not committed\n").unwrap();
    let onto = LandArgs {
        into: Some("epic".into()),
        ..args(&["feat/x"])
    };
    let (_, doc) = land(&r, &f, &onto);
    assert_eq!(results(&doc), ["held"], "{doc}");
    r.git_in(&x, &["checkout", "-q", "--", "."]);
    delete_there(&r, "epic");
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    assert_eq!(reqs.borrow()["feat/x"]["target"], "main");
}

#[test]
fn a_branch_that_took_another_still_pushes_to_its_own_request() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    let onto = LandArgs {
        into: Some("feat/a".into()),
        ..args(&["feat/b"])
    };
    land(&r, &f, &onto);
    merge_there(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    land(&r, &f, &args(&["feat/b"]));
    r.git_in(&a, &["merge", "-q", "--ff-only", "origin/feat/a"]);
    commit_in(&r, &a, "review.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["pushed"], "{doc}");
}

fn sent(r: &Repo, f: &Fakes, names: &[&str], into: &str) -> serde_json::Value {
    let onto = LandArgs {
        into: Some(into.into()),
        ..args(names)
    };
    land(r, f, &onto).1
}

fn held_for_release(r: &Repo, f: &Fakes, host: bool) -> std::path::PathBuf {
    r.git(&["branch", "release"]);
    commit_on(r, "release", "only.txt");
    if host {
        r.git(&["push", "-q", "origin", "release"]);
    }
    let x = provision(r, f, "feat/x");
    commit_in(r, &x, "x.txt");
    std::fs::write(x.join("x.txt"), "not committed\n").unwrap();
    let doc = sent(r, f, &["feat/x"], "release");
    assert_eq!(results(&doc), ["held"], "{doc}");
    x
}

#[test]
fn a_remembered_target_that_is_gone_is_forgotten() {
    for host in [false, true] {
        let f = Fakes::default();
        let r = if host { host_repo(&f).0 } else { gated() };
        let x = held_for_release(&r, &f, host);
        r.git_in(&x, &["checkout", "-q", "--", "."]);
        let mut dry = args(&["feat/x"]);
        dry.dry_run = true;
        dry.into = Some("main".into());
        let (_, doc) = land(&r, &f, &dry);
        assert_eq!(doc["plan"]["items"][0]["target"], "main", "{doc}");
        r.git(&["branch", "-D", "release"]);
        if host {
            r.git(&["push", "-q", "origin", ":release"]);
        }
        dry.into = None;
        let (_, doc) = land(&r, &f, &dry);
        assert_eq!(doc["plan"]["items"][0]["target"], "main", "{doc}");
        assert_eq!(row_of(&r, &f, "feat/x")["target"], "main");
    }
}

#[test]
fn only_the_branches_into_moved_remember_it() {
    let r = gated();
    let f = Fakes::default();
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let fix = "[branches.fix]\nname = \"fix/{name}\"\nbase = \"release\"\nland = \"release\"\n";
    r.config(&(config + fix));
    r.git(&["branch", "release"]);
    r.git(&["branch", "next"]);
    let a = provision(&r, &f, "feat/a");
    let b = provision(&r, &f, "fix/b");
    for (wt, file) in [(&a, "a.txt"), (&b, "b.txt")] {
        commit_in(&r, wt, file);
        std::fs::write(wt.join(file), "not committed\n").unwrap();
    }
    let doc = sent(&r, &f, &["feat/a", "fix/b"], "next");
    assert_eq!(results(&doc), ["held", "held"], "{doc}");
    for wt in [&a, &b] {
        r.git_in(wt, &["checkout", "-q", "--", "."]);
    }
    let (_, doc) = land(&r, &f, &args(&["feat/a", "fix/b"]));
    assert_eq!(doc["plan"]["items"][0]["target"], "next", "{doc}");
    assert_eq!(doc["plan"]["items"][1]["target"], "release", "{doc}");
}

#[test]
fn a_second_clone_restacks_over_two_merged_parents() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "a.txt", "one\n");
    put(&r, &a, "a.txt", "two\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    put(&r, &b, "b.txt", "one\n");
    put(&r, &b, "b.txt", "two\n");
    r.git(&["branch", "feat/c", "feat/b"]);
    commit_on(&r, "feat/c", "c.txt");
    land(&r, &f, &args(&["feat/a", "feat/b", "feat/c"]));
    squash_merge(&r, &reqs, "feat/a");
    // The host moves the request of `feat/b` to main, and merges it.
    edit(&reqs, "feat/b", "target", "main".into());
    squash_merge(&r, &reqs, "feat/b");
    delete_there(&r, "feat/a");
    delete_there(&r, "feat/b");
    edit(&reqs, "feat/c", "target", "main".into());
    as_new_here(&r, &f, &["feat/a", "feat/b", "feat/c"]);
    let mut over = args(&["feat/c"]);
    over.rewrite_remote = true;
    let (_, doc) = land(&r, &f, &over);
    assert_ne!(results(&doc), ["held"], "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/c"]);
    assert_eq!(own.trim(), "c.txt", "{doc}");
}

#[test]
fn clean_all_gives_up_a_branch_whose_target_is_gone() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:epic"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    sent(&r, &f, &["feat/a"], "epic");
    merge_there(&r, "feat/a", "epic", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    delete_there(&r, "epic");
    let all = crate::args::CleanArgs {
        all: true,
        ..crate::args::CleanArgs::default()
    };
    let mut out = json().0;
    crate::app::clean::run(&r.env(&f), &all, &mut out).unwrap();
    assert!(!a.exists());
    assert!(!r.git(&["branch", "--list", "feat/a"]).trim().is_empty());
}

#[test]
fn work_that_reached_the_default_branch_has_landed_whatever_its_type() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    to_develop(&r, true);
    r.git(&["push", "-q", "origin", "main:epic"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    sent(&r, &f, &["feat/a"], "epic");
    merge_there(&r, "feat/a", "epic", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    merge_there(&r, "epic", "main", "--no-ff");
    delete_there(&r, "epic");
    let (exit, doc) = clean(&r, &f);
    assert_eq!(exit, Exit::Done, "{doc}");
    assert!(!a.exists(), "{doc}");
}

#[test]
fn a_second_target_gets_all_of_a_branch_that_landed_elsewhere_first() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["branch", "release"]);
    commit_on(&r, "release", "only.txt");
    r.git(&["push", "-q", "origin", "release"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    commit_in(&r, &a, "three.txt");
    // Until it goes elsewhere, `status` and `land` agree on where.
    assert_eq!(row_of(&r, &f, "feat/a")["target"], "main");
    sent(&r, &f, &["feat/a"], "release");
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/a"]);
    for x in ["only.txt", "one.txt", "two.txt", "three.txt"] {
        assert!(files.contains(x), "{x} is missing: {files}");
    }
}

#[test]
fn an_amended_branch_lands_whole_again_after_a_revert() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
    r.git_in(&other, &["revert", "--no-edit", "HEAD"]);
    r.git_in(&other, &["push", "-q", "origin", "main"]);
    std::fs::write(a.join("two.txt"), "better\n").unwrap();
    r.git_in(&a, &["commit", "-q", "-a", "--amend", "--no-edit"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/a"]);
    assert!(files.contains("one.txt"), "{files} {doc}");
    assert!(files.contains("two.txt"), "{files} {doc}");
}

#[test]
fn a_rebased_parent_whose_commit_dropped_a_file_stays_one() {
    for host in [true, false] {
        let f = Fakes::default();
        let r = if host { host_repo(&f).0 } else { gated() };
        let a = provision(&r, &f, "feat/a");
        std::fs::write(a.join("debug.txt"), "x\n").unwrap();
        r.git_in(&a, &["add", "debug.txt"]);
        commit_in(&r, &a, "a.txt");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        commit_on(&r, "main", "since.txt");
        r.git_in(&a, &["rebase", "-q", "main"]);
        r.git_in(&a, &["rm", "-q", "debug.txt"]);
        r.git_in(&a, &["commit", "-q", "--amend", "--no-edit"]);
        assert_eq!(along(&r, &f, "feat/b"), serde_json::json!(["feat/a"]));
        let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
        let on = if host { "origin/feat/b" } else { "main" };
        let files = r.git(&["ls-tree", "--name-only", on]);
        assert!(files.contains("b.txt"), "{host} {doc}");
        assert!(!files.contains("debug.txt"), "{host} {files} {doc}");
    }
}

#[test]
fn a_request_put_back_after_a_failed_into_stays_there() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:release"]);
    let x = provision(&r, &f, "feat/x");
    commit_in(&r, &x, "x.txt");
    land(&r, &f, &args(&["feat/x"]));
    let mut rec = load(&r, &f, "feat/x");
    rec.into = Some("release".into());
    rec.save(&*r.env(&f).store).unwrap();
    sent(&r, &f, &["feat/x"], "main");
    assert_eq!(load(&r, &f, "feat/x").into, None);
    assert_eq!(row_of(&r, &f, "feat/x")["target"], "main");
}

#[test]
fn a_landed_branch_held_on_its_way_elsewhere_still_goes_there() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:release"]);
    let x = provision(&r, &f, "feat/x");
    commit_in(&r, &x, "x.txt");
    land(&r, &f, &args(&["feat/x"]));
    squash_merge(&r, &reqs, "feat/x");
    land(&r, &f, &args(&["feat/x"]));
    std::fs::write(x.join("x.txt"), "not committed\n").unwrap();
    let doc = sent(&r, &f, &["feat/x"], "release");
    assert_eq!(results(&doc), ["held"], "{doc}");
    r.git_in(&x, &["checkout", "-q", "--", "."]);
    let (_, doc) = clean(&r, &f);
    assert!(x.exists(), "{doc}");
    let next = row_of(&r, &f, "feat/x")["next"].clone();
    assert!(next.as_str().unwrap().contains("git paw land"), "{next}");
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(doc["plan"]["items"][0]["target"], "release", "{doc}");
    assert_ne!(results(&doc), ["held"], "{doc}");
}

#[test]
fn a_parent_updated_on_the_host_before_it_merged_is_one_again_once_it_goes_on() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    push_elsewhere(&r, "main", "since.txt");
    let other = elsewhere(&r);
    r.git_in(&other, &["fetch", "-q"]);
    r.git_in(&other, &["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    r.git_in(&other, &["merge", "-q", "--no-edit", "origin/main"]);
    r.git_in(&other, &["push", "-q", "origin", "feat/a"]);
    let tip = r.git_in(&other, &["rev-parse", "HEAD"]);
    edit(&reqs, "feat/a", "head", tip.trim().into());
    squash_merge(&r, &reqs, "feat/a");
    commit_in(&r, &a, "a2.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    commit_in(&r, &a, "a3.txt");
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!(["feat/a"]));
}

/// The host fails whenever it is asked about `branch`.
fn silent_on(f: &Fakes, branch: &str) {
    let down = |_: &[String], _: &crate::ports::RunOpts| exits(1, "HTTP 502");
    let ask = ["host", "state", branch].map(String::from).to_vec();
    let script = (ask, Rc::new(down) as crate::testing::Script);
    f.procs.0.borrow_mut().scripts.insert(0, script);
}

#[test]
fn a_child_waits_when_the_host_cannot_tell_of_a_parent_nobody_landed_here() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    as_new_here(&r, &f, &["feat/a", "feat/b"]);
    squash_merge(&r, &reqs, "feat/a");
    delete_there(&r, "feat/a");
    edit(&reqs, "feat/b", "target", "main".into());
    let was = remote_tip(&r, "feat/b");
    silent_on(&f, "feat/a");
    let mut over = args(&["feat/b"]);
    over.rewrite_remote = true;
    let (_, doc) = land(&r, &f, &over);
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert!(doc.to_string().contains("merged isn't known"), "{doc}");
    assert_eq!(remote_tip(&r, "feat/b"), was);
}

#[test]
fn clean_gives_up_nothing_while_the_host_is_silent() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    delete_there(&r, "feat/a");
    r.git(&["fetch", "-q", "--prune", "origin"]);
    silent_on(&f, "feat/b");
    let (exit, doc) = clean_named(&r, &f, &["feat/b"]);
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert!(b.exists(), "{doc}");
}

#[test]
fn a_landing_stopped_on_its_way_remembers_where_the_others_go() {
    let r = gated();
    let f = Fakes::default();
    r.git(&["branch", "release"]);
    for b in ["feat/a", "feat/b"] {
        r.branch(b, &b.replace('/', "-"), "x\n");
    }
    let on = Rc::clone(&f.procs.0);
    first(&f, "run-tests", move || {
        on.borrow_mut().signal_after = Some((0, 2));
        exits(1, "")
    });
    let onto = LandArgs {
        into: Some("release".into()),
        ..args(&["feat/a", "feat/b"])
    };
    let _ = crate::app::land::run(&r.env(&f), &onto, &mut json().0);
    assert_eq!(load(&r, &f, "feat/b").into.as_deref(), Some("release"));
}

#[test]
fn a_child_new_to_a_clone_keeps_its_parent_though_that_was_rewritten() {
    let f = Fakes::default();
    let (r, reqs, [a, b]) = two_high(&f);
    r.git(&["fetch", "-q", "origin"]);
    // Ann amends the parent and lands it again on a newer main.
    push_elsewhere(&r, "main", "since.txt");
    let other = elsewhere(&r);
    let git = |x: &[&str]| r.git_in(&other, x);
    git(&["fetch", "-q"]);
    git(&["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    let file = git(&["show", "--format=", "--name-only", "HEAD"]);
    std::fs::write(other.join(file.trim()), "better\n").unwrap();
    git(&["commit", "-q", "-a", "--amend", "--no-edit"]);
    git(&["rebase", "-q", "origin/main"]);
    git(&["push", "-q", "--force", "origin", "feat/a"]);
    let tip = git(&["rev-parse", "HEAD"]);
    edit(&reqs, "feat/a", "head", tip.trim().into());
    // Bob has only the child, which he never landed.
    as_new_here(&r, &f, &["feat/a", "feat/b"]);
    r.git(&["worktree", "remove", "--force", a.to_str().unwrap()]);
    r.git(&["branch", "-D", "feat/a"]);
    commit_in(&r, &b, "more.txt");
    let mut over = args(&["feat/b"]);
    over.rewrite_remote = true;
    let (_, doc) = land(&r, &f, &over);
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
    assert_ne!(results(&doc), ["held"], "{doc}");
    let on = format!("origin/feat/b:{}", file.trim());
    assert_eq!(r.git(&["show", &on]).trim(), "better", "{doc}");
}

#[test]
fn a_child_stays_off_a_new_branch_under_its_landed_parents_name() {
    for apart in [false, true] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        r.branch("feat/a", "a.txt", "a\n");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        land(&r, &f, &args(&["feat/a", "feat/b"]));
        squash_merge(&r, &reqs, "feat/a");
        land(&r, &f, &args(&["feat/a"]));
        r.git(&["branch", "-D", "feat/a"]);
        r.git(&["merge", "-q", "--ff-only", "origin/main"]);
        r.branch("feat/a", "unrelated.txt", "a\n");
        if apart {
            land(&r, &f, &args(&["feat/a"]));
            land(&r, &f, &args(&["feat/b"]));
        } else {
            land(&r, &f, &args(&["feat/a", "feat/b"]));
        }
        assert_eq!(reqs.borrow()["feat/b"]["target"], "main", "{apart}");
        let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
        assert_eq!(own.lines().count(), 1, "{apart} {own}");
    }
}

#[test]
fn a_child_rebased_off_its_parent_by_hand_goes_to_its_own_target() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    r.git_in(&b, &["rebase", "-q", "--onto", "main", "feat/a"]);
    assert_eq!(row_of(&r, &f, "feat/b")["target"], "main");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_ne!(results(&doc), ["held"], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main", "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
    assert_eq!(own.lines().count(), 1, "{own}");
}

#[test]
fn a_parent_whose_commits_landed_with_its_child_has_landed() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "a.txt", "one\n");
    put(&r, &a, "a.txt", "two\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    commit_on(&r, "main", "since.txt");
    land(&r, &f, &args(&["feat/b"]));
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert_eq!(clean(&r, &f).0, Exit::Done);
    assert!(!a.exists());
}

#[test]
fn what_a_landed_branch_got_since_goes_alone_where_its_work_already_is() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    to_develop(&r, true);
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "same.txt", "one\n");
    put(&r, &a, "same.txt", "two\n");
    land(&r, &f, &args(&["feat/a"]));
    merge_there(&r, "feat/a", "develop", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    land(&r, &f, &args(&["feat/a"]));
    merge_there(&r, "develop", "main", "--no-ff");
    commit_in(&r, &a, "three.txt");
    let doc = sent(&r, &f, &["feat/a"], "main");
    assert_ne!(results(&doc), ["held"], "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/a"]);
    assert_eq!(own.trim(), "three.txt", "{doc}");
}

#[test]
fn a_child_rebased_onto_its_amended_parent_or_in_place_stays_on_it() {
    for amended in [true, false] {
        let f = Fakes::default();
        let (r, _reqs, [a, b]) = two_high(&f);
        if amended {
            std::fs::write(a.join("a.txt"), "better\n").unwrap();
            r.git_in(&a, &["commit", "-q", "-a", "--amend", "--no-edit"]);
            r.git_in(&b, &["rebase", "-q", "--onto", "feat/a", "HEAD~1"]);
        } else {
            std::fs::write(b.join("b.txt"), "better\n").unwrap();
            r.git_in(&b, &["commit", "-q", "-a", "--fixup", "HEAD"]);
            let tidy = ["rebase", "-q", "-i", "--autosquash", "main"];
            r.git_in(&b, &[&["-c", "sequence.editor=true"], &tidy[..]].concat());
        }
        assert_eq!(row_of(&r, &f, "feat/b")["target"], "feat/a", "{amended}");
    }
}

#[test]
fn status_sends_what_a_branch_got_after_an_into_where_land_does() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:release"]);
    let x = provision(&r, &f, "feat/x");
    commit_in(&r, &x, "x.txt");
    sent(&r, &f, &["feat/x"], "release");
    merge_there(&r, "feat/x", "release", "--squash");
    edit(&reqs, "feat/x", "state", "merged".into());
    land(&r, &f, &args(&["feat/x"]));
    commit_in(&r, &x, "since.txt");
    assert_eq!(row_of(&r, &f, "feat/x")["target"], "main");
    let mut dry = args(&["feat/x"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(doc["plan"]["items"][0]["target"], "main", "{doc}");
}

#[test]
fn a_landed_branch_merged_by_hand_where_into_sent_it_is_done() {
    let r = gated();
    let f = Fakes::default();
    r.git(&["branch", "release"]);
    let x = provision(&r, &f, "feat/x");
    commit_in(&r, &x, "x.txt");
    land(&r, &f, &args(&["feat/x"]));
    std::fs::write(x.join("x.txt"), "not committed\n").unwrap();
    let doc = sent(&r, &f, &["feat/x"], "release");
    assert_eq!(results(&doc), ["held"], "{doc}");
    r.git_in(&x, &["checkout", "-q", "--", "."]);
    let (_, doc) = clean(&r, &f);
    assert!(x.exists(), "{doc}");
    r.git(&["branch", "-f", "release", "feat/x"]);
    let (_, doc) = clean(&r, &f);
    assert!(!x.exists(), "{doc}");
}

#[test]
fn a_commit_and_its_revert_land_though_they_change_nothing() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git_in(&a, &["revert", "--no-edit", "HEAD"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let log = r.git(&["log", "--format=%s", "main"]);
    assert!(log.contains("Revert"), "{log} {doc}");
}

// ---- A branch moved by hand, or that landed elsewhere ------------------------

#[test]
fn a_child_rebased_with_its_parents_commits_stays_on_it() {
    let plain: [&[&str]; 2] = [
        &["rebase", "-q", "origin/main"],
        &["pull", "-q", "--rebase", "origin", "main"],
    ];
    for by_hand in plain {
        let f = Fakes::default();
        let (r, reqs, [a, b]) = two_high(&f);
        push_elsewhere(&r, "main", "since.txt");
        r.git(&["fetch", "-q", "origin"]);
        r.git_in(&b, by_hand);
        assert_eq!(row_of(&r, &f, "feat/b")["target"], "feat/a");
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
        // Held for a check, the parent holds it too.
        r.git_in(&b, by_hand);
        commit_in(&r, &a, "bad.txt");
        std::fs::write(a.join("a.txt"), "not committed\n").unwrap();
        land(&r, &f, &args(&["feat/a", "feat/b"]));
        assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a");
        r.git_in(&a, &["checkout", "-q", "--", "."]);
        squash_merge(&r, &reqs, "feat/a");
        land(&r, &f, &args(&["feat/a", "feat/b"]));
        assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
        let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
        assert_eq!(own.trim(), "b.txt");
    }
}

#[test]
fn a_child_rebased_with_a_held_parents_commits_waits_in_local_mode_too() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    commit_on(&r, "main", "since.txt");
    r.git_in(&b, &["rebase", "-q", "main"]);
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!(["feat/a"]));
    std::fs::write(a.join("a.txt"), "not committed\n").unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["held"; 2], "{doc}");
    r.git_in(&a, &["checkout", "-q", "--", "."]);
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["landed"; 2], "{doc}");
    let log = r.git(&["log", "--format=%s", "main"]);
    assert_eq!(log.matches("a.txt").count(), 1, "{log}");
    // One moved off its parent leaves that behind.
    commit_in(&r, &a, "a2.txt");
    r.git(&["branch", "feat/c", "feat/a"]);
    commit_on(&r, "feat/c", "c.txt");
    commit_on(&r, "main", "more.txt");
    r.git(&["rebase", "-q", "--onto", "main", "feat/a", "feat/c"]);
    r.git(&["checkout", "-q", "main"]);
    assert_eq!(along(&r, &f, "feat/c"), serde_json::json!([]));
}

#[test]
fn a_parents_commit_git_deleted_since_stops_nothing() {
    let f = Fakes::default();
    let (r, reqs, [a, b]) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    r.git(&["fetch", "-q", "origin"]);
    r.git_in(
        &b,
        &["rebase", "-q", "--onto", "origin/main", "feat/a", "feat/b"],
    );
    r.git_in(&b, &["push", "-q", "--force", "origin", "feat/b"]);
    r.git(&["worktree", "remove", "--force", a.to_str().unwrap()]);
    r.git(&["branch", "-D", "feat/a"]);
    delete_there(&r, "feat/a");
    r.git(&["fetch", "-q", "--prune", "origin"]);
    r.git(&["reflog", "expire", "--expire=now", "--all"]);
    r.git(&["gc", "-q", "--prune=now"]);
    let was = load(&r, &f, "feat/b").parent_tip.unwrap();
    let env = r.env(&f);
    assert!(env.git.is_ancestor(&was, "main").is_err(), "it is gone");
    assert!(row_of(&r, &f, "feat/b")["next"].is_string());
    let mut dry = args(&["feat/b"]);
    dry.dry_run = true;
    assert_eq!(land(&r, &f, &dry).0, Exit::Done);
}

#[test]
fn a_landed_commit_amended_since_goes_alone() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "same.txt", "one\n");
    put(&r, &a, "same.txt", "two\n");
    commit_in(&r, &a, "last.txt");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    std::fs::write(a.join("forgotten.txt"), "x\n").unwrap();
    r.git_in(&a, &["add", "forgotten.txt"]);
    r.git_in(&a, &["commit", "-q", "--amend", "--no-edit"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/a"]);
    assert_eq!(own.trim(), "last.txt");
}

#[test]
fn work_that_landed_twice_leaves_the_other_branchs_commits_out_or_tells_of_them() {
    for main_first in [true, false] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        r.git(&["branch", "release"]);
        commit_on(&r, "release", "only.txt");
        r.git(&["push", "-q", "origin", "release"]);
        let a = provision(&r, &f, "feat/a");
        put(&r, &a, "same.txt", "one\n");
        put(&r, &a, "same.txt", "two\n");
        if main_first {
            land(&r, &f, &args(&["feat/a"]));
            squash_merge(&r, &reqs, "feat/a");
            land(&r, &f, &args(&["feat/a"]));
        }
        sent(&r, &f, &["feat/a"], "release");
        merge_there(&r, "feat/a", "release", "--squash");
        edit(&reqs, "feat/a", "state", "merged".into());
        land(&r, &f, &args(&["feat/a"]));
        put(&r, &a, "same.txt", "three\n");
        if !main_first {
            // Only the remote has it, as in a clone.
            r.git(&["branch", "-D", "release"]);
            assert_eq!(along(&r, &f, "feat/a"), serde_json::json!(["release"]));
            continue;
        }
        let (_, doc) = land(&r, &f, &args(&["feat/a"]));
        assert_eq!(results(&doc), ["requested"], "{doc}");
        let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/a"]);
        assert_eq!(own.lines().count(), 1, "{own}");
    }
}

#[test]
fn a_request_this_clone_did_not_place_stays_until_into_moves_it() {
    // `release` is level with `main`, behind it, or has a commit of its own.
    for main_first in [None, Some(true), Some(false)] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        r.git(&["push", "-q", "origin", "main:release"]);
        let x = provision(&r, &f, "feat/x");
        commit_in(&r, &x, "x.txt");
        sent(&r, &f, &["feat/x"], "release");
        match main_first {
            Some(true) => push_elsewhere(&r, "main", "since.txt"),
            Some(false) => push_elsewhere(&r, "release", "only.txt"),
            None => String::new(),
        };
        as_new_here(&r, &f, &["feat/x"]);
        commit_in(&r, &x, "more.txt");
        let mut over = args(&["feat/x"]);
        over.rewrite_remote = true;
        let (_, doc) = land(&r, &f, &over);
        assert_eq!(results(&doc), ["pushed"], "{main_first:?} {doc}");
        assert_eq!(doc["plan"]["items"][0]["target"], "release", "{doc}");
        assert_eq!(reqs.borrow()["feat/x"]["target"], "release", "{doc}");
        let doc = sent(&r, &f, &["feat/x"], "main");
        assert_eq!(reqs.borrow()["feat/x"]["target"], "main", "{doc}");
    }
}

#[test]
fn a_named_clean_gives_up_where_into_sent_a_landed_branch() {
    for host in [true, false] {
        let f = Fakes::default();
        let (r, reqs) = if host {
            let (r, reqs) = host_repo(&f);
            (r, Some(reqs))
        } else {
            (gated(), None)
        };
        r.git(&["branch", "release"]);
        if host {
            r.git(&["push", "-q", "origin", "release"]);
        }
        let x = provision(&r, &f, "feat/x");
        commit_in(&r, &x, "x.txt");
        land(&r, &f, &args(&["feat/x"]));
        if let Some(reqs) = &reqs {
            squash_merge(&r, reqs, "feat/x");
            land(&r, &f, &args(&["feat/x"]));
        }
        std::fs::write(x.join("x.txt"), "not committed\n").unwrap();
        sent(&r, &f, &["feat/x"], "release");
        r.git_in(&x, &["checkout", "-q", "--", "."]);
        clean(&r, &f);
        assert!(x.exists());
        let (_, doc) = clean_named(&r, &f, &["feat/x"]);
        assert_eq!(doc["cleaned"][0]["deleted_branch"], true, "{doc}");
    }
}

#[test]
fn a_remembered_into_with_nothing_to_push_is_settled() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:release"]);
    let x = provision(&r, &f, "feat/x");
    commit_in(&r, &x, "x.txt");
    land(&r, &f, &args(&["feat/x"]));
    let mut rec = load(&r, &f, "feat/x");
    rec.into = Some("release".into());
    rec.save(&*r.env(&f).store).unwrap();
    land(&r, &f, &args(&["feat/x"]));
    assert_eq!(reqs.borrow()["feat/x"]["target"], "release");
    assert_eq!(load(&r, &f, "feat/x").into, None);
    merge_there(&r, "feat/x", "release", "--squash");
    edit(&reqs, "feat/x", "state", "merged".into());
    let (_, doc) = clean_named(&r, &f, &["feat/x"]);
    assert_eq!(doc["cleaned"][0]["deleted_branch"], true, "{doc}");
}

#[test]
fn a_child_of_a_landed_parent_that_went_on_is_told_to_land() {
    let f = Fakes::default();
    let (r, reqs, [a, _]) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    commit_in(&r, &a, "more.txt");
    land(&r, &f, &args(&["feat/a"]));
    let row = row_of(&r, &f, "feat/b");
    assert_eq!(row["target"], "main", "{row}");
    let next = row["next"].as_str().unwrap();
    assert!(next.starts_with("git paw land feat/b"), "{next}");
    land(&r, &f, &args(&["feat/b"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
    assert_eq!(own.trim(), "b.txt");
}

#[test]
fn a_branch_given_up_is_landed_only_by_name_until_it_goes_on() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    clean_named(&r, &f, &["feat/a"]);
    let main = r.tip("main");
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(r.tip("main"), main, "{doc}");
    let why = doc["plan"]["left_out"].to_string();
    assert!(why.contains("you gave it up"), "{why}");
    let next = row_of(&r, &f, "feat/a")["next"].to_string();
    assert!(next.contains("you gave it up"), "{next}");
    // Set up again, it is followed again.
    let a = provision(&r, &f, "feat/a");
    let next = row_of(&r, &f, "feat/a")["next"].to_string();
    assert!(!next.contains("you gave it up"), "{next}");
    let mut dry = every_branch();
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(doc["plan"]["items"][0]["branch"], "feat/a", "{doc}");
    commit_in(&r, &a, "more.txt");
    clean_named(&r, &f, &["feat/a"]);
    commit_on(&r, "feat/a", "again.txt");
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["landed"], "{doc}");
}

#[test]
fn work_reverted_as_it_landed_is_told_of_until_it_is_brought_back() {
    for host in [false, true] {
        let f = Fakes::default();
        let (r, reqs) = if host {
            let (r, reqs) = host_repo(&f);
            (r, Some(reqs))
        } else {
            (gated(), None)
        };
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        land(&r, &f, &args(&["feat/a"]));
        if let Some(reqs) = &reqs {
            merge_there(&r, "feat/a", "main", "--no-ff");
            edit(reqs, "feat/a", "state", "merged".into());
            land(&r, &f, &args(&["feat/a"]));
            r.git(&["merge", "-q", "--ff-only", "origin/main"]);
        }
        let landed = r.tip("feat/a");
        let push = || {
            if host {
                r.git(&["push", "-q", "origin", "main"]);
            }
        };
        r.git(&["revert", "--no-edit", &landed]);
        push();
        commit_in(&r, &a, "fix.txt");
        let mut dry = args(&["feat/a"]);
        dry.dry_run = true;
        let (_, doc) = land(&r, &f, &dry);
        let out = |doc: &serde_json::Value| doc["plan"]["items"][0]["leaves_out"].clone();
        assert_eq!(out(&doc), serde_json::json!(["feat/a"]), "{host} {doc}");
        r.git(&["revert", "--no-edit", "HEAD"]);
        push();
        let (_, doc) = land(&r, &f, &dry);
        assert_eq!(out(&doc), serde_json::json!([]), "{host} {doc}");
    }
}

#[test]
fn a_second_clone_adds_to_a_restacked_child_without_a_rewrite() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    // Another clone restacks the child and pushes it.
    let other = elsewhere(&r);
    let git = |x: &[&str]| r.git_in(&other, x);
    git(&["fetch", "-q"]);
    git(&["checkout", "-q", "-B", "feat/b", "origin/feat/b"]);
    git(&["rebase", "-q", "--onto", "origin/main", "origin/feat/a"]);
    git(&["push", "-q", "--force", "origin", "feat/b"]);
    edit(&reqs, "feat/b", "head", remote_tip(&r, "feat/b").into());
    edit(&reqs, "feat/b", "target", "main".into());
    commit_in(&r, &b, "mine.txt");
    r.git_in(&b, &["pull", "-q", "--rebase", "origin", "feat/b"]);
    let there = remote_tip(&r, "feat/b");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    assert!(!doc.to_string().contains("force-push"), "{doc}");
    r.git(&["merge-base", "--is-ancestor", &there, "origin/feat/b"]);
    assert_eq!(load(&r, &f, "feat/b").parent, None);
}

#[test]
fn a_child_waits_while_what_its_parent_merged_into_cannot_be_fetched() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    as_new_here(&r, &f, &["feat/a", "feat/b"]);
    edit(&reqs, "feat/b", "target", "main".into());
    commit_in(&r, &b, "more.txt");
    let other = elsewhere(&r);
    r.git_in(&other, &["fetch", "-q"]);
    r.git_in(&other, &["merge", "-q", "--squash", "origin/feat/a"]);
    r.git_in(&other, &["commit", "-q", "-m", "squashed"]);
    edit(&reqs, "feat/a", "state", "merged".into());
    let merged = reqs.borrow()["feat/a"].to_string();
    // It merges while this runs, and git can't note where `main` is now.
    let lock = r.dir.join(".git/refs/remotes/origin/main.lock");
    let now = move |_: &[String], _: &crate::ports::RunOpts| {
        by_hand(&other, &["push", "-q", "origin", "HEAD:main"]);
        std::fs::write(&lock, "").unwrap();
        crate::ports::RunOutput {
            stdout: merged.clone(),
            ..exits(0, "")
        }
    };
    let ask = ["host", "state", "feat/a"].map(String::from).to_vec();
    let script = (ask, Rc::new(now) as crate::testing::Script);
    f.procs.0.borrow_mut().scripts.insert(0, script);
    let was = remote_tip(&r, "feat/b");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert!(detail(&doc, 0).contains("merged, but not fetched"), "{doc}");
    assert_eq!(remote_tip(&r, "feat/b"), was);
}

#[test]
fn a_child_moved_off_its_parent_that_went_on_stays_off() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    r.git_in(&b, &["rebase", "-q", "--onto", "main", "feat/a"]);
    commit_in(&r, &b, "more.txt");
    assert_eq!(row_of(&r, &f, "feat/b")["target"], "main");
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main", "{doc}");
}

#[test]
fn a_child_new_to_a_clone_keeps_a_commit_its_rewritten_parent_dropped() {
    let f = Fakes::default();
    let (r, reqs, [a, b]) = two_high(&f);
    r.git(&["fetch", "-q", "origin"]);
    let other = elsewhere(&r);
    let git = |x: &[&str]| r.git_in(&other, x);
    git(&["fetch", "-q"]);
    git(&["checkout", "-q", "-B", "feat/a", "origin/main"]);
    commit_in(&r, &other, "else.txt");
    git(&["push", "-q", "--force", "origin", "feat/a"]);
    let tip = git(&["rev-parse", "HEAD"]);
    edit(&reqs, "feat/a", "head", tip.trim().into());
    as_new_here(&r, &f, &["feat/a", "feat/b"]);
    r.git(&["worktree", "remove", "--force", a.to_str().unwrap()]);
    r.git(&["branch", "-D", "feat/a"]);
    commit_in(&r, &b, "more.txt");
    let mut over = args(&["feat/b"]);
    over.rewrite_remote = true;
    let (_, doc) = land(&r, &f, &over);
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
    assert!(
        files.contains("a.txt") && files.contains("more.txt"),
        "{files} {doc}"
    );
}

#[test]
fn a_copy_of_reverted_work_is_not_taken_as_there_already() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    commit_on(&r, "main", "since.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["revert", "--no-edit", "HEAD"]);
    r.git(&["branch", "-q", "feat/again", "HEAD~2"]);
    r.git(&["checkout", "-q", "feat/again"]);
    r.git(&["cherry-pick", "main~1"]);
    r.git(&[
        "commit",
        "-q",
        "--amend",
        "--no-edit",
        "--date=2020-01-01T00:00:00Z",
    ]);
    r.git(&["checkout", "-q", "main"]);
    let (_, doc) = land(&r, &f, &args(&["feat/again"]));
    assert!(!doc.to_string().contains("already has it"), "{doc}");
}

#[test]
fn the_plan_names_the_into_that_was_just_given() {
    let f = Fakes::default();
    let r = gated();
    let x = held_for_release(&r, &f, false);
    r.git_in(&x, &["checkout", "-q", "--", "."]);
    r.git(&["branch", "next"]);
    let mut dry = args(&["feat/x"]);
    dry.dry_run = true;
    dry.into = Some("next".into());
    let (_, doc) = land(&r, &f, &dry);
    assert_ne!(doc["plan"]["items"][0]["why"], "an earlier --into");
}

#[test]
fn a_parent_that_merged_elsewhere_goes_along_with_its_child() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:release"]);
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    sent(&r, &f, &["feat/a"], "release");
    merge_there(&r, "feat/a", "release", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    as_new_here(&r, &f, &["feat/a"]);
    push_elsewhere(&r, "main", "since.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
    assert!(files.contains("a.txt"), "{files} {doc}");
    assert!(files.contains("since.txt"), "{files} {doc}");
}

#[test]
fn work_that_landed_here_and_then_elsewhere_goes_whole_when_part_of_it_is_missing_here() {
    // What `main` lacks: a commit made between the two landings, merged as it
    // was or squashed; or all of it, reverted there since.
    for (how, undone) in [("--no-ff", false), ("--squash", false), ("--squash", true)] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        r.git(&["branch", "release"]);
        commit_on(&r, "release", "only.txt");
        r.git(&["push", "-q", "origin", "release"]);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "one.txt");
        land(&r, &f, &args(&["feat/a"]));
        squash_merge(&r, &reqs, "feat/a");
        land(&r, &f, &args(&["feat/a"]));
        if undone {
            let other = elsewhere(&r);
            r.git_in(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
            r.git_in(&other, &["revert", "--no-edit", "HEAD"]);
            r.git_in(&other, &["push", "-q", "origin", "main"]);
            r.git(&["fetch", "-q", "origin"]);
        } else {
            commit_in(&r, &a, "two.txt");
        }
        sent(&r, &f, &["feat/a"], "release");
        merge_there(&r, "feat/a", "release", how);
        edit(&reqs, "feat/a", "state", "merged".into());
        land(&r, &f, &args(&["feat/a"]));
        commit_in(&r, &a, "three.txt");
        let doc = sent(&r, &f, &["feat/a"], "main");
        let files = r.git(&["ls-tree", "--name-only", "origin/feat/a"]);
        let missing = if undone { "one.txt" } else { "two.txt" };
        assert!(files.contains(missing), "{how} {undone} {files} {doc}");
        assert!(files.contains("three.txt"), "{how} {undone} {files} {doc}");
    }
}

#[test]
fn only_a_branch_with_work_that_was_reverted_is_told_so() {
    let r = gated();
    let f = Fakes::default();
    // The person's own git settings change nothing.
    r.git(&["config", "grep.patternType", "fixed"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    // Landing rebases `feat/b` over `feat/a`.
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    r.git(&["revert", "--no-edit", "HEAD"]);
    r.git(&["branch", "feat/c", "main~1"]);
    commit_on(&r, "feat/c", "c.txt");
    commit_in(&r, &a, "a2.txt");
    commit_in(&r, &b, "b2.txt");
    for (x, out) in [
        ("feat/a", None),
        ("feat/b", Some("feat/b")),
        ("feat/c", None),
    ] {
        let mut dry = args(&[x]);
        dry.dry_run = true;
        let (_, doc) = land(&r, &f, &dry);
        let told = &doc["plan"]["items"][0]["leaves_out"];
        assert_eq!(*told, serde_json::json!(Vec::from_iter(out)), "{x} {doc}");
    }
}

#[test]
fn a_reverted_merge_is_told_of_too() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    land(&r, &f, &args(&["feat/a"]));
    merge_there(&r, "feat/a", "main", "--no-ff");
    edit(&reqs, "feat/a", "state", "merged".into());
    land(&r, &f, &args(&["feat/a"]));
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
    r.git_in(&other, &["revert", "--no-edit", "-m", "1", "HEAD"]);
    r.git_in(&other, &["push", "-q", "origin", "main"]);
    r.git(&["fetch", "-q", "origin"]);
    commit_in(&r, &a, "fix.txt");
    let mut dry = args(&["feat/a"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let told = &doc["plan"]["items"][0]["leaves_out"];
    assert_eq!(*told, serde_json::json!(["feat/a"]), "{doc}");
}

#[test]
fn a_child_squashed_with_its_parents_commits_stays_on_it() {
    for interactive in [true, false] {
        let f = Fakes::default();
        let (r, reqs, [a, b]) = two_high(&f);
        let base = r.git(&["merge-base", "main", "feat/b"]);
        push_elsewhere(&r, "main", "since.txt");
        r.git(&["fetch", "-q", "origin"]);
        r.git_in(&b, &["reset", "-q", "--soft", base.trim()]);
        r.git_in(&b, &["commit", "-q", "-m", "everything for b"]);
        if interactive {
            commit_in(&r, &b, "more.txt");
        }
        r.git_in(&b, &["rebase", "-q", "origin/main"]);
        commit_in(&r, &a, "a2.txt");
        std::fs::write(a.join("a.txt"), "not committed\n").unwrap();
        let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
        assert_eq!(results(&doc), ["held"; 2], "{doc}");
        assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
    }
}

#[test]
fn a_child_new_to_a_clone_stays_on_its_squashed_parent() {
    let f = Fakes::default();
    let (r, reqs, [a, b]) = two_high(&f);
    let other = elsewhere(&r);
    let git = |x: &[&str]| r.git_in(&other, x);
    git(&["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    git(&["reset", "-q", "--soft", "origin/main"]);
    std::fs::write(other.join("a2.txt"), "more\n").unwrap();
    git(&["add", "a2.txt"]);
    git(&["commit", "-q", "-m", "one squashed commit"]);
    git(&["push", "-q", "--force", "origin", "feat/a"]);
    edit(&reqs, "feat/a", "head", remote_tip(&r, "feat/a").into());
    as_new_here(&r, &f, &["feat/a", "feat/b"]);
    r.git(&["worktree", "remove", "--force", a.to_str().unwrap()]);
    r.git(&["branch", "-D", "feat/a"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["reflog", "expire", "--expire=now", "--all"]);
    commit_in(&r, &b, "more.txt");
    let mut dry = args(&["feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(doc["plan"]["items"][0]["target"], "feat/a", "{doc}");
    land(&r, &f, &args(&["feat/b"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a");
}

#[test]
fn a_child_moved_onto_another_branch_goes_into_that_one_when_named_alone() {
    // Whether that one has a request, whether it went on since, and whether its
    // last commit is of a tool that moves the branch itself.
    let ways = [
        (true, false, false),
        (true, true, false),
        (false, false, false),
        (false, false, true),
    ];
    for (has_request, on, tool) in ways {
        let f = Fakes::default();
        let (r, reqs, [_, b]) = two_high(&f);
        let x = provision(&r, &f, "feat/x");
        commit_in(&r, &x, "x.txt");
        if has_request {
            // Its tip is one a rebase made.
            push_elsewhere(&r, "main", "since.txt");
            r.git(&["fetch", "-q", "origin"]);
            r.git_in(&x, &["rebase", "-q", "origin/main"]);
            land(&r, &f, &args(&["feat/x"]));
        }
        if tool {
            r.git_in(&x, &["checkout", "-q", "--detach"]);
            commit_in(&r, &x, "x0.txt");
            r.git_in(&x, &["update-ref", "refs/heads/feat/x", "HEAD"]);
            r.git_in(&x, &["checkout", "-q", "feat/x"]);
        }
        r.git_in(&b, &["rebase", "-q", "--onto", "feat/x", "feat/a"]);
        if on {
            commit_in(&r, &x, "x2.txt");
        }
        let to = if has_request { "feat/x" } else { "main" };
        assert_eq!(row_of(&r, &f, "feat/b")["target"], to);
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        assert_eq!(reqs.borrow()["feat/b"]["target"], to, "{doc}");
        let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
        assert!(!files.contains("a.txt"), "{files} {doc}");
        let along = &doc["plan"]["items"][0]["carries"];
        let told: &[&str] = if has_request { &[] } else { &["feat/x"] };
        assert_eq!(*along, serde_json::json!(told), "{doc}");
    }
}

#[test]
fn a_branch_put_under_a_child_is_its_parent_or_told_of() {
    for has_request in [true, false] {
        let f = Fakes::default();
        let (r, reqs, [a, b]) = two_high(&f);
        r.git(&["branch", "feat/mid", "feat/a"]);
        let mid = provision(&r, &f, "feat/mid");
        commit_in(&r, &mid, "mid.txt");
        if has_request {
            land(&r, &f, &args(&["feat/a", "feat/mid"]));
        }
        r.git_in(&b, &["rebase", "-q", "feat/mid"]);
        let to = if has_request { "feat/mid" } else { "feat/a" };
        assert_eq!(row_of(&r, &f, "feat/b")["target"], to);
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        assert_eq!(reqs.borrow()["feat/b"]["target"], to, "{doc}");
        let along = &doc["plan"]["items"][0]["carries"];
        let told: &[&str] = if has_request { &[] } else { &["feat/mid"] };
        assert_eq!(*along, serde_json::json!(told), "{doc}");
        assert!(a.exists());
    }
}

#[test]
fn a_child_another_clone_sent_on_is_pulled_first() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    // Merged into its parent after that one, with a commit made elsewhere, and
    // restacked and sent again from there.
    let other = elsewhere(&r);
    let git = |x: &[&str]| r.git_in(&other, x);
    git(&["checkout", "-q", "-B", "feat/b", "origin/feat/b"]);
    let head = commit_in(&r, &other, "b2.txt");
    git(&["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    git(&["merge", "-q", "--squash", "feat/b"]);
    git(&["commit", "-q", "-m", "b into a"]);
    git(&["push", "-q", "origin", "feat/a"]);
    git(&["checkout", "-q", "feat/b"]);
    git(&["rebase", "-q", "--onto", "origin/main", "HEAD~2"]);
    git(&["push", "-q", "--force", "origin", "feat/b"]);
    edit(&reqs, "feat/b", "state", "merged".into());
    edit(&reqs, "feat/b", "head", head.trim().into());
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    let says = detail(&doc, 1);
    assert!(says.contains("git pull --rebase origin feat/b"), "{doc}");
    r.git_in(&b, &["pull", "-q", "--rebase", "origin", "feat/b"]);
    // The request opened from there is its own from then on.
    let mut rec = load(&r, &f, "feat/b");
    rec.request = None;
    rec.save(&*r.env(&f).store).unwrap();
    edit(&reqs, "feat/b", "state", "open".into());
    edit(&reqs, "feat/b", "target", "main".into());
    edit(&reqs, "feat/b", "head", remote_tip(&r, "feat/b").into());
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_ne!(results(&doc), ["held"], "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/main..feat/b"]);
    assert_eq!(own.lines().count(), 2, "{own} {doc}");
}

#[test]
fn a_child_that_merged_the_target_leaves_its_landed_parents_commits_out() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    r.git(&["fetch", "-q", "origin"]);
    r.git_in(&b, &["merge", "-q", "--no-edit", "origin/main"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let own = r.git(&[
        "log",
        "--no-merges",
        "--format=%s",
        "origin/main..origin/feat/b",
    ]);
    assert_eq!(own.trim(), "b.txt", "{doc}");
}

#[test]
fn a_second_clone_adds_to_a_child_moved_onto_its_parents_new_commits() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    let other = elsewhere(&r);
    let git = |x: &[&str]| r.git_in(&other, x);
    git(&["fetch", "-q"]);
    git(&["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    let was = git(&["rev-parse", "HEAD"]);
    git(&["commit", "-q", "--amend", "-m", "reworded"]);
    git(&["push", "-q", "--force", "origin", "feat/a"]);
    git(&["checkout", "-q", "-B", "feat/b", "origin/feat/b"]);
    git(&["rebase", "-q", "--onto", "feat/a", was.trim()]);
    git(&["push", "-q", "--force", "origin", "feat/b"]);
    for x in ["feat/a", "feat/b"] {
        edit(&reqs, x, "head", remote_tip(&r, x).into());
    }
    commit_in(&r, &b, "mine.txt");
    r.git_in(&b, &["pull", "-q", "--rebase", "origin", "feat/b"]);
    let there = remote_tip(&r, "feat/b");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    r.git(&["merge-base", "--is-ancestor", &there, "origin/feat/b"]);
}

#[test]
fn cleaning_landed_work_is_no_giving_up_and_settles_where_it_goes() {
    let r = gated();
    let f = Fakes::default();
    r.git(&["branch", "release"]);
    r.branch("feat/x", "x.txt", "x\n");
    let x = provision(&r, &f, "feat/x");
    land(&r, &f, &args(&["feat/x"]));
    std::fs::write(x.join("x.txt"), "not committed\n").unwrap();
    sent(&r, &f, &["feat/x"], "release");
    r.git_in(&x, &["checkout", "-q", "--", "."]);
    clean_named(&r, &f, &["feat/x"]);
    assert!(exists(&r, "feat/x"), "git-paw didn't make it");
    let given_up = GivenUp::load(&*r.env(&f).store).unwrap();
    assert!(given_up.tips.is_empty());
    commit_on(&r, "feat/x", "more.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(doc["plan"]["items"][0]["target"], "main", "{doc}");
}

#[test]
fn a_child_in_a_fresh_clone_stays_on_its_rebased_parent() {
    let f = Fakes::default();
    let (r, reqs, [a, b]) = two_high(&f);
    push_elsewhere(&r, "main", "since.txt");
    let other = elsewhere(&r);
    let git = |x: &[&str]| r.git_in(&other, x);
    git(&["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    git(&["rebase", "-q", "origin/main"]);
    git(&["push", "-q", "--force", "origin", "feat/a"]);
    edit(&reqs, "feat/a", "head", remote_tip(&r, "feat/a").into());
    // A clone's log doesn't tell where the parent was.
    as_new_here(&r, &f, &["feat/a", "feat/b"]);
    r.git(&["worktree", "remove", "--force", a.to_str().unwrap()]);
    r.git(&["branch", "-D", "feat/a"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["reflog", "expire", "--expire=now", "--all"]);
    commit_in(&r, &b, "more.txt");
    let mut over = args(&["feat/b"]);
    over.rewrite_remote = true;
    let (_, doc) = land(&r, &f, &over);
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/feat/a..origin/feat/b"]);
    assert_eq!(own.lines().count(), 2, "{own}");
}

#[test]
fn a_child_taken_off_a_parent_whose_work_came_another_way_is_off_it() {
    let f = Fakes::default();
    let (r, _reqs, [_, b]) = two_high(&f);
    // Somebody typed the same into `main`, among other things.
    let other = elsewhere(&r);
    let git = |x: &[&str]| r.git_in(&other, x);
    git(&["checkout", "-q", "-B", "main", "origin/main"]);
    git(&["merge", "-q", "--squash", "origin/feat/a"]);
    std::fs::write(other.join("else.txt"), "x\n").unwrap();
    git(&["add", "else.txt"]);
    git(&["commit", "-q", "-m", "much at once"]);
    git(&["push", "-q", "origin", "main"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git_in(&b, &["rebase", "-q", "--onto", "origin/main", "feat/a"]);
    assert_eq!(row_of(&r, &f, "feat/b")["target"], "main");
}

#[test]
fn a_child_rebased_beside_another_child_stays_on_the_rewritten_parent() {
    let f = Fakes::default();
    let (r, reqs, [a, b]) = two_high(&f);
    let was = r.tip("feat/a");
    let other = elsewhere(&r);
    let git = |x: &[&str]| r.git_in(&other, x);
    git(&["checkout", "-q", "-B", "feat/a", "origin/main"]);
    commit_in(&r, &other, "rewritten.txt");
    git(&["push", "-q", "--force", "origin", "feat/a"]);
    edit(&reqs, "feat/a", "head", remote_tip(&r, "feat/a").into());
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["worktree", "remove", "--force", a.to_str().unwrap()]);
    r.git(&["branch", "-D", "feat/a"]);
    r.git(&["branch", "--no-track", "feat/c", "origin/feat/a"]);
    commit_on(&r, "feat/c", "c.txt");
    r.git_in(&b, &["rebase", "-q", "--onto", "origin/feat/a", &was]);
    assert_eq!(row_of(&r, &f, "feat/b")["target"], "feat/a");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
}

#[test]
fn a_grandparent_that_went_on_is_not_said_to_go_along() {
    let f = Fakes::default();
    let (r, reqs, [a, _]) = two_high(&f);
    r.git(&["branch", "feat/c", "feat/b"]);
    let c = provision(&r, &f, "feat/c");
    commit_in(&r, &c, "c.txt");
    land(&r, &f, &args(&["feat/a", "feat/b", "feat/c"]));
    commit_in(&r, &a, "a2.txt");
    assert_eq!(along(&r, &f, "feat/c"), serde_json::json!([]));
    assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/b");
}

#[test]
fn a_request_found_elsewhere_names_what_goes_along() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:release"]);
    let w = provision(&r, &f, "feat/w");
    commit_in(&r, &w, "w.txt");
    r.git(&["branch", "feat/x", "feat/w"]);
    let x = provision(&r, &f, "feat/x");
    commit_in(&r, &x, "x.txt");
    sent(&r, &f, &["feat/x"], "release");
    as_new_here(&r, &f, &["feat/x"]);
    commit_in(&r, &x, "more.txt");
    let mut over = args(&["feat/x"]);
    over.rewrite_remote = true;
    let (_, doc) = land(&r, &f, &over);
    assert_eq!(reqs.borrow()["feat/x"]["target"], "release", "{doc}");
    assert_eq!(
        doc["plan"]["items"][0]["carries"],
        serde_json::json!(["feat/w"]),
        "{doc}"
    );
}

#[test]
fn a_parent_found_by_its_request_does_not_go_along() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    as_new_here(&r, &f, &["feat/a", "feat/b"]);
    commit_in(&r, &b, "b2.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
    assert_eq!(doc["plan"]["items"][0]["target"], "feat/a", "{doc}");
    assert_eq!(
        doc["plan"]["items"][0]["carries"],
        serde_json::json!([]),
        "{doc}"
    );
}

#[test]
fn a_request_into_a_branch_the_config_names_is_moved() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let toml = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    r.config(&format!(
        "{toml}[branches.fix]\nname = \"fix/{{name}}\"\nland = \"release\"\n"
    ));
    r.git(&["push", "-q", "origin", "main", "main:release"]);
    let x = provision(&r, &f, "feat/x");
    commit_in(&r, &x, "x.txt");
    sent(&r, &f, &["feat/x"], "release");
    assert_eq!(reqs.borrow()["feat/x"]["target"], "release");
    as_new_here(&r, &f, &["feat/x"]);
    commit_in(&r, &x, "more.txt");
    let mut over = args(&["feat/x"]);
    over.rewrite_remote = true;
    let (_, doc) = land(&r, &f, &over);
    assert_eq!(reqs.borrow()["feat/x"]["target"], "main", "{doc}");
}

#[test]
fn a_branch_given_up_that_goes_on_is_no_longer_given_up() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    clean_named(&r, &f, &["feat/a"]);
    let next = row_of(&r, &f, "feat/a")["next"].to_string();
    assert!(next.contains("you gave it up"), "{next}");
    commit_on(&r, "feat/a", "a2.txt");
    let next = row_of(&r, &f, "feat/a")["next"].to_string();
    assert!(!next.contains("you gave it up"), "{next}");
}

/// `feat/b` made on a commit of `feat/a` that is amended since to lose a file.
fn amended(r: &Repo, f: &Fakes, message: &str) -> [std::path::PathBuf; 2] {
    let a = provision(r, f, "feat/a");
    std::fs::write(a.join("a.txt"), "a\n").unwrap();
    std::fs::write(a.join("debug.txt"), "x\n").unwrap();
    r.git_in(&a, &["add", "a.txt", "debug.txt"]);
    r.git_in(&a, &["commit", "-q", "-m", "a one"]);
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(r, f, "feat/b");
    commit_in(r, &b, "b.txt");
    r.git_in(&a, &["rm", "-q", "debug.txt"]);
    r.git_in(&a, &["commit", "-q", "--amend", "-m", message]);
    [a, b]
}

#[test]
fn what_an_amend_took_out_of_a_parent_does_not_land_with_its_child() {
    for (message, moved, runs) in [
        ("a one", false, 1),
        ("a, again", false, 1),
        ("a one", true, 1),
        ("a, again", true, 2),
        ("a one", false, 2),
        ("a, again", true, 3),
    ] {
        let r = gated();
        let f = Fakes::default();
        amended(&r, &f, message);
        if moved {
            commit_on(&r, "main", "since.txt");
        }
        let mut dry = args(&["feat/a", "feat/b"]);
        dry.dry_run = true;
        let (_, doc) = land(&r, &f, &dry);
        assert_eq!(doc["plan"]["items"][1]["parent"], "feat/a", "{doc}");
        if runs == 1 {
            land(&r, &f, &args(&["feat/a", "feat/b"]));
        } else {
            land(&r, &f, &args(&["feat/a"]));
            if runs == 3 {
                clean_named(&r, &f, &["feat/a"]);
            }
            let (_, doc) = land(&r, &f, &args(&["feat/b"]));
            assert_eq!(results(&doc), ["landed"], "{doc}");
        }
        let files = r.git(&["ls-tree", "--name-only", "main"]);
        let case = format!("{message} {moved} {runs}: {files}");
        assert!(
            files.contains("b.txt") && !files.contains("debug"),
            "{case}"
        );
        assert_eq!(
            r.git(&["log", "--format=%s", "main"])
                .matches("a one")
                .count()
                + r.git(&["log", "--format=%s", "main"])
                    .matches("a, again")
                    .count(),
            1,
            "{case}"
        );
    }
}

#[test]
fn a_child_of_an_amended_parent_goes_into_it_on_a_host() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    amended(&r, &f, "a, again");
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{doc}");
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
    assert!(!files.contains("debug"), "{files}");
}

#[test]
fn the_way_out_of_a_conflict_leaves_out_what_the_parent_landed() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "debug.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    std::fs::write(b.join("same.txt"), "b\n").unwrap();
    r.git_in(&b, &["add", "same.txt"]);
    r.git_in(&b, &["commit", "-q", "-m", "same.txt"]);
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    // A review has the file taken out again.
    r.git_in(&a, &["rm", "-q", "debug.txt"]);
    std::fs::write(a.join("a.txt"), "a\n").unwrap();
    r.git_in(&a, &["add", "a.txt"]);
    r.git_in(&a, &["commit", "-q", "-m", "no debug"]);
    land(&r, &f, &args(&["feat/a"]));
    merge_there(&r, "feat/a", "main", "--squash");
    edit(&reqs, "feat/a", "head", remote_tip(&r, "feat/a").into());
    edit(&reqs, "feat/a", "state", "merged".into());
    push_elsewhere(&r, "main", "same.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["landed", "held"], "{doc}");
    let next = doc["outcomes"][1]["next"][0].as_str().unwrap();
    let how = next.split("git rebase ").nth(1).unwrap();
    let how = how.split(',').next().unwrap();
    assert!(how.starts_with("--onto origin/main "), "{next}");
    let mut step = vec!["rebase"];
    step.extend(how.split(' '));
    by_hand(&b, &step);
    std::fs::write(b.join("same.txt"), "both\n").unwrap();
    r.git_in(&b, &["add", "same.txt"]);
    by_hand(&b, &["rebase", "--continue"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main", "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
    assert_eq!(own.trim(), "same.txt", "{doc}");
}

#[test]
fn a_child_restacked_in_another_clone_needs_no_rewrite() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    merge_there(&r, "feat/a", "main", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    let other = elsewhere(&r);
    let git = |x: &[&str]| r.git_in(&other, x);
    git(&["fetch", "-q", "origin"]);
    git(&["checkout", "-q", "-B", "feat/b", "origin/feat/b"]);
    git(&["rebase", "-q", "--onto", "origin/main", "origin/feat/a"]);
    commit_in(&r, &other, "theirs.txt");
    git(&["push", "-q", "--force", "origin", "feat/b"]);
    edit(&reqs, "feat/b", "head", remote_tip(&r, "feat/b").into());
    r.git(&["fetch", "-q", "origin"]);
    r.git_in(&b, &["reset", "-q", "--hard", "origin/feat/b"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["landed", "up_to_date"], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main", "{doc}");
}

#[test]
fn a_target_rebased_after_a_landing_still_has_what_landed() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    for text in ["one\n", "two\n"] {
        std::fs::write(a.join("same.txt"), text).unwrap();
        r.git_in(&a, &["add", "same.txt"]);
        r.git_in(&a, &["commit", "-q", "-m", text.trim()]);
    }
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    r.git(&["branch", "up", "main"]);
    land(&r, &f, &args(&["feat/a"]));
    commit_on(&r, "up", "since.txt");
    r.git(&["checkout", "-q", "main"]);
    by_hand(&r.dir, &["rebase", "-q", "up"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
}

/// A branch `epic` that no type names, released into `main` once by a request,
/// and `feat/a` with a request into it, new to this clone.
fn after_a_release(f: &Fakes, how: &str) -> (Repo, Requests, std::path::PathBuf) {
    let (r, reqs) = host_repo(f);
    r.git(&["branch", "epic", "main"]);
    commit_on(&r, "epic", "epic.txt");
    r.git(&["push", "-q", "origin", "epic"]);
    r.git(&["checkout", "-q", "main"]);
    merge_there(&r, "epic", "main", how);
    let gone = serde_json::json!({
        "id": "90", "state": "merged", "target": "main", "head": remote_tip(&r, "epic"),
    });
    reqs.borrow_mut().insert("epic".into(), gone);
    push_elsewhere(&r, "epic", "unreleased.txt");
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "-f", "epic", "origin/epic"]);
    r.git(&["branch", "feat/a", "epic"]);
    let a = provision(&r, f, "feat/a");
    commit_in(&r, &a, "a.txt");
    sent(&r, f, &["feat/a"], "epic");
    r.git(&["branch", "-D", "epic"]);
    as_new_here(&r, f, &["feat/a"]);
    (r, reqs, a)
}

#[test]
fn a_request_into_a_branch_released_before_stays_there() {
    for how in ["--no-ff", "--squash"] {
        let f = Fakes::default();
        let (r, reqs, a) = after_a_release(&f, how);
        commit_in(&r, &a, "more.txt");
        let mut over = args(&["feat/a"]);
        over.rewrite_remote = true;
        let (_, doc) = land(&r, &f, &over);
        assert_eq!(reqs.borrow()["feat/a"]["target"], "epic", "{how} {doc}");
        assert_eq!(row_of(&r, &f, "feat/a")["target"], "epic", "{how}");
    }
}

#[test]
fn a_target_that_gets_a_request_of_its_own_is_a_parent() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    let kept = reqs.borrow_mut().remove("feat/a").unwrap();
    as_new_here(&r, &f, &["feat/a", "feat/b"]);
    r.git(&[
        "worktree",
        "remove",
        "--force",
        provision(&r, &f, "feat/a").to_str().unwrap(),
    ]);
    r.git(&["branch", "-D", "feat/a"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["up_to_date"], "{doc}");
    // Known though nothing was pushed.
    assert_eq!(row_of(&r, &f, "feat/b")["target"], "feat/a");
    commit_in(&r, &b, "b2.txt");
    land(&r, &f, &args(&["feat/b"]));
    assert_eq!(load(&r, &f, "feat/b").parent, None);
    reqs.borrow_mut().insert("feat/a".into(), kept);
    land(&r, &f, &args(&["feat/b"]));
    assert_eq!(load(&r, &f, "feat/b").parent.as_deref(), Some("feat/a"));
    merge_there(&r, "feat/a", "main", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
    assert_eq!(own.lines().count(), 2, "{own}");
}

#[test]
fn a_target_that_was_deleted_gives_way_to_the_branches_own() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    let _ = reqs.borrow_mut().remove("feat/a");
    as_new_here(&r, &f, &["feat/a", "feat/b"]);
    land(&r, &f, &args(&["feat/b"]));
    merge_there(&r, "feat/a", "main", "--no-ff");
    r.git(&["push", "-q", "origin", "--delete", "feat/a"]);
    r.git(&["fetch", "-q", "--prune", "origin"]);
    edit(&reqs, "feat/b", "target", "main".into());
    let row = row_of(&r, &f, "feat/b");
    assert_eq!(row["target"], "main", "{row}");
    assert!(!row["next"].as_str().unwrap().contains("push it"), "{row}");
}

#[test]
fn a_child_moved_down_its_own_stack_stays_there() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    r.git(&["branch", "feat/c", "feat/b"]);
    let c = provision(&r, &f, "feat/c");
    commit_in(&r, &c, "c.txt");
    land(&r, &f, &args(&["feat/c"]));
    assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/b");
    r.git_in(&c, &["rebase", "-q", "--onto", "feat/a", "feat/b"]);
    let (_, doc) = land(&r, &f, &args(&["feat/c"]));
    assert_eq!(reqs.borrow()["feat/c"]["target"], "feat/a", "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/feat/a..origin/feat/c"]);
    assert_eq!(own.trim(), "c.txt", "{doc}");
}

#[test]
fn a_child_moved_down_its_own_stack_does_not_wait_for_what_it_left() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    r.git(&["branch", "feat/c", "feat/b"]);
    let top = provision(&r, &f, "feat/c");
    commit_in(&r, &top, "c.txt");
    r.git_in(&top, &["rebase", "-q", "--onto", "feat/a", "feat/b"]);
    assert_eq!(along(&r, &f, "feat/c"), serde_json::json!(["feat/a"]));
    std::fs::write(b.join("b.txt"), "not committed\n").unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b", "feat/c"]));
    let mut got = results(&doc);
    got.sort();
    assert_eq!(got, ["held", "landed", "landed"], "{doc}");
}

#[test]
fn a_child_moved_onto_its_own_target_does_not_wait_for_a_squashed_parent() {
    let r = Repo::new();
    r.config(&format!(
        "{GATED}[branches.fix]\nname = \"fix/{{name}}\"\nland = \"develop\"\n"
    ));
    let f = Fakes::default();
    r.git(&["branch", "develop", "main"]);
    r.git(&["checkout", "-q", "-b", "fix/a", "develop"]);
    for text in ["one\n", "two\n"] {
        r.write("same.txt", text);
        r.commit_all(text.trim());
    }
    r.git(&["checkout", "-q", "-b", "fix/b"]);
    r.write("b.txt", "b\n");
    r.commit_all("b");
    r.git(&["checkout", "-q", "develop"]);
    r.git(&["merge", "-q", "--squash", "fix/a"]);
    r.git(&["commit", "-q", "-m", "a, squashed"]);
    r.git(&["checkout", "-q", "fix/b"]);
    r.git(&["rebase", "-q", "--onto", "develop", "fix/a"]);
    r.git(&["checkout", "-q", "main"]);
    assert_eq!(along(&r, &f, "fix/b"), serde_json::json!([]));
}

#[test]
fn a_squashed_child_that_changed_its_parents_work_waits_for_it() {
    // Changes a line of it, or takes one of its files out.
    for takes_out in [false, true] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "one.txt");
        commit_in(&r, &a, "two.txt");
        r.git(&["branch", "feat/b", "feat/a"]);
        let b = provision(&r, &f, "feat/b");
        if takes_out {
            r.git_in(&b, &["rm", "-q", "two.txt"]);
        } else {
            std::fs::write(b.join("one.txt"), "work\nand more\n").unwrap();
        }
        r.git_in(&b, &["commit", "-q", "-a", "-m", "b"]);
        land(&r, &f, &args(&["feat/a", "feat/b"]));
        let base = r.git(&["merge-base", "main", "feat/b"]);
        push_elsewhere(&r, "main", "since.txt");
        r.git(&["fetch", "-q", "origin"]);
        r.git_in(&b, &["reset", "-q", "--soft", base.trim()]);
        r.git_in(&b, &["commit", "-q", "-m", "everything for b"]);
        r.git_in(&b, &["rebase", "-q", "origin/main"]);
        std::fs::write(a.join("one.txt"), "not committed\n").unwrap();
        commit_in(&r, &a, "BROKEN");
        let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
        assert_eq!(results(&doc), ["held"; 2], "{takes_out} {doc}");
        assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a", "{takes_out}");
    }
}

#[test]
fn a_landed_branch_two_down_is_not_said_to_go_along() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    r.git(&["branch", "feat/c", "feat/b"]);
    let c = provision(&r, &f, "feat/c");
    commit_in(&r, &c, "c.txt");
    land(&r, &f, &args(&["feat/c"]));
    merge_there(&r, "feat/a", "main", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    // Nor one never landed here.
    r.git(&["branch", "feat/d", "feat/c"]);
    commit_on(&r, "feat/d", "d.txt");
    r.git(&["checkout", "-q", "main"]);
    land(&r, &f, &args(&["feat/a"]));
    land(&r, &f, &args(&["feat/b"]));
    assert_eq!(along(&r, &f, "feat/c"), serde_json::json!([]));
    let next = row_of(&r, &f, "feat/d")["next"].to_string();
    assert!(!next.contains("built on feat/a"), "{next}");
}

#[test]
fn a_branch_built_on_reverted_work_is_told_of_it() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.git(&["checkout", "-q", "main"]);
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["revert", "--no-edit", "HEAD"]);
    r.git(&["branch", "feat/new", "feat/a"]);
    commit_on(&r, "feat/new", "new.txt");
    r.git(&["checkout", "-q", "main"]);
    for x in ["feat/b", "feat/new"] {
        let mut dry = args(&[x]);
        dry.dry_run = true;
        let (_, doc) = land(&r, &f, &dry);
        let told = &doc["plan"]["items"][0]["leaves_out"];
        assert_eq!(*told, serde_json::json!(["feat/a"]), "{x} {doc}");
    }
}

#[test]
fn a_given_up_branch_is_said_to_be_built_on_an_unlanded_one() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    edit(&reqs, "feat/b", "state", "closed".into());
    clean_named(&r, &f, &["feat/b"]);
    let next = row_of(&r, &f, "feat/b")["next"].to_string();
    assert!(
        next.contains("you gave it up") && next.contains("built on feat/a"),
        "{next}"
    );
}

#[test]
fn a_child_leaves_out_what_an_amend_took_out_of_a_parent_the_host_merged() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    amended(&r, &f, "a, again");
    land(&r, &f, &args(&["feat/a"]));
    merge_there(&r, "feat/a", "main", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    land(&r, &f, &args(&["feat/a"]));
    clean_named(&r, &f, &["feat/a"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main", "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
    assert_eq!(own.trim(), "b.txt", "{doc}");
}

#[test]
fn a_child_leaves_out_a_parent_rebased_by_hand_before_it_landed() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "same.txt", "one\n");
    put(&r, &a, "same.txt", "two\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    commit_on(&r, "main", "since.txt");
    r.git_in(&a, &["rebase", "-q", "main"]);
    land(&r, &f, &args(&["feat/a"]));
    clean_named(&r, &f, &["feat/a"]);
    r.write("same.txt", "three\n");
    r.commit_all("later");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert_eq!(r.git(&["log", "-1", "--format=%s"]).trim(), "b.txt");
}

#[test]
fn a_child_keeps_its_parents_commits_when_the_target_was_reset_since() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    let before = r.tip("main");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["reset", "-q", "--hard", &before]);
    commit_on(&r, "main", "since.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert!(r.dir.join("a.txt").exists(), "b needs it");
}

#[test]
fn a_child_of_a_commit_amended_into_something_else_stays_on_its_parent() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.git_in(&a, &["mv", "a.txt", "c.txt"]);
    std::fs::write(a.join("c.txt"), "other work\n").unwrap();
    r.git_in(&a, &["commit", "-q", "-a", "--amend", "-m", "c"]);
    let mut dry = args(&["feat/a", "feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(doc["plan"]["items"][1]["parent"], "feat/a", "{doc}");
}

#[test]
fn a_child_taken_off_a_parent_that_conflicts_with_the_target_is_off_it() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "same.txt", "a\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    r.write("same.txt", "main\n");
    r.commit_all("main has it too");
    r.git_in(&b, &["rebase", "-q", "--onto", "main", "feat/a"]);
    let mut dry = args(&["feat/a", "feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let items = doc["plan"]["items"].as_array().unwrap();
    let item = items.iter().find(|i| i["branch"] == "feat/b").unwrap();
    assert!(item["parent"].is_null(), "{doc}");
}

#[test]
fn status_calls_no_branch_built_on_one_that_was_squashed_into_its_target() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    land(&r, &f, &args(&["feat/a"]));
    let next = row_of(&r, &f, "feat/b")["next"].to_string();
    assert!(next.contains("built on feat/a"), "{next}");
    merge_there(&r, "feat/a", "main", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    land(&r, &f, &args(&["feat/a"]));
    let next = row_of(&r, &f, "feat/b")["next"].to_string();
    assert!(!next.contains("built on"), "{next}");
}

#[test]
fn a_target_found_by_a_request_is_a_parent_once_it_has_one_of_its_own() {
    let f = Fakes::default();
    let (r, reqs, _) = only_the_child(&f);
    let kept = reqs.borrow_mut().remove("feat/a").unwrap();
    land(&r, &f, &args(&["feat/b"]));
    let rec = load(&r, &f, "feat/b");
    assert!(rec.found && rec.target.as_deref() == Some("feat/a"));
    reqs.borrow_mut().insert("feat/a".into(), kept);
    merge_there(&r, "feat/b", "feat/a", "--no-ff");
    edit(&reqs, "feat/a", "head", remote_tip(&r, "feat/a").into());
    edit(&reqs, "feat/b", "head", remote_tip(&r, "feat/b").into());
    edit(&reqs, "feat/b", "state", "merged".into());
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    // Or `feat/a` would count as one that others land on.
    assert!(load(&r, &f, "feat/b").was_on("feat/a"));
}

#[test]
fn an_into_makes_a_found_target_the_persons_own_choice() {
    let f = Fakes::default();
    let (r, reqs, _) = only_the_child(&f);
    let _ = reqs.borrow_mut().remove("feat/a");
    land(&r, &f, &args(&["feat/b"]));
    assert!(load(&r, &f, "feat/b").found);
    commit_on_top(&r, "feat/b");
    let mut into = args(&["feat/b"]);
    into.into = Some("feat/a".into());
    let (_, doc) = land(&r, &f, &into);
    assert_eq!(results(&doc), ["pushed"], "{doc}");
    let rec = load(&r, &f, "feat/b");
    assert!(!rec.found && rec.target.as_deref() == Some("feat/a"));
}

/// One more commit on a branch, in the worktree it has.
fn commit_on_top(r: &Repo, branch: &str) {
    let wt = provision(r, &Fakes::default(), branch);
    commit_in(r, &wt, "on-top.txt");
}

#[test]
fn a_conflict_with_nothing_to_leave_out_names_a_plain_rebase() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    put(&r, &b, "same.txt", "b\n");
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    merge_there(&r, "feat/a", "main", "--no-ff");
    edit(&reqs, "feat/a", "state", "merged".into());
    push_elsewhere(&r, "main", "same.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["landed", "held"], "{doc}");
    let next = doc["outcomes"][1]["next"][0].as_str().unwrap();
    assert!(next.contains("git rebase origin/main"), "{next}");
}

#[test]
fn status_goes_on_without_a_branch_deleted_while_it_fetched() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fakes::default();
    let (r, _) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    r.branch("feat/gone", "g.txt", "g\n");
    let script = r.tmp.path().join("upload");
    let gone = format!(
        "#!/bin/sh\ngit -C '{}' update-ref -d refs/heads/feat/gone\nexec git-upload-pack \"$@\"\n",
        r.dir.display()
    );
    std::fs::write(&script, gone).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = script.to_str().unwrap();
    r.git(&["config", "remote.origin.uploadpack", path]);
    let all = rows(&r, &f);
    let names: Vec<_> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|x| &x["branch"])
        .collect();
    assert_eq!(names, ["feat/a"], "{all}");
    assert!(!exists(&r, "feat/gone"));
}

#[test]
fn a_damaged_list_of_given_up_branches_is_an_error() {
    let r = gated();
    let f = Fakes::default();
    r.branch("feat/a", "a.txt", "a\n");
    let env = r.env(&f);
    env.store.write("given-up.json", "{ not json").unwrap();
    let err = crate::app::status::board(&env, None).unwrap_err();
    assert!(err.to_string().contains("given-up.json"), "{err}");
}

/// `feat/part` made from `feat/a`, and amended to have one of its two files;
/// `feat/a` then goes on.
fn split(r: &Repo, f: &Fakes) {
    let a = provision(r, f, "feat/a");
    std::fs::write(a.join("one.txt"), "1\n").unwrap();
    commit_two(r, &a, "one.txt", "two.txt");
    r.git(&["branch", "feat/part", "feat/a"]);
    let part = provision(r, f, "feat/part");
    r.git_in(&part, &["rm", "-q", "two.txt"]);
    r.git_in(&part, &["commit", "-q", "--amend", "-m", "just one"]);
    commit_in(r, &a, "three.txt");
}

fn commit_two(r: &Repo, wt: &std::path::Path, one: &str, two: &str) {
    std::fs::write(wt.join(two), "2\n").unwrap();
    r.git_in(wt, &["add", one, two]);
    r.git_in(wt, &["commit", "-q", "-m", "both"]);
}

#[test]
fn a_branch_whose_amended_copy_landed_first_keeps_its_first_commit() {
    let r = gated();
    let f = Fakes::default();
    split(&r, &f);
    land(&r, &f, &args(&["feat/part"]));
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let files = r.git(&["ls-tree", "--name-only", "main"]);
    assert!(
        files.contains("two.txt") && files.contains("three.txt"),
        "{files}"
    );
}

#[test]
fn a_branch_whose_amended_copy_merged_first_keeps_its_first_commit() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    split(&r, &f);
    land(&r, &f, &args(&["feat/part"]));
    merge_there(&r, "feat/part", "main", "--squash");
    edit(&reqs, "feat/part", "state", "merged".into());
    land(&r, &f, &args(&["feat/part"]));
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/a"]);
    assert!(files.contains("two.txt"), "{files}");
}

#[test]
fn a_branch_whose_first_commit_was_amended_lands_with_a_record() {
    let r = gated();
    let f = Fakes::default();
    r.git(&["checkout", "-q", "--orphan", "feat/a"]);
    r.git(&["commit", "-q", "-m", "first"]);
    r.write("more.txt", "more\n");
    r.git(&["add", "more.txt"]);
    r.git(&["commit", "-q", "--amend", "-m", "the first"]);
    r.git(&["branch", "release", "feat/a"]);
    commit_on(&r, "feat/a", "a.txt");
    r.git(&["checkout", "-q", "main"]);
    let mut into = args(&["feat/a"]);
    into.into = Some("release".into());
    let (_, doc) = land(&r, &f, &into);
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let list = Landed::load(&*r.env(&f).store).unwrap().list;
    assert_eq!(list.len(), 1);
}

#[test]
fn a_provisioned_branch_is_not_told_of_work_reverted_under_it() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    let p = provision(&r, &f, "feat/p");
    commit_in(&r, &p, "p.txt");
    r.git(&["revert", "--no-edit", "HEAD"]);
    let mut dry = args(&["feat/p"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let told = &doc["plan"]["items"][0]["leaves_out"];
    assert_eq!(*told, serde_json::json!([]), "{doc}");
}

#[test]
fn a_parent_that_landed_long_ago_still_stays_out_of_its_child() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "same.txt", "one\n");
    put(&r, &a, "same.txt", "two\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    land(&r, &f, &args(&["feat/a"]));
    merge_there(&r, "feat/a", "main", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    land(&r, &f, &args(&["feat/a"]));
    clean_named(&r, &f, &["feat/a"]);
    push_elsewhere(&r, "main", "same.txt");
    let store = r.env(&f).store;
    let one = Landed::load(&*store).unwrap().list.remove(0);
    for n in 0..60 {
        let mut other = one.clone();
        (other.branch, other.tip) = (format!("fix/{n}"), r.tip("main"));
        Landed::add(&*store, other).unwrap();
    }
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
    assert_eq!(own.trim(), "b.txt");
}

#[test]
fn a_squashed_child_that_undid_a_part_of_a_file_waits_for_its_parent() {
    let f = Fakes::default();
    let (r, _) = host_repo(&f);
    let lines = |a: &str, b: &str| format!("{a}\n{}{b}\n", "x\n".repeat(20));
    r.write("lib.txt", &lines("1", "2"));
    r.commit_all("lib");
    r.git(&["push", "-q", "origin", "main"]);
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "lib.txt", &lines("one", "two"));
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    std::fs::write(b.join("lib.txt"), lines("one", "2")).unwrap();
    commit_two(&r, &b, "lib.txt", "b.txt");
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    push_elsewhere(&r, "main", "since.txt");
    r.git(&["fetch", "-q", "origin"]);
    let base = r.git(&["merge-base", "main", "feat/b"]);
    r.git_in(&b, &["reset", "-q", "--soft", base.trim()]);
    r.git_in(&b, &["commit", "-q", "-m", "everything for b"]);
    r.git_in(&b, &["rebase", "-q", "origin/main"]);
    let mut dry = args(&["feat/a", "feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(doc["plan"]["items"][1]["parent"], "feat/a", "{doc}");
}

#[test]
fn the_plan_names_the_commit_an_amend_took_work_out_of() {
    for host in [false, true] {
        let f = Fakes::default();
        let r = if host { host_repo(&f).0 } else { gated() };
        let [a, _] = amended(&r, &f, "a, again");
        let old = r.git(&["rev-parse", "feat/b~1"]);
        let mut dry = args(&["feat/a", "feat/b"]);
        dry.dry_run = true;
        let (_, doc) = land(&r, &f, &dry);
        let items = &doc["plan"]["items"];
        assert_eq!(items[1]["drops"], old.trim(), "{host} {doc}");
        assert!(items[0]["drops"].is_null(), "{host} {doc}");
        // Only its message.
        std::fs::write(a.join("debug.txt"), "x\n").unwrap();
        r.git_in(&a, &["add", "debug.txt"]);
        r.git_in(&a, &["commit", "-q", "--amend", "-m", "a, at last"]);
        let (_, doc) = land(&r, &f, &dry);
        assert!(doc["plan"]["items"][1]["drops"].is_null(), "{host} {doc}");
    }
}

#[test]
fn a_changed_line_and_a_landed_parent_are_told_of_as_well() {
    let r = gated();
    let f = Fakes::default();
    let [a, _] = amended(&r, &f, "a, again");
    std::fs::write(a.join("a.txt"), "other\n").unwrap();
    r.git_in(&a, &["commit", "-q", "-a", "--amend", "-m", "a, changed"]);
    let old = r.git(&["rev-parse", "feat/b~1"]);
    let mut dry = args(&["feat/a", "feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(doc["plan"]["items"][1]["drops"], old.trim(), "{doc}");
    std::fs::write(a.join("a.txt"), "a\n").unwrap();
    r.git_in(&a, &["commit", "-q", "-a", "--amend", "-m", "a, back"]);
    land(&r, &f, &args(&["feat/a"]));
    let mut dry = args(&["feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(doc["plan"]["items"][0]["drops"], old.trim(), "{doc}");
}

#[test]
fn what_an_amend_replaced_is_known_before_the_target_moves() {
    use std::os::unix::fs::PermissionsExt;
    let r = gated();
    let f = Fakes::default();
    amended(&r, &f, "a, again");
    let old = r.git(&["rev-parse", "feat/b~1"]);
    // Whatever looks at the branch's log after that finds nothing.
    let hook = r.dir.join(".git/hooks/reference-transaction");
    let log = r.dir.join(".git/logs/refs/heads/feat/a");
    let text = format!(
        "#!/bin/sh\n[ \"$1\" = committed ] || exit 0\nwhile read -r _ _ ref; do\n[ \"$ref\" = refs/heads/main ] && rm -f '{}'\ndone\nexit 0\n",
        log.display()
    );
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, text).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert!(!log.exists());
    let list = Landed::load(&*r.env(&f).store).unwrap().list;
    assert_eq!(list[0].replaced, [old.trim()]);
}

#[test]
fn a_named_branch_tells_of_one_under_it_whose_landing_was_undone() {
    let r = gated();
    let f = Fakes::default();
    r.branch("feat/bad", "bad.txt", "bad\n");
    r.branch("feat/good", "good.txt", "good\n");
    land(&r, &f, &args(&["feat/bad", "feat/good"]));
    r.git(&["reset", "-q", "--hard", "HEAD~2"]);
    assert_eq!(along(&r, &f, "feat/good"), serde_json::json!(["feat/bad"]));
}

#[test]
fn commits_a_colleague_took_out_of_a_request_are_not_put_back() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    commit_in(&r, &a, "secret.txt");
    land(&r, &f, &args(&["feat/a"]));
    let other = elsewhere(&r);
    let git = |x: &[&str]| r.git_in(&other, x);
    git(&["checkout", "-q", "-B", "feat/a", "origin/feat/a~1"]);
    git(&["push", "-q", "--force", "origin", "feat/a"]);
    let without = r.git_in(&other, &["rev-parse", "HEAD"]);
    edit(&reqs, "feat/a", "head", without.trim().into());
    let next = |r: &Repo| row_of(r, &f, "feat/a")["next"].to_string();
    assert!(next(&r).contains("no longer has 1 commit(s)"));
    // Also with more work on top, or once rebased by hand.
    main_moves(&r, "since.txt");
    r.git(&["fetch", "-q", "origin"]);
    for more in [false, true] {
        if more {
            r.git_in(&a, &["rebase", "-q", "origin/main"]);
            commit_in(&r, &a, "more.txt");
        }
        let (_, doc) = land(&r, &f, &every_branch());
        assert_eq!(results(&doc), ["held"], "{more} {doc}");
        assert_eq!(remote_tip(&r, "feat/a"), without.trim(), "{more}");
    }
    let mut over = args(&["feat/a"]);
    over.rewrite_remote = true;
    assert_eq!(results(&land(&r, &f, &over).1), ["pushed"]);
    // One dropped here as well goes on as ever.
    git(&["fetch", "-q", "origin"]);
    git(&["checkout", "-q", "-B", "feat/a", "origin/feat/a~1"]);
    git(&["push", "-q", "--force", "origin", "feat/a"]);
    r.git_in(&a, &["reset", "-q", "--hard", "HEAD~1"]);
    commit_in(&r, &a, "better.txt");
    edit(
        &reqs,
        "feat/a",
        "head",
        r.git_in(&other, &["rev-parse", "HEAD"]).trim().into(),
    );
    assert_eq!(results(&land(&r, &f, &args(&["feat/a"])).1), ["pushed"]);
}

#[test]
fn a_child_leaves_out_a_parent_rebased_by_hand_and_again_by_its_landing() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "same.txt", "one\n");
    put(&r, &a, "same.txt", "two\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    commit_on(&r, "main", "since.txt");
    r.git_in(&a, &["rebase", "-q", "main"]);
    commit_on(&r, "main", "since2.txt");
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert_eq!(r.git(&["log", "-1", "--format=%s"]).trim(), "b.txt");
}

#[test]
fn a_branch_tried_on_staging_first_lands_alone_the_way_the_guide_says() {
    let r = gated();
    let f = Fakes::default();
    r.git(&["branch", "staging", "main"]);
    r.branch("feat/pay", "pay.txt", "p\n");
    r.branch("feat/a", "a.txt", "a\n");
    let onto = |b: &str, to: &str| {
        let mut into = args(&[b]);
        into.into = Some(to.into());
        land(&r, &f, &into).1
    };
    onto("feat/pay", "staging");
    let was = r.tip("staging");
    onto("feat/a", "staging");
    assert_eq!(along(&r, &f, "feat/a"), serde_json::json!(["staging"]));
    r.git(&["rebase", "-q", "--onto", "main", &was, "feat/a"]);
    r.git(&["checkout", "-q", "main"]);
    let doc = onto("feat/a", "main");
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let files = r.git(&["ls-tree", "--name-only", "main"]);
    assert!(files.contains("a.txt") && !files.contains("pay"), "{files}");
}

#[test]
fn a_branch_made_from_the_id_of_unlanded_work_is_told_of_what_was_reverted() {
    let r = gated();
    let f = Fakes::default();
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["revert", "--no-edit", "HEAD"]);
    r.git(&["branch", "feat/c", &r.tip("feat/b")]);
    commit_on(&r, "feat/c", "c.txt");
    let mut dry = args(&["feat/b", "feat/c"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let told = &doc["plan"]["items"][1]["leaves_out"];
    assert_eq!(*told, serde_json::json!(["feat/a"]), "{doc}");
}

#[test]
fn a_request_into_a_branch_this_clone_released_stays_there() {
    for how in ["--no-ff", "--squash"] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        r.git(&["branch", "epic", "main"]);
        commit_on(&r, "epic", "epic.txt");
        r.git(&["checkout", "-q", "main"]);
        let (_, doc) = land(&r, &f, &args(&["epic"]));
        assert_eq!(results(&doc), ["requested"], "{doc}");
        merge_there(&r, "epic", "main", how);
        edit(&reqs, "epic", "state", "merged".into());
        let (_, doc) = land(&r, &f, &args(&["epic"]));
        assert_eq!(results(&doc), ["landed"], "{doc}");
        push_elsewhere(&r, "epic", "unreleased.txt");
        r.git(&["fetch", "-q", "origin"]);
        r.git(&["branch", "-f", "epic", "origin/epic"]);
        r.git(&["branch", "feat/a", "epic"]);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        sent(&r, &f, &["feat/a"], "epic");
        as_new_here(&r, &f, &["feat/a"]);
        commit_in(&r, &a, "more.txt");
        let mut over = args(&["feat/a"]);
        over.rewrite_remote = true;
        let (_, doc) = land(&r, &f, &over);
        assert_eq!(reqs.borrow()["feat/a"]["target"], "epic", "{how} {doc}");
        assert_eq!(load(&r, &f, "feat/a").parent, None, "{how} {doc}");
        let files = r.git(&["ls-tree", "--name-only", "origin/feat/a"]);
        assert!(files.contains("unreleased"), "{how} {files}");
    }
}

#[test]
fn the_way_out_of_a_conflict_works_as_printed_in_local_mode_too() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "p.txt", "one\n");
    put(&r, &a, "p.txt", "two\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    put(&r, &b, "same.txt", "b\n");
    r.write("since.txt", "s\n");
    r.commit_all("since");
    land(&r, &f, &args(&["feat/a"]));
    r.write("p.txt", "three\n");
    r.write("same.txt", "main\n");
    r.commit_all("both");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    let next = doc["outcomes"][0]["next"].clone();
    let how = next[0]
        .as_str()
        .unwrap()
        .split("git rebase ")
        .nth(1)
        .unwrap()
        .split(',')
        .next()
        .unwrap()
        .to_string();
    assert!(how.starts_with("--onto main "), "{next}");
    assert!(
        next[2]
            .as_str()
            .unwrap()
            .contains(&format!("`git rebase {how}`")),
        "{next}"
    );
    let mut step = vec!["rebase"];
    step.extend(how.split(' '));
    by_hand(&b, &step);
    std::fs::write(b.join("same.txt"), "both\n").unwrap();
    r.git_in(&b, &["add", "same.txt"]);
    by_hand(&b, &["rebase", "--continue"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert_eq!(
        std::fs::read_to_string(r.dir.join("p.txt")).unwrap(),
        "three\n"
    );
}

#[test]
fn a_branch_made_from_main_by_any_name_is_not_told_of_reverted_work() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["update-ref", "refs/remotes/origin/main", "main"]);
    for (n, from) in ["main", "main~0", "refs/heads/main", "origin/main"]
        .iter()
        .enumerate()
    {
        r.git(&["branch", "--no-track", &format!("feat/x{n}"), from]);
        commit_on(&r, &format!("feat/x{n}"), "x.txt");
    }
    r.git(&["revert", "--no-edit", "HEAD"]);
    for n in 0..4 {
        let b = format!("feat/x{n}");
        let mut dry = args(&[&b]);
        dry.dry_run = true;
        let (_, doc) = land(&r, &f, &dry);
        assert_eq!(
            doc["plan"]["items"][0]["leaves_out"],
            serde_json::json!([]),
            "{n} {doc}"
        );
    }
}

#[test]
fn the_third_of_a_stack_starts_after_the_second() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "same.txt", "a\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    let b = provision(&r, &f, "feat/b");
    put(&r, &b, "same.txt", "b\n");
    r.git(&["branch", "feat/c", "feat/b"]);
    commit_on(&r, "feat/c", "c.txt");
    commit_on(&r, "main", "since.txt");
    land(&r, &f, &args(&["feat/a"]));
    land(&r, &f, &args(&["feat/b"]));
    r.write("same.txt", "main\n");
    r.commit_all("later");
    let (_, doc) = land(&r, &f, &args(&["feat/c"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert_eq!(
        std::fs::read_to_string(r.dir.join("same.txt")).unwrap(),
        "main\n"
    );
}

#[test]
fn a_child_is_told_of_an_amended_parent_that_was_reverted() {
    let r = gated();
    let f = Fakes::default();
    amended(&r, &f, "a, again");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["revert", "--no-edit", "HEAD"]);
    let mut dry = args(&["feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(
        doc["plan"]["items"][0]["leaves_out"],
        serde_json::json!(["feat/a"]),
        "{doc}"
    );
}

#[test]
fn a_child_is_told_of_an_amended_parent_that_was_reverted_on_the_host() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    amended(&r, &f, "a, again");
    land(&r, &f, &args(&["feat/a"]));
    merge_there(&r, "feat/a", "main", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    land(&r, &f, &args(&["feat/a"]));
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "main"]);
    r.git_in(&other, &["revert", "--no-edit", "HEAD"]);
    r.git_in(&other, &["push", "-q", "origin", "main"]);
    let mut dry = args(&["feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(
        doc["plan"]["items"][0]["leaves_out"],
        serde_json::json!(["feat/a"]),
        "{doc}"
    );
}

// ---- Whose an old tip was ---------------------------------------------------

/// What `main` has.
fn on_main(r: &Repo) -> String {
    r.git(&["ls-tree", "--name-only", "main"])
}

/// Takes `debug.txt` out of the last commit in a worktree.
fn without_debug(r: &Repo, wt: &std::path::Path) {
    r.git_in(wt, &["rm", "-q", "debug.txt"]);
    r.git_in(wt, &["commit", "-q", "--amend", "--no-edit"]);
}

/// Commits `a.txt` and `debug.txt` in one.
fn with_debug(r: &Repo, wt: &std::path::Path) {
    for file in ["a.txt", "debug.txt"] {
        std::fs::write(wt.join(file), "a\n").unwrap();
        r.git_in(wt, &["add", file]);
    }
    r.git_in(wt, &["commit", "-q", "-m", "a one"]);
}

#[test]
fn an_amend_of_a_pulled_renamed_or_rebased_commit_stays_out_of_the_child() {
    for how in [
        "checked out",
        "merged",
        "pulled",
        "reset",
        "renamed",
        "rebased",
    ] {
        for together in [true, false] {
            let r = gated();
            let f = Fakes::default();
            fake_host(&r, &f);
            r.git(&["push", "-q", "origin", "main"]);
            let other = elsewhere(&r);
            let theirs = !["renamed", "rebased"].contains(&how);
            if theirs {
                r.git_in(&other, &["checkout", "-q", "-b", "feat/a", "origin/main"]);
                if how != "checked out" {
                    commit_in(&r, &other, "first.txt");
                    r.git_in(&other, &["push", "-q", "origin", "feat/a"]);
                    r.git(&["fetch", "-q", "origin"]);
                    r.git(&["branch", "-q", "feat/a", "origin/feat/a"]);
                }
                with_debug(&r, &other);
                r.git_in(&other, &["push", "-q", "origin", "feat/a"]);
            }
            let a = match how {
                "checked out" => {
                    r.git(&["fetch", "-q", "origin"]);
                    r.git(&["branch", "-q", "feat/a", "origin/feat/a"]);
                    provision(&r, &f, "feat/a")
                }
                "renamed" => {
                    let a = provision(&r, &f, "feat/old");
                    with_debug(&r, &a);
                    r.git(&["branch", "-m", "feat/old", "feat/a"]);
                    a
                }
                "rebased" => {
                    let a = provision(&r, &f, "feat/a");
                    with_debug(&r, &a);
                    commit_on(&r, "main", "since.txt");
                    r.git_in(&a, &["rebase", "-q", "main"]);
                    a
                }
                _ => {
                    let a = provision(&r, &f, "feat/a");
                    r.git_in(&a, &["fetch", "-q", "origin"]);
                    r.git_in(
                        &a,
                        match how {
                            "merged" => &["merge", "-q", "--ff-only", "origin/feat/a"],
                            "pulled" => &["pull", "-q", "--ff-only", "origin", "feat/a"],
                            _ => &["reset", "-q", "--hard", "origin/feat/a"],
                        },
                    );
                    a
                }
            };
            r.git(&["branch", "feat/b", "feat/a"]);
            commit_on(&r, "feat/b", "b.txt");
            without_debug(&r, &a);
            if together {
                let (_, doc) = land(&r, &f, &args(&["feat/b", "feat/a"]));
                let first = &doc["outcomes"][0]["branch"];
                assert_eq!(first, "feat/a", "{how}: the child waits for it");
            } else {
                land(&r, &f, &args(&["feat/a"]));
                land(&r, &f, &args(&["feat/b"]));
            }
            let files = on_main(&r);
            assert!(
                files.contains("b.txt") && !files.contains("debug"),
                "{how} {together}: {files}"
            );
        }
    }
}

#[test]
fn an_amended_copy_takes_nothing_from_the_branch_it_was_made_from() {
    for how in ["rebased", "copied", "forwarded", "rebased onto it"] {
        let r = gated();
        let f = Fakes::default();
        let whole = provision(&r, &f, "feat/whole");
        with_debug(&r, &whole);
        match how {
            "copied" => r.git(&["branch", "-c", "feat/whole", "feat/part"]),
            "rebased" => r.git(&["branch", "feat/part", "feat/whole"]),
            _ => r.git(&["branch", "feat/part", "main"]),
        };
        let part = provision(&r, &f, "feat/part");
        match how {
            "rebased" => {
                commit_on(&r, "main", "since.txt");
                r.git_in(&part, &["rebase", "-q", "main"]);
            }
            "forwarded" => {
                r.git_in(&part, &["merge", "-q", "--ff-only", "feat/whole"]);
            }
            "rebased onto it" => {
                r.git_in(&part, &["rebase", "-q", "feat/whole"]);
            }
            _ => {}
        }
        without_debug(&r, &part);
        land(&r, &f, &args(&["feat/part"]));
        assert!(!on_main(&r).contains("debug"), "{how}");
        commit_in(&r, &whole, "more.txt");
        let (_, doc) = land(&r, &f, &args(&["feat/whole"]));
        let files = on_main(&r);
        assert!(
            files.contains("debug") && files.contains("more"),
            "{how}: {files} {doc}"
        );
    }
}

#[test]
fn a_split_branch_keeps_its_work_when_the_copy_was_rebased_by_its_landing() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let whole = provision(&r, &f, "feat/whole");
    with_debug(&r, &whole);
    main_moves(&r, "since.txt");
    r.git(&["branch", "feat/part", "feat/whole"]);
    land(&r, &f, &args(&["feat/part"]));
    let part = provision(&r, &f, "feat/part");
    without_debug(&r, &part);
    land(&r, &f, &args(&["feat/part"]));
    merge_there(&r, "feat/part", "main", "--no-ff");
    edit(&reqs, "feat/part", "state", "merged".into());
    land(&r, &f, &args(&["feat/part"]));
    commit_in(&r, &whole, "more.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/whole"]));
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/whole"]);
    assert!(files.contains("debug"), "{files} {doc}");
}

#[test]
fn an_amended_parent_main_got_without_its_landing_stays_out_of_its_child() {
    for how in ["merged by hand", "taken along"] {
        let r = gated();
        let f = Fakes::default();
        amended(&r, &f, "a, again");
        if how == "merged by hand" {
            r.git(&["merge", "-q", "--ff-only", "feat/a"]);
        } else {
            r.git(&["branch", "feat/c", "feat/a"]);
            commit_on(&r, "feat/c", "c.txt");
            land(&r, &f, &args(&["feat/c"]));
        }
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        assert!(!doc["plan"]["items"][0]["drops"].is_null(), "{how} {doc}");
        let files = on_main(&r);
        assert!(
            files.contains("b.txt") && !files.contains("debug"),
            "{how}: {files}"
        );
    }
}

#[test]
fn on_a_host_an_amended_parent_merged_by_hand_stays_out_of_its_child() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    amended(&r, &f, "a, again");
    r.git(&["push", "-q", "origin", "feat/a:main"]);
    r.git(&["fetch", "-q", "origin"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
    assert!(
        files.contains("b.txt") && !files.contains("debug"),
        "{files}"
    );
}

#[test]
fn a_branch_keeps_its_own_commit_that_another_started_from_and_amended() {
    for how in ["apart", "together", "by hand", "host"] {
        let host = how == "host";
        let f = Fakes::default();
        let (r, reqs) = if host {
            let (r, reqs) = host_repo(&f);
            (r, Some(reqs))
        } else {
            let r = gated();
            fake_host(&r, &f);
            (r, None)
        };
        let b = provision(&r, &f, "feat/b");
        with_debug(&r, &b);
        r.git(&["push", "-q", "origin", "feat/b:refs/heads/feat/a"]);
        r.git(&["fetch", "-q", "origin"]);
        r.git(&["branch", "-q", "feat/a", "origin/feat/a"]);
        let a = provision(&r, &f, "feat/a");
        without_debug(&r, &a);
        commit_in(&r, &b, "b.txt");
        assert_eq!(along(&r, &f, "feat/b"), serde_json::json!([]));
        if how == "together" {
            land(&r, &f, &args(&["feat/a", "feat/b"]));
        } else if how == "by hand" {
            r.git(&["merge", "-q", "--ff-only", "feat/a"]);
            land(&r, &f, &args(&["feat/b"]));
        } else {
            if host {
                r.git(&["push", "-q", "--force", "origin", "feat/a"]);
            }
            let (_, doc) = land(&r, &f, &args(&["feat/a"]));
            let want = if host { "requested" } else { "landed" };
            assert_eq!(results(&doc), [want], "{doc}");
            if let Some(reqs) = &reqs {
                squash_merge(&r, reqs, "feat/a");
                land(&r, &f, &args(&["feat/a"]));
            }
            land(&r, &f, &args(&["feat/b"]));
        }
        let at = if host { "origin/feat/b" } else { "feat/b" };
        let files = r.git(&["ls-tree", "--name-only", at]);
        assert!(
            files.contains("b.txt") && files.contains("debug"),
            "{how}: {files}"
        );
        assert_eq!(on_main(&r).contains("b.txt"), !host, "{how}");
    }
}

#[test]
fn a_provisioned_child_is_told_when_its_parents_work_was_reverted() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let b = provision(&r, &f, "feat/b");
    r.git_in(&b, &["merge", "-q", "--ff-only", "feat/a"]);
    commit_in(&r, &b, "b.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["revert", "--no-edit", "HEAD"]);
    let mut dry = args(&["feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let told = &doc["plan"]["items"][0]["leaves_out"];
    assert_eq!(*told, serde_json::json!(["feat/a"]), "{doc}");
}

#[test]
fn reverted_work_is_told_by_the_branch_that_brought_it() {
    let r = gated();
    let f = Fakes::default();
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    land(&r, &f, &args(&["feat/a"]));
    let landed = r.tip("main");
    let x = provision(&r, &f, "feat/x");
    commit_in(&r, &x, "x.txt");
    land(&r, &f, &args(&["feat/x"]));
    r.git(&["revert", "--no-edit", landed.trim()]);
    let mut dry = args(&["feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let told = &doc["plan"]["items"][0]["leaves_out"];
    assert_eq!(*told, serde_json::json!(["feat/a"]), "{doc}");
}

// ---- What the printed plan says ---------------------------------------------

fn printed(r: &Repo, f: &Fakes, names: &[&str]) -> String {
    let mut dry = args(names);
    dry.dry_run = true;
    let (mut out, cap) = crate::testing::text();
    run(&r.env(f), &dry, &mut out).unwrap();
    cap.stdout()
}

#[test]
fn the_printed_plan_says_what_stays_out_goes_along_and_conflicts() {
    let r = gated();
    let f = Fakes::default();
    amended(&r, &f, "a, again");
    let old = r.git(&["rev-parse", "feat/b~1"]);
    let want = format!("leaves out {}, an earlier version of what", &old[..10]);
    let text = printed(&r, &f, &["feat/a", "feat/b"]);
    assert!(text.contains(&want), "{text}");
    land(&r, &f, &args(&["feat/a"]));
    let text = printed(&r, &f, &["feat/b"]);
    assert!(text.contains(&want), "{text}");
    r.git(&["revert", "--no-edit", "HEAD"]);
    let text = printed(&r, &f, &["feat/b"]);
    let want = "leaves out the commits of feat/a, which landed on main";
    assert!(text.contains(want), "{text}");

    r.branch("feat/low", "same.txt", "low\n");
    r.git(&["branch", "feat/top", "feat/low"]);
    commit_on(&r, "feat/top", "top.txt");
    r.write("same.txt", "main\n");
    r.commit_all("same");
    let text = printed(&r, &f, &["feat/top"]);
    assert!(
        text.contains("takes along the commits of feat/low"),
        "{text}"
    );
    assert!(text.contains("conflicts with main in same.txt"), "{text}");
}

#[test]
fn a_line_changed_again_since_the_child_was_made_is_not_told_of() {
    for landed in [false, true] {
        let r = gated();
        let f = Fakes::default();
        let a = provision(&r, &f, "feat/a");
        put(&r, &a, "same.txt", "one\n");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        commit_on(&r, "main", "since.txt");
        if landed {
            land(&r, &f, &args(&["feat/a"]));
            r.write("same.txt", "main\n");
            r.commit_all("later");
        } else {
            r.git_in(&a, &["rebase", "-q", "main"]);
            put(&r, &a, "same.txt", "two\n");
        }
        let mut dry = args(&["feat/a", "feat/b"][usize::from(landed)..]);
        dry.dry_run = true;
        let (_, doc) = land(&r, &f, &dry);
        let items = doc["plan"]["items"].as_array().unwrap();
        assert!(items.last().unwrap()["drops"].is_null(), "{landed} {doc}");
    }
}

#[test]
fn a_child_of_a_colleagues_newer_push_is_told_of_no_loss() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    let other = elsewhere(&r);
    let git = |x: &[&str]| r.git_in(&other, x);
    git(&["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    commit_in(&r, &other, "mate1.txt");
    git(&["push", "-q", "origin", "feat/a"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "-q", "--no-track", "feat/b", "origin/feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    commit_in(&r, &other, "mate2.txt");
    git(&["push", "-q", "origin", "feat/a"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert!(doc["plan"]["items"][0]["drops"].is_null(), "{doc}");
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
    assert!(
        files.contains("mate1") && files.contains("mate2"),
        "{files}"
    );
}

// ---- Commits taken out of a remote copy -------------------------------------

#[test]
fn a_push_undone_on_the_host_is_not_made_again() {
    for more in [false, true] {
        let f = Fakes::default();
        let (r, _reqs) = host_repo(&f);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        land(&r, &f, &args(&["feat/a"]));
        let first = remote_tip(&r, "feat/a");
        main_moves(&r, "since.txt");
        if more {
            commit_in(&r, &a, "secret.txt");
        }
        land(&r, &f, &args(&["feat/a"]));
        assert_ne!(remote_tip(&r, "feat/a"), first);
        r.git(&[
            "push",
            "-q",
            "--force",
            "origin",
            &format!("{first}:refs/heads/feat/a"),
        ]);
        let (_, doc) = land(&r, &f, &args(&["feat/a"]));
        // Undone when it only rebased, nothing was taken out.
        let want = if more { "held" } else { "pushed" };
        assert_eq!(results(&doc), [want], "{doc}");
        assert_eq!(remote_tip(&r, "feat/a") == first, more, "{doc}");
    }
}

#[test]
fn an_amend_since_does_not_put_back_what_was_taken_out() {
    for which in ["last", "first"] {
        let f = Fakes::default();
        let (r, _reqs) = host_repo(&f);
        let a = provision(&r, &f, "feat/a");
        for file in ["a.txt", "secret.txt", "c.txt"] {
            commit_in(&r, &a, file);
        }
        land(&r, &f, &args(&["feat/a"]));
        r.git(&[
            "push",
            "-q",
            "--force",
            "origin",
            "feat/a~2:refs/heads/feat/a",
        ]);
        let left = remote_tip(&r, "feat/a");
        if which == "last" {
            std::fs::write(a.join("c.txt"), "again\n").unwrap();
            r.git_in(&a, &["commit", "-qa", "--amend", "--no-edit"]);
        } else {
            // The one the remote copy still has is changed here.
            std::fs::write(a.join("a.txt"), "again\n").unwrap();
            r.git_in(&a, &["commit", "-qa", "--fixup", "HEAD~2"]);
            by_hand(
                &a,
                &[
                    "-c",
                    "sequence.editor=true",
                    "rebase",
                    "-qi",
                    "--autosquash",
                    "main",
                ],
            );
        }
        let (_, doc) = land(&r, &f, &args(&["feat/a"]));
        assert_eq!(results(&doc), ["held"], "{which} {doc}");
        let why = if which == "last" {
            "--rewrite-remote"
        } else {
            "the local branch lacks"
        };
        assert!(detail(&doc, 0).contains(why), "{doc}");
        assert_eq!(remote_tip(&r, "feat/a"), left, "{which}");
    }
}

#[test]
fn a_name_used_again_says_the_old_copy_merged_already() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let other = elsewhere(&r);
    let git = |x: &[&str]| r.git_in(&other, x);
    git(&["checkout", "-q", "-b", "feat/a", "origin/main"]);
    commit_in(&r, &other, "one.txt");
    commit_in(&r, &other, "two.txt");
    git(&["push", "-q", "origin", "feat/a"]);
    merge_there(&r, "feat/a", "main", "--squash");
    let a = provision(&r, &f, "feat/a");
    r.git_in(&a, &["reset", "-q", "--hard", "origin/main"]);
    commit_in(&r, &a, "new.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert!(detail(&doc, 0).contains("all on main already"), "{doc}");
    let next = doc["outcomes"][0]["next"][0].as_str().unwrap();
    assert_eq!(next, "git push origin --delete feat/a");
    r.git(&["push", "-q", "origin", "--delete", "feat/a"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
}

#[test]
fn a_copy_with_an_open_request_is_not_said_to_be_deletable() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "one.txt");
    commit_in(&r, &a, "two.txt");
    land(&r, &f, &args(&["feat/a"]));
    merge_there(&r, "feat/a", "main", "--squash");
    // Another clone's branch of that name, which never had the two.
    r.git(&["fetch", "-q", "origin"]);
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    commit_in(&r, &other, "three.txt");
    r.git_in(&other, &["push", "-q", "origin", "feat/a"]);
    merge_there(&r, "feat/a", "main", "--squash");
    r.git_in(&a, &["reset", "-q", "--hard", "origin/main"]);
    commit_in(&r, &a, "new.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert!(!doc.to_string().contains("--delete"), "{doc}");
}

// ---- Landed only on another branch ------------------------------------------

fn onto(b: &str) -> impl Fn(&[&str]) -> LandArgs + '_ {
    move |names| LandArgs {
        into: Some(b.into()),
        ..args(names)
    }
}

fn clean_all_landed(r: &Repo, f: &Fakes) -> serde_json::Value {
    let (mut out, cap) = json();
    let bare = crate::args::CleanArgs::default();
    crate::app::clean::run(&r.env(f), &bare, &mut out).unwrap();
    cap.json()
}

#[test]
fn a_branch_tried_on_staging_stays_until_its_own_target_has_it() {
    for (keep, home) in [(true, "landed"), (true, "merged"), (false, "")] {
        let r = Repo::new();
        let set = if keep {
            String::new()
        } else {
            "\n[land]\nkeep_until_target = false\n".into()
        };
        r.config(&format!("{GATED}{set}"));
        let f = Fakes::default();
        r.git(&["branch", "staging", "main"]);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        land(&r, &f, &onto("staging")(&["feat/a"]));
        let next = row_of(&r, &f, "feat/a")["next"].clone();
        let next = next.as_str().unwrap();
        let doc = clean_all_landed(&r, &f);
        assert_eq!(exists(&r, "feat/a"), keep, "{doc}");
        assert_eq!(a.exists(), keep, "{doc}");
        if !keep {
            assert_eq!(next, "git paw clean feat/a");
            continue;
        }
        assert!(
            next.starts_with("git paw land feat/a --into main"),
            "{next}"
        );
        let why = doc["cleaned"][0]["kept"].as_str().unwrap();
        assert!(
            why.contains("landed on staging and git-paw doesn't see it on main"),
            "{why}"
        );
        if home == "landed" {
            // Without a name, as the guide says.
            land(&r, &f, &every_branch());
        } else {
            r.git(&["merge", "-q", "--no-ff", "--no-edit", "staging"]);
        }
        assert_eq!(row_of(&r, &f, "feat/a")["next"], "git paw clean feat/a");
        clean_all_landed(&r, &f);
        assert!(!exists(&r, "feat/a") && !a.exists(), "{home}");
    }
}

#[test]
fn a_named_clean_or_all_still_takes_a_branch_that_is_only_on_staging() {
    for all in [false, true] {
        let r = gated();
        let f = Fakes::default();
        r.git(&["branch", "staging", "main"]);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        land(&r, &f, &onto("staging")(&["feat/a"]));
        let which = crate::args::CleanArgs {
            branches: if all {
                Vec::new()
            } else {
                vec!["feat/a".into()]
            },
            all,
            ..crate::args::CleanArgs::default()
        };
        let (mut out, _cap) = json();
        crate::app::clean::run(&r.env(&f), &which, &mut out).unwrap();
        assert!(!exists(&r, "feat/a") && !a.exists(), "{all}");
    }
}

#[test]
fn on_a_host_a_branch_merged_into_staging_stays_and_the_plan_says_how_to_go_on() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:staging"]);
    r.git(&["fetch", "-q", "origin"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &onto("staging")(&["feat/a"]));
    merge_there(&r, "feat/a", "staging", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    for recorded in [false, true] {
        if recorded {
            land(&r, &f, &every_branch());
        }
        let doc = clean_all_landed(&r, &f);
        assert!(exists(&r, "feat/a") && a.exists(), "{recorded} {doc}");
        assert!(!remote_tip(&r, "feat/a").is_empty(), "{recorded} {doc}");
    }
    let how = "to land it on main too: git paw land feat/a --into main";
    let text = printed(&r, &f, &["feat/a"]);
    assert!(text.contains(how), "{text}");
    let mut dry = every_branch();
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(doc["plan"]["others"], serde_json::json!([]), "{doc}");
    let out = doc["plan"]["left_out"].to_string();
    assert!(out.contains(how), "{doc}");
    land(&r, &f, &onto("main")(&["feat/a"]));
    assert_eq!(reqs.borrow()["feat/a"]["target"], "main");
}

#[test]
fn a_branch_put_on_main_alone_takes_nothing_of_staging_along() {
    let r = gated();
    let f = Fakes::default();
    r.git(&["branch", "staging", "main"]);
    let pay = provision(&r, &f, "feat/pay");
    commit_in(&r, &pay, "pay.txt");
    land(&r, &f, &onto("staging")(&["feat/pay"]));
    commit_on(&r, "staging", "direct.txt");
    let was = r.tip("staging");
    let a = provision(&r, &f, "feat/a");
    r.git_in(&a, &["reset", "-q", "--hard", "staging"]);
    commit_in(&r, &a, "a.txt");
    commit_on(&r, "main", "since.txt");
    land(&r, &f, &onto("staging")(&["feat/a"]));
    r.git_in(&a, &["rebase", "-q", "--onto", "main", was.trim()]);
    assert_eq!(along(&r, &f, "feat/a"), serde_json::json!([]));
}

#[test]
fn a_check_that_edits_a_tracked_file_is_told_from_one_that_leaves_a_new_one() {
    for (file, want) in [("base.txt", "git tracks"), ("new.txt", "neither tracks")] {
        let r = gated();
        let f = Fakes::default();
        r.write("base.txt", "base\n");
        r.commit_all("base");
        r.branch("feat/a", "a.txt", "a\n");
        f.procs.on(&["run-tests"], move |_, opts| {
            std::fs::write(opts.cwd.as_ref().unwrap().join(file), "formatted\n").unwrap();
            crate::testing::exits(0, "")
        });
        let (_, doc) = land(&r, &f, &args(&["feat/a"]));
        assert_eq!(results(&doc), ["held"], "{doc}");
        assert!(detail(&doc, 0).contains(want), "{doc}");
        assert_eq!(doc["outcomes"][0]["files"], serde_json::json!([file]));
    }
}

// ---- Git that fails or forgets ----------------------------------------------

#[test]
fn a_landed_commit_git_deleted_since_stops_no_landing_of_its_child() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let [a, _] = amended(&r, &f, "a, again");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    let landed = Landed::load(&*r.env(&f).store).unwrap().list[0].tip.clone();
    r.git(&["worktree", "remove", "--force", a.to_str().unwrap()]);
    r.git(&["branch", "-D", "feat/a"]);
    delete_there(&r, "feat/a");
    r.git(&["fetch", "-q", "--prune", "origin"]);
    r.git(&["reflog", "expire", "--expire=now", "--all"]);
    r.git(&["gc", "-q", "--prune=now"]);
    assert!(r.env(&f).git.tip(&landed).unwrap().is_none(), "it is gone");
    assert!(r.env(&f).git.merge_tree("main", &landed).is_err());
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
    assert!(
        files.contains("b.txt") && !files.contains("debug"),
        "{files}"
    );
}

// ---- By way of another branch, clone or colleague ---------------------------

#[test]
fn an_amended_parent_that_reached_main_through_staging_stays_out_of_its_child() {
    for how in ["land", "merge", "squash", "host"] {
        let f = Fakes::default();
        let host = how == "host";
        let (r, reqs) = if host {
            let (r, reqs) = host_repo(&f);
            r.git(&["push", "-q", "origin", "main:staging"]);
            r.git(&["fetch", "-q", "origin"]);
            (r, Some(reqs))
        } else {
            (gated(), None)
        };
        amended(&r, &f, "a, again");
        if let Some(reqs) = &reqs {
            land(&r, &f, &onto("staging")(&["feat/a"]));
            merge_there(&r, "feat/a", "staging", "--no-ff");
            edit(reqs, "feat/a", "state", "merged".into());
            land(&r, &f, &args(&["feat/a"]));
            merge_there(&r, "staging", "main", "--no-ff");
        } else {
            r.git(&["branch", "staging", "main"]);
            land(&r, &f, &onto("staging")(&["feat/a"]));
            match how {
                "land" => {
                    land(&r, &f, &args(&["staging"]));
                }
                "merge" => {
                    r.git(&["merge", "-q", "--no-ff", "--no-edit", "staging"]);
                }
                _ => {
                    // One commit for several, so it is none of them.
                    commit_on(&r, "staging", "other.txt");
                    r.git(&["merge", "-q", "--squash", "staging"]);
                    r.git(&["commit", "-q", "-m", "release"]);
                }
            }
        }
        assert!(host || on_main(&r).contains("a.txt"), "{how}");
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        let at = if host { "origin/feat/b" } else { "main" };
        let files = r.git(&["ls-tree", "--name-only", at]);
        assert!(
            files.contains("b.txt") && !files.contains("debug"),
            "{how}: {files} {doc}"
        );
    }
}

#[test]
fn an_amend_stays_out_of_a_child_that_was_fetched_at_its_parents_tip() {
    let r = gated();
    let f = Fakes::default();
    fake_host(&r, &f);
    let a = provision(&r, &f, "feat/a");
    with_debug(&r, &a);
    r.git(&["push", "-q", "origin", "feat/a:refs/heads/feat/b"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "-q", "feat/b", "origin/feat/b"]);
    commit_on(&r, "feat/b", "b.txt");
    without_debug(&r, &a);
    land(&r, &f, &args(&["feat/a"]));
    land(&r, &f, &args(&["feat/b"]));
    let files = on_main(&r);
    assert!(
        files.contains("b.txt") && !files.contains("debug"),
        "{files}"
    );
}

#[test]
fn a_parent_reset_to_a_colleagues_amend_keeps_its_child_and_leaves_the_old_out() {
    for merged in [false, true] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        let a = provision(&r, &f, "feat/a");
        with_debug(&r, &a);
        land(&r, &f, &args(&["feat/a"]));
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        let other = elsewhere(&r);
        r.git_in(&other, &["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
        without_debug(&r, &other);
        r.git_in(&other, &["push", "-q", "--force", "origin", "feat/a"]);
        r.git_in(&a, &["fetch", "-q", "origin"]);
        r.git_in(&a, &["reset", "-q", "--hard", "origin/feat/a"]);
        if merged {
            squash_merge(&r, &reqs, "feat/a");
            land(&r, &f, &args(&["feat/a"]));
        }
        land(&r, &f, &args(&["feat/b"]));
        let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
        assert!(
            files.contains("b.txt") && !files.contains("debug"),
            "{merged}: {files}"
        );
        let into = if merged { "main" } else { "feat/a" };
        assert_eq!(reqs.borrow()["feat/b"]["target"], into);
    }
}

#[test]
fn work_moved_to_a_new_branch_before_a_reset_to_the_remote_copy_lands_with_it() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    commit_in(&r, &a, "moved.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    push_elsewhere(&r, "feat/a", "mate.txt");
    r.git_in(&a, &["fetch", "-q", "origin"]);
    r.git_in(&a, &["reset", "-q", "--hard", "origin/feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    land(&r, &f, &args(&["feat/b"]));
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
    assert!(
        files.contains("moved.txt") && files.contains("b.txt"),
        "{files}"
    );
}

#[test]
fn a_commit_taken_out_stays_out_after_the_host_merged_main_in() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    let first = remote_tip(&r, "feat/a");
    commit_in(&r, &a, "secret.txt");
    land(&r, &f, &args(&["feat/a"]));
    let back = format!("{first}:refs/heads/feat/a");
    r.git(&["push", "-q", "--force", "origin", &back]);
    main_moves(&r, "since.txt");
    merge_there(&r, "main", "feat/a", "--no-ff");
    let left = remote_tip(&r, "feat/a");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert!(detail(&doc, 0).contains("--rewrite-remote"), "{doc}");
    assert_eq!(remote_tip(&r, "feat/a"), left);
}

#[test]
fn a_child_restacked_and_merged_from_another_clone_has_nothing_left_here() {
    for more in [false, true] {
        let f = Fakes::default();
        let (r, reqs, [_, b]) = two_high(&f);
        squash_merge(&r, &reqs, "feat/a");
        let other = elsewhere(&r);
        r.git_in(&other, &["checkout", "-q", "-B", "feat/b", "origin/feat/b"]);
        let onto = ["rebase", "-q", "--onto", "origin/main", "HEAD~1"];
        r.git_in(&other, &onto);
        r.git_in(&other, &["push", "-q", "--force", "origin", "feat/b"]);
        let head = r.git_in(&other, &["rev-parse", "HEAD"]);
        edit(&reqs, "feat/b", "target", "main".into());
        edit(&reqs, "feat/b", "head", head.trim().into());
        squash_merge(&r, &reqs, "feat/b");
        if more {
            commit_in(&r, &b, "more.txt");
        }
        let (_, doc) = land(&r, &f, &every_branch());
        assert_eq!(doc.to_string().contains("1 commit(s) since"), more, "{doc}");
        assert!(!doc.to_string().contains("2 commit(s) since"), "{doc}");
        clean(&r, &f);
        assert_eq!(exists(&r, "feat/b"), more, "{doc}");
    }
}

#[test]
fn the_plan_names_a_colleagues_branch_that_is_only_on_the_remote() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let other = elsewhere(&r);
    r.git_in(
        &other,
        &["checkout", "-q", "-b", "feat/base", "origin/main"],
    );
    commit_in(&r, &other, "base.txt");
    r.git_in(&other, &["push", "-q", "origin", "feat/base"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "-q", "--no-track", "feat/a", "origin/feat/base"]);
    commit_on(&r, "feat/a", "a.txt");
    let named = serde_json::json!(["origin/feat/base"]);
    assert_eq!(along(&r, &f, "feat/a"), named);
    // Pushed under another name, its own work is no one else's.
    r.branch("feat/own", "own.txt", "own\n");
    r.git(&["push", "-q", "origin", "feat/own:refs/heads/feat/other"]);
    commit_on(&r, "feat/own", "more.txt");
    assert_eq!(along(&r, &f, "feat/own"), serde_json::json!([]));
    merge_there(&r, "feat/base", "main", "--squash");
    assert_eq!(along(&r, &f, "feat/a"), serde_json::json!([]));
}

#[test]
fn a_branch_that_was_on_main_before_release_is_done() {
    let r = gated();
    let f = Fakes::default();
    let lines = |nine: &str, ten: &str| format!("1\n2\n{nine}\n{ten}\n");
    r.write("f.txt", &lines("9", "10"));
    r.commit_all("base");
    r.git(&["branch", "release", "main"]);
    r.git(&["checkout", "-q", "release"]);
    r.write("f.txt", &lines("nine", "10"));
    r.commit_all("release line");
    r.git(&["checkout", "-q", "main"]);
    let a = provision(&r, &f, "feat/a");
    std::fs::write(a.join("f.txt"), lines("9", "ten")).unwrap();
    r.git_in(&a, &["commit", "-qam", "a"]);
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = land(&r, &f, &onto("release")(&["feat/a"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    by_hand(&a, &["rebase", "-q", "release"]);
    std::fs::write(a.join("f.txt"), lines("nine", "ten")).unwrap();
    by_hand(&a, &["add", "f.txt"]);
    by_hand(&a, &["rebase", "--continue"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert_eq!(row_of(&r, &f, "feat/a")["next"], "git paw clean feat/a");
    clean(&r, &f);
    assert!(!exists(&r, "feat/a"));
}

#[test]
fn a_commit_after_main_that_is_only_on_staging_keeps_its_branch() {
    let r = gated();
    let f = Fakes::default();
    r.git(&["branch", "staging", "main"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    commit_in(&r, &a, "more.txt");
    land(&r, &f, &onto("staging")(&["feat/a"]));
    clean(&r, &f);
    assert!(exists(&r, "feat/a") && a.exists());
}

#[test]
fn a_worktree_deleted_by_hand_is_cleaned_up_though_its_branch_stays() {
    let r = gated();
    let f = Fakes::default();
    r.git(&["branch", "staging", "main"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &onto("staging")(&["feat/a"]));
    std::fs::remove_dir_all(&a).unwrap();
    let (_, doc) = clean(&r, &f);
    let kept = doc["cleaned"][0]["kept"].as_str().unwrap();
    assert!(kept.contains("worktree was already gone"), "{doc}");
    assert!(kept.contains("git paw land feat/a --into main"), "{doc}");
    assert!(!r.git(&["worktree", "list"]).contains("feat-a"), "{doc}");
    assert!(exists(&r, "feat/a"));
}

#[test]
fn removing_a_worktree_keeps_a_branch_that_is_only_on_staging() {
    for keep in [true, false] {
        let r = Repo::new();
        r.config(&format!("{GATED}\n[land]\nkeep_until_target = {keep}\n"));
        let f = Fakes::default();
        r.git(&["branch", "staging", "main"]);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        land(&r, &f, &onto("staging")(&["feat/a"]));
        let gone = crate::args::ProvisionArgs {
            remove: Some(a.to_str().unwrap().into()),
            delete: true,
            ..crate::args::ProvisionArgs::default()
        };
        crate::app::provision::run(&r.env(&f), &gone, &mut json().0).unwrap();
        assert!(!a.exists());
        assert_eq!(exists(&r, "feat/a"), keep);
    }
}

// ---- Found by breaking the code ----------------------------------------------

#[test]
fn a_squash_of_staging_into_main_lets_clean_go_on() {
    let r = gated();
    let f = Fakes::default();
    r.git(&["branch", "staging", "main"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    commit_in(&r, &a, "b.txt");
    land(&r, &f, &onto("staging")(&["feat/a"]));
    r.git(&["merge", "-q", "--squash", "staging"]);
    r.git(&["commit", "-q", "-m", "release"]);
    clean_all_landed(&r, &f);
    assert!(!exists(&r, "feat/a") && !a.exists());
}

#[test]
fn a_commit_merged_from_a_copy_without_a_log_is_its_own() {
    let r = gated();
    let f = Fakes::default();
    fake_host(&r, &f);
    r.git(&["push", "-q", "origin", "main"]);
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-b", "feat/a", "origin/main"]);
    with_debug(&r, &other);
    r.git_in(&other, &["push", "-q", "origin", "feat/a"]);
    let a = provision(&r, &f, "feat/a");
    // As after a clone, which logs nothing for the branches it finds.
    r.git(&["-c", "core.logAllRefUpdates=false", "fetch", "-q", "origin"]);
    assert!(!r.dir.join(".git/logs/refs/remotes/origin/feat/a").exists());
    r.git_in(&a, &["merge", "-q", "--ff-only", "origin/feat/a"]);
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    without_debug(&r, &a);
    land(&r, &f, &args(&["feat/a"]));
    land(&r, &f, &args(&["feat/b"]));
    assert!(!on_main(&r).contains("debug"), "{}", on_main(&r));
}

#[test]
fn a_child_landed_alone_keeps_the_work_of_an_amended_parent() {
    let r = gated();
    let f = Fakes::default();
    amended(&r, &f, "a, again");
    land(&r, &f, &args(&["feat/b"]));
    let files = on_main(&r);
    assert!(
        files.contains("a.txt") && files.contains("b.txt"),
        "{files}"
    );
}

#[test]
fn on_a_host_the_plan_names_what_an_amend_keeps_out_of_a_child() {
    for (sent, moved) in [(true, false), (true, true), (false, false), (false, true)] {
        let f = Fakes::default();
        let (r, _reqs) = host_repo(&f);
        let a = provision(&r, &f, "feat/a");
        with_debug(&r, &a);
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        let old = r.git(&["rev-parse", "feat/a"]);
        let both: &[&str] = &["feat/a", "feat/b"];
        land(&r, &f, &args(&both[..=usize::from(sent)]));
        if moved {
            main_moves(&r, "since.txt");
            r.git(&["fetch", "-q", "origin"]);
        }
        let mut dry = args(both);
        dry.dry_run = true;
        let (_, doc) = land(&r, &f, &dry);
        assert!(doc["plan"]["items"][1]["drops"].is_null(), "{sent} {doc}");
        without_debug(&r, &a);
        let (_, doc) = land(&r, &f, &args(both));
        let drops = &doc["plan"]["items"][1]["drops"];
        assert_eq!(drops, old.trim(), "{sent} {moved} {doc}");
        let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
        assert!(!files.contains("debug"), "{sent} {moved}: {files}");
    }
}

#[test]
fn an_own_branch_cleaned_by_name_after_staging_is_still_told_of() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:staging"]);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &onto("staging")(&["feat/a"]));
    merge_there(&r, "feat/a", "staging", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    land(&r, &f, &onto("staging")(&["feat/a"]));
    clean_named(&r, &f, &["feat/a"]);
    let mut dry = args(&[]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(doc["plan"]["others"], serde_json::json!([]), "{doc}");
    let left = doc["plan"]["left_out"].to_string();
    assert!(left.contains("git paw land feat/a --into main"), "{doc}");
}

#[test]
fn an_into_that_moves_none_of_the_branches_is_told() {
    let r = Repo::new();
    r.config(&format!(
        "{GATED}\n[branches.fix]\nname = \"fix/{{name}}\"\nland = \"release\"\n"
    ));
    let f = Fakes::default();
    r.git(&["branch", "release", "main"]);
    r.git(&["branch", "staging", "main"]);
    for (b, file) in [("fix/a", "a.txt"), ("fix/b", "b.txt"), ("feat/c", "c.txt")] {
        r.branch(b, file, "x\n");
    }
    let said = |names: &[&str]| {
        let mut dry = onto("staging")(names);
        dry.dry_run = true;
        let (mut out, cap) = crate::testing::text();
        run(&r.env(&f), &dry, &mut out).unwrap();
        format!("{}{}", cap.stdout(), cap.stderr())
    };
    assert!(said(&["fix/a", "fix/b"]).contains("moves none of these"));
    assert!(!said(&["fix/a", "feat/c"]).contains("moves none of these"));
    assert!(!said(&["fix/a"]).contains("moves none of these"));
}

#[test]
fn a_fetched_child_leaves_an_amend_out_when_its_parent_came_by_staging() {
    for host in [false, true] {
        let f = Fakes::default();
        let r = if host { host_repo(&f).0 } else { gated() };
        if !host {
            fake_host(&r, &f);
        }
        let a = provision(&r, &f, "feat/a");
        with_debug(&r, &a);
        r.git(&["push", "-q", "origin", "feat/a:refs/heads/feat/b"]);
        r.git(&["fetch", "-q", "origin"]);
        r.git(&["branch", "-q", "feat/b", "origin/feat/b"]);
        commit_on(&r, "feat/b", "b.txt");
        without_debug(&r, &a);
        // It is made on the first one still, as one started here would be.
        assert_eq!(along(&r, &f, "feat/b"), serde_json::json!(["feat/a"]));
        r.git(&["merge", "-q", "--no-ff", "--no-edit", "feat/a"]);
        if host {
            r.git(&["push", "-q", "origin", "main"]);
        }
        let mut all = args(&["feat/b"]);
        all.rewrite_remote = host;
        let (_, doc) = land(&r, &f, &all);
        let at = if host { "origin/feat/b" } else { "main" };
        let files = r.git(&["ls-tree", "--name-only", at]);
        assert!(
            files.contains("b.txt") && !files.contains("debug"),
            "{host}: {files} {doc}"
        );
    }
}

#[test]
fn a_fetched_child_leaves_out_what_an_amend_took_from_a_landed_parent_on_a_host() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    with_debug(&r, &a);
    r.git(&["push", "-q", "origin", "feat/a:refs/heads/feat/b"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "-q", "feat/b", "origin/feat/b"]);
    commit_on(&r, "feat/b", "b.txt");
    without_debug(&r, &a);
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    let mut all = args(&["feat/b"]);
    all.rewrite_remote = true;
    let (_, doc) = land(&r, &f, &all);
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
    assert!(
        files.contains("b.txt") && !files.contains("debug"),
        "{files} {doc}"
    );
}

#[test]
fn a_parent_reset_to_a_colleagues_amend_and_landed_here_leaves_the_old_out() {
    let r = gated();
    let f = Fakes::default();
    fake_host(&r, &f);
    r.git(&["push", "-q", "origin", "main"]);
    let a = provision(&r, &f, "feat/a");
    with_debug(&r, &a);
    r.git(&["push", "-q", "origin", "feat/a"]);
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    without_debug(&r, &other);
    r.git_in(&other, &["push", "-q", "--force", "origin", "feat/a"]);
    r.git_in(&a, &["fetch", "-q", "origin"]);
    r.git_in(&a, &["reset", "-q", "--hard", "origin/feat/a"]);
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let files = on_main(&r);
    assert!(
        files.contains("b.txt") && !files.contains("debug"),
        "{files} {doc}"
    );
}

#[test]
fn a_child_sent_into_its_parents_old_copy_is_not_said_to_leave_anything_out() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    with_debug(&r, &a);
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    without_debug(&r, &a);
    commit_on(&r, "feat/b", "more.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
    assert!(files.contains("debug"), "{files} {doc}");
    assert!(doc["plan"]["items"][0]["drops"].is_null(), "{doc}");
}

#[test]
fn a_branch_taken_off_main_again_and_landed_on_staging_is_kept() {
    let r = gated();
    let f = Fakes::default();
    r.git(&["branch", "staging", "main"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["reset", "-q", "--hard", "HEAD~1"]);
    land(&r, &f, &onto("staging")(&["feat/a"]));
    clean(&r, &f);
    assert!(exists(&r, "feat/a") && a.exists());
}

#[test]
fn a_landing_git_threw_away_the_commit_of_stops_nothing() {
    for how in ["fast-forward", "request"] {
        let r = gated();
        let f = Fakes::default();
        r.git(&["branch", "staging", "main"]);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        land(&r, &f, &onto("staging")(&["feat/a"]));
        let store = r.env(&f).store;
        let mut gone = Landed::load(&*store).unwrap().list.remove(0);
        gone.target = "main".into();
        gone.tip = "1234567890".repeat(4);
        gone.how = how.into();
        Landed::add(&*store, gone).unwrap();
        let next = row_of(&r, &f, "feat/a")["next"].to_string();
        assert!(next.contains("--into main"), "{how}: {next}");
        let (_, doc) = clean(&r, &f);
        assert!(exists(&r, "feat/a") && a.exists(), "{how}");
        assert!(!doc.to_string().contains("merge-base"), "{how}: {doc}");
    }
}

#[test]
fn a_branch_others_land_on_or_that_landed_is_not_named_as_a_colleagues() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:staging"]);
    r.git(&["fetch", "-q", "origin"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    land(&r, &f, &onto("staging")(&["feat/a"]));
    merge_there(&r, "feat/a", "staging", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    land(&r, &f, &onto("staging")(&["feat/a"]));
    clean_named(&r, &f, &["feat/a"]);
    assert!(!exists(&r, "feat/a"));
    // Its remote copy is still there, or is back.
    r.git(&["push", "-q", "origin", "feat/b~1:refs/heads/feat/a"]);
    r.git(&["fetch", "-q", "origin"]);
    let named = along(&r, &f, "feat/b");
    assert!(!named.to_string().contains("origin/"), "{named}");
}

#[test]
fn a_target_that_is_only_on_the_remote_is_not_named_as_a_colleagues() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let config = std::fs::read_to_string(r.dir.join(crate::config::REPO_FILE)).unwrap();
    r.config(&format!(
        "{config}\n[branches.fix]\nname = \"fix/{{name}}\"\nland = \"release\"\n"
    ));
    r.git(&["push", "-q", "origin", "main", "main:release"]);
    push_elsewhere(&r, "release", "line.txt");
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "-q", "--no-track", "fix/a", "origin/release"]);
    commit_on(&r, "fix/a", "a.txt");
    let mut dry = onto("main")(&["fix/a"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let named = &doc["plan"]["items"][0]["carries"];
    assert!(!named.to_string().contains("origin/"), "{doc}");
}

// ---- Work an amend can't account for -------------------------------------------

#[test]
fn work_amended_and_then_taken_off_the_parent_lands_with_the_child() {
    for (host, how) in [
        (false, "reset"),
        (false, "drop"),
        (true, "reset"),
        (true, "drop"),
        (true, "alone"),
    ] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        if !host {
            r.config(GATED);
            r.git(&["push", "-q", "origin", "main"]);
        }
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        r.git(&["push", "-q", "origin", "feat/a"]);
        r.git(&["fetch", "-q", "origin"]);
        commit_in(&r, &a, "moved.txt");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        std::fs::write(a.join("moved.txt"), "again\n").unwrap();
        r.git_in(&a, &["commit", "-q", "-a", "--amend", "--no-edit"]);
        if how == "drop" {
            commit_in(&r, &a, "later.txt");
            by_hand(&a, &["rebase", "-q", "--onto", "HEAD~2", "HEAD~1"]);
        } else {
            push_elsewhere(&r, "feat/a", "mate.txt");
            r.git_in(&a, &["fetch", "-q", "origin"]);
            r.git_in(&a, &["reset", "-q", "--hard", "origin/feat/a"]);
        }
        assert!(!a.join("moved.txt").exists(), "{how}");
        if how != "alone" {
            land(&r, &f, &args(&["feat/a"]));
            if host {
                squash_merge(&r, &reqs, "feat/a");
                land(&r, &f, &args(&["feat/a"]));
            }
        }
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        let at = if host { "origin/feat/b" } else { "main" };
        let files = r.git(&["ls-tree", "--name-only", at]);
        assert!(
            files.contains("moved.txt") && files.contains("b.txt"),
            "{host} {how}: {files} {doc}"
        );
    }
}

#[test]
fn what_an_amend_took_out_stays_out_however_the_commit_changed_after() {
    for how in ["author", "twice", "squashed", "rebased", "conflict"] {
        let r = gated();
        let f = Fakes::default();
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "first.txt");
        with_debug(&r, &a);
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        r.git_in(&a, &["rm", "-q", "debug.txt"]);
        let amend = |more: &[&str]| {
            let all = [&["commit", "-q", "--amend"], more].concat();
            r.git_in(&a, &all);
        };
        match how {
            "author" => amend(&["-m", "new", "--reset-author", "--date=2001-01-01T00:00:00Z"]),
            "twice" => {
                amend(&["-m", "once"]);
                std::fs::write(a.join("a.txt"), "a, again\n").unwrap();
                amend(&["-a", "-m", "twice"]);
            }
            "squashed" => {
                amend(&["-m", "fixup! first.txt"]);
                let squash = ["rebase", "-q", "-i", "--autosquash", "main"];
                by_hand(&a, &[&["-c", "sequence.editor=true"], &squash[..]].concat());
                assert_eq!(r.git(&["rev-list", "--count", "main..feat/a"]).trim(), "1");
            }
            _ => {
                amend(&["-m", "new"]);
                let file = if how == "conflict" {
                    "a.txt"
                } else {
                    "since.txt"
                };
                commit_on(&r, "main", file);
                by_hand(&a, &["rebase", "-q", "main"]);
                if how == "conflict" {
                    std::fs::write(a.join("a.txt"), "both\n").unwrap();
                    by_hand(&a, &["add", "a.txt"]);
                    by_hand(&a, &["rebase", "--continue"]);
                }
            }
        }
        land(&r, &f, &args(&["feat/a"]));
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        let files = on_main(&r);
        assert!(
            files.contains("b.txt") && !files.contains("debug"),
            "{how}: {files} {doc}"
        );
    }
}

#[test]
fn a_fetched_branch_keeps_its_commit_when_one_made_from_it_amended_that() {
    for twice in [false, true] {
        let r = gated();
        let f = Fakes::default();
        fake_host(&r, &f);
        r.git(&["push", "-q", "origin", "main"]);
        let other = elsewhere(&r);
        r.git_in(&other, &["checkout", "-q", "-b", "feat/b", "origin/main"]);
        with_debug(&r, &other);
        r.git_in(&other, &["push", "-q", "origin", "feat/b"]);
        r.git(&["fetch", "-q", "origin"]);
        r.git(&["branch", "-q", "feat/b", "origin/feat/b"]);
        r.git(&["branch", "-q", "feat/p", "feat/b"]);
        r.git(&["checkout", "-q", "feat/p"]);
        without_debug(&r, &r.dir);
        if twice {
            r.write("a.txt", "a, again\n");
            r.git(&["commit", "-q", "-a", "--amend", "--no-edit"]);
        }
        r.git(&["checkout", "-q", "main"]);
        // Neither is built on the other.
        assert_eq!(along(&r, &f, "feat/b"), serde_json::json!([]));
        r.git(&["merge", "-q", "--no-ff", "--no-edit", "feat/p"]);
        commit_on(&r, "feat/b", "b.txt");
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        if twice {
            // Both changed the same line.
            assert_eq!(results(&doc), ["held"], "{doc}");
            continue;
        }
        let files = on_main(&r);
        assert!(
            files.contains("b.txt") && files.contains("debug"),
            "{files} {doc}"
        );
    }
}

#[test]
fn a_branch_keeps_its_commit_when_a_copy_pushed_from_it_amended_that() {
    let r = gated();
    let f = Fakes::default();
    fake_host(&r, &f);
    r.git(&["push", "-q", "origin", "main"]);
    let b = provision(&r, &f, "feat/b");
    with_debug(&r, &b);
    r.git(&["push", "-q", "origin", "feat/b:feat/p"]);
    r.git(&["branch", "-q", "feat/p", "origin/feat/p"]);
    r.git(&["checkout", "-q", "feat/p"]);
    without_debug(&r, &r.dir);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--no-ff", "--no-edit", "feat/p"]);
    commit_in(&r, &b, "b.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let files = on_main(&r);
    assert!(
        files.contains("b.txt") && files.contains("debug"),
        "{files} {doc}"
    );
}

#[test]
fn a_line_an_amend_changed_stays_out_when_the_parent_was_squashed_after() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    with_debug(&r, &a);
    commit_in(&r, &a, "second.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    // The amend changes what the commit under it had; then both become one.
    without_debug(&r, &a);
    r.git_in(&a, &["commit", "-q", "--amend", "-m", "fixup! a one"]);
    let squash = ["rebase", "-q", "-i", "--autosquash", "main"];
    by_hand(&a, &[&["-c", "sequence.editor=true"], &squash[..]].concat());
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let files = on_main(&r);
    assert!(
        files.contains("b.txt") && !files.contains("debug"),
        "{files} {doc}"
    );
}

/// Makes the commands that start with `prefix` fail, whatever answers them now.
fn fails_first(f: &Fakes, prefix: &[&str]) {
    let prefix = prefix.iter().map(ToString::to_string).collect();
    let scripts = &mut f.procs.0.borrow_mut().scripts;
    scripts.insert(0, (prefix, Rc::new(|_, _| exits(1, ""))));
}

#[test]
fn a_host_that_fails_for_unknown_branches_is_asked_only_of_those_here() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let other = elsewhere(&r);
    r.git_in(
        &other,
        &["checkout", "-q", "-b", "feat/base", "origin/main"],
    );
    commit_in(&r, &other, "base.txt");
    r.git_in(&other, &["push", "-q", "origin", "feat/base"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "-q", "--no-track", "feat/a", "origin/feat/base"]);
    commit_on(&r, "feat/a", "a.txt");
    fails_first(&f, &["host", "state", "origin/feat/base"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    assert_eq!(reqs.borrow()["feat/a"]["target"], "main");
}

#[test]
fn a_long_lived_branch_doesnt_name_each_branch_merged_into_it() {
    for known in [true, false] {
        let f = Fakes::default();
        let (r, _reqs) = host_repo(&f);
        if known {
            let config = std::fs::read_to_string(r.dir.join(crate::config::REPO_FILE)).unwrap();
            r.config(&format!(
                "{config}\n[branches.feat]\nname = \"feat/{{name}}\"\nland = \"develop\"\n"
            ));
            r.git(&["push", "-q", "origin", "main"]);
        }
        let other = elsewhere(&r);
        r.git_in(&other, &["checkout", "-q", "-b", "develop", "origin/main"]);
        for n in 0..12 {
            commit_in(&r, &other, &format!("{n}.txt"));
            let to = format!("develop:refs/heads/team/{n}");
            r.git_in(&other, &["push", "-q", "origin", "develop", &to]);
        }
        r.git(&["fetch", "-q", "origin"]);
        r.git(&["branch", "-q", "--no-track", "fix/x", "origin/develop"]);
        r.git(&["branch", "-q", "develop", "origin/develop"]);
        commit_on(&r, "fix/x", "x.txt");
        for b in ["develop", "fix/x"] {
            let mut dry = onto("main")(&[b]);
            dry.dry_run = true;
            let (_, doc) = land(&r, &f, &dry);
            let item = &doc["plan"]["items"][0];
            let named = item["carries"].to_string();
            let count = named.matches("origin/team/").count();
            if known {
                assert_eq!(count, 0, "{b} {doc}");
                assert!(item["carries_more"].is_null(), "{b} {doc}");
                assert_eq!(named.contains("develop"), b != "develop", "{b} {doc}");
            } else {
                assert_eq!(count, 10, "{b} {doc}");
                // `develop` has the last one's tip itself.
                let more = if b == "develop" { 1 } else { 2 };
                assert_eq!(item["carries_more"], more, "{b} {doc}");
            }
        }
    }
}

#[test]
fn the_plan_says_when_it_names_none_of_many_remote_branches() {
    let r = gated();
    let f = Fakes::default();
    fake_host(&r, &f);
    r.git(&["push", "-q", "origin", "main"]);
    let other = elsewhere(&r);
    // The oldest one, and by name the last, so it isn't among those looked at.
    r.git_in(&other, &["checkout", "-q", "-b", "z/login", "origin/main"]);
    commit_in(&r, &other, "login.txt");
    r.git_in(&other, &["push", "-q", "origin", "z/login"]);
    r.git_in(&other, &["checkout", "-q", "-b", "x", "origin/main"]);
    commit_in(&r, &other, "gone.txt");
    r.git_in(&other, &["revert", "--no-edit", "HEAD"]);
    for n in 0..10 {
        let to = format!("x:refs/heads/team/{n}");
        r.git_in(&other, &["push", "-q", "origin", &to]);
    }
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "-q", "--no-track", "feat/x", "origin/z/login"]);
    r.git(&["checkout", "-q", "feat/x"]);
    r.git(&["merge", "-q", "origin/team/0"]);
    r.git(&["checkout", "-q", "main"]);
    let said = printed(&r, &f, &["feat/x"]);
    assert!(said.contains("1 branch(es) of the remote"), "{said}");
    let (_, doc) = land(&r, &f, &every_branch());
    let left = doc["plan"]["left_out"].to_string();
    assert!(left.contains("commits of up to 1 branch(es)"), "{doc}");
}

#[test]
fn an_amend_never_pushed_is_kept_by_the_branch_that_rescued_it() {
    for merged in [false, true] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        land(&r, &f, &args(&["feat/a"]));
        std::fs::write(a.join("good.txt"), "good\n").unwrap();
        r.git_in(&a, &["add", "good.txt"]);
        r.git_in(&a, &["commit", "-q", "--amend", "--no-edit"]);
        r.git(&["branch", "feat/rescue", "feat/a"]);
        push_elsewhere(&r, "feat/a", "mate.txt");
        r.git_in(&a, &["fetch", "-q", "origin"]);
        r.git_in(&a, &["reset", "-q", "--hard", "origin/feat/a"]);
        commit_on(&r, "feat/rescue", "more.txt");
        if merged {
            land(&r, &f, &args(&["feat/a"]));
            squash_merge(&r, &reqs, "feat/a");
            land(&r, &f, &args(&["feat/a"]));
        }
        let (_, doc) = land(&r, &f, &args(&["feat/rescue"]));
        let files = r.git(&["ls-tree", "--name-only", "origin/feat/rescue"]);
        assert!(
            files.contains("good.txt") && files.contains("more.txt"),
            "{merged}: {files} {doc}"
        );
        let told = &doc["plan"]["items"][0]["outdated"];
        assert_eq!(told[0][0], "feat/a", "{merged}: {doc}");
    }
}

#[test]
fn what_a_colleague_amended_stays_out_though_the_parent_had_more_here() {
    let r = gated();
    let f = Fakes::default();
    fake_host(&r, &f);
    r.git(&["push", "-q", "origin", "main"]);
    let a = provision(&r, &f, "feat/a");
    with_debug(&r, &a);
    r.git(&["push", "-q", "origin", "feat/a"]);
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    commit_in(&r, &a, "given-up.txt");
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    without_debug(&r, &other);
    r.git_in(&other, &["push", "-q", "--force", "origin", "feat/a"]);
    r.git_in(&a, &["fetch", "-q", "origin"]);
    r.git_in(&a, &["reset", "-q", "--hard", "origin/feat/a"]);
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let files = on_main(&r);
    assert!(
        files.contains("b.txt") && !files.contains("debug"),
        "{files} {doc}"
    );
}

#[test]
fn a_branch_moved_forward_onto_staging_still_has_to_reach_main() {
    let r = gated();
    let f = Fakes::default();
    r.git(&["branch", "staging", "main"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    commit_in(&r, &a, "more.txt");
    land(&r, &f, &onto("staging")(&["feat/a"]));
    commit_on(&r, "staging", "z.txt");
    by_hand(&a, &["rebase", "-q", "staging"]);
    assert_eq!(r.tip("feat/a"), r.tip("staging"));
    clean(&r, &f);
    assert!(exists(&r, "feat/a") && a.exists());
}

// ---- What the plan and status have to say --------------------------------------

#[test]
fn the_plan_warns_of_an_old_version_that_lands_with_a_child() {
    for how in ["amend alone", "soft", "moved"] {
        let r = gated();
        let f = Fakes::default();
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "first.txt");
        with_debug(&r, &a);
        let b = provision(&r, &f, "feat/b");
        r.git_in(&b, &["merge", "-q", "--ff-only", "feat/a"]);
        commit_in(&r, &b, "b.txt");
        let old = r.tip("feat/a").trim().to_string();
        let mut names = vec!["feat/a", "feat/b"];
        let mut dry = args(&names);
        dry.dry_run = true;
        let outdated = |dry: &LandArgs| {
            let (_, doc) = land(&r, &f, dry);
            let items = doc["plan"]["items"].as_array().unwrap();
            items.last().unwrap()["outdated"].clone()
        };
        assert_eq!(outdated(&dry), serde_json::json!([]), "{how}");
        match how {
            "amend alone" => {
                without_debug(&r, &a);
                assert_eq!(outdated(&dry), serde_json::json!([]), "left out");
                names.remove(0);
            }
            "soft" => {
                r.git_in(&a, &["reset", "-q", "--soft", "HEAD~1"]);
                r.git_in(&a, &["rm", "-q", "-f", "debug.txt"]);
                r.git_in(&a, &["commit", "-q", "-m", "a one, again"]);
            }
            _ => {
                r.git_in(&a, &["reset", "-q", "--hard", "HEAD~1"]);
            }
        }
        let mut dry = args(&names);
        dry.dry_run = true;
        let told = serde_json::json!([["feat/a", old]]);
        assert_eq!(outdated(&dry), told, "{how}");
        let (mut out, cap) = crate::testing::text();
        run(&r.env(&f), &dry, &mut out).unwrap();
        let said = cap.stdout();
        let step = format!("git rebase --onto feat/a {} feat/b", &old[..10]);
        let where_to = format!("first run in its worktree: {step}");
        assert!(said.contains(&where_to), "{said}");
        // Done as told, it stays out.
        by_hand(&b, &step.split(' ').skip(1).collect::<Vec<_>>());
        assert_eq!(outdated(&dry), serde_json::json!([]), "{how}");
        land(&r, &f, &args(&["feat/a", "feat/b"]));
        let files = on_main(&r);
        assert!(files.contains("b.txt") && !files.contains("debug"), "{how}");
    }
}

#[test]
fn a_merged_parents_remote_copy_stays_while_a_request_goes_into_it() {
    for fails in [true, false] {
        let f = Fakes::default();
        let (r, reqs, _) = two_high(&f);
        if fails {
            fails_first(&f, &["host", "retarget"]);
        } else {
            let config = std::fs::read_to_string(r.dir.join(crate::config::REPO_FILE)).unwrap();
            let lines = config.lines().filter(|l| !l.starts_with("retarget"));
            r.config(&lines.collect::<Vec<_>>().join("\n"));
            r.git(&["push", "-q", "origin", "main"]);
        }
        squash_merge(&r, &reqs, "feat/a");
        land(&r, &f, &args(&["feat/a", "feat/b"]));
        assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a");
        clean(&r, &f);
        r.git(&["fetch", "-q", "--prune", "origin"]);
        assert!(
            r.git(&["branch", "-r"]).contains("origin/feat/a"),
            "{fails}"
        );
        if fails {
            f.procs.0.borrow_mut().scripts.remove(0);
        }
        // Moved by the person, or by the next landing.
        edit(&reqs, "feat/b", "target", "main".into());
        land(&r, &f, &args(&["feat/b"]));
        clean(&r, &f);
        r.git(&["fetch", "-q", "--prune", "origin"]);
        assert!(
            !r.git(&["branch", "-r"]).contains("origin/feat/a"),
            "{fails}"
        );
    }
}

#[test]
fn a_merged_parents_remote_copy_goes_once_no_request_goes_into_it() {
    for with_the_parent in [true, false] {
        let f = Fakes::default();
        let (r, reqs, _) = two_high(&f);
        if with_the_parent {
            merge_there(&r, "feat/b", "feat/a", "--no-ff");
            edit(&reqs, "feat/b", "state", "merged".into());
            land(&r, &f, &args(&["feat/b"]));
        }
        squash_merge(&r, &reqs, "feat/a");
        // Otherwise this moves the request of `feat/b` itself.
        let named = ["feat/a", "feat/b"];
        land(&r, &f, &args(&named[..2 - usize::from(with_the_parent)]));
        let one = crate::args::CleanArgs {
            branches: vec!["feat/a".into()],
            ..crate::args::CleanArgs::default()
        };
        let (mut out, cap) = json();
        crate::app::clean::run(&r.env(&f), &one, &mut out).unwrap();
        let done = &cap.json()["cleaned"][0];
        // The host's own merge is there too then, which git-paw leaves.
        let kept = "its remote copy, which has commits git-paw didn't push";
        let kept = with_the_parent.then_some(kept);
        assert_eq!(done["kept"].as_str(), kept, "{done}");
        assert_eq!(done["deleted_remote"], !with_the_parent, "{done}");
    }
}

#[test]
fn a_shared_branch_that_got_the_target_on_the_host_is_taken_from_there() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let config = std::fs::read_to_string(r.dir.join(crate::config::REPO_FILE)).unwrap();
    r.config(&format!(
        "{config}\n[branches.feat]\nname = \"feat/{{name}}\"\nland = \"develop\"\n"
    ));
    r.git(&["push", "-q", "origin", "main", "main:develop"]);
    push_elsewhere(&r, "develop", "d.txt");
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "-q", "develop", "origin/develop"]);
    main_moves(&r, "hotfix.txt");
    let (_, doc) = land(&r, &f, &args(&["develop"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    merge_there(&r, "main", "develop", "--no-ff");
    // With a commit of its own here, or `main` ahead once more, it isn't.
    let old = r.tip("develop").trim().to_string();
    commit_on(&r, "develop", "own.txt");
    let (_, doc) = land(&r, &f, &args(&["develop"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    r.git(&["branch", "-f", "develop", &old]);
    main_moves(&r, "hotfix2.txt");
    let (_, doc) = land(&r, &f, &args(&["develop"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert_eq!(r.tip("develop").trim(), old, "{doc}");
    merge_there(&r, "main", "develop", "--no-ff");
    let (_, doc) = land(&r, &f, &args(&["develop"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    assert_eq!(r.tip("develop"), r.tip("origin/develop"));
    assert_eq!(reqs.borrow()["develop"]["target"], "main");
    // Nobody took that merge out again.
    let (_, doc) = land(&r, &f, &args(&["develop"]));
    assert_eq!(results(&doc), ["up_to_date"], "{doc}");
    // Behind a colleague's commit too, it gets all of that at once.
    push_elsewhere(&r, "develop", "e.txt");
    main_moves(&r, "hotfix3.txt");
    merge_there(&r, "main", "develop", "--no-ff");
    let (_, doc) = land(&r, &f, &args(&["develop"]));
    assert_ne!(results(&doc), ["held"], "{doc}");
    assert_eq!(r.tip("develop"), r.tip("origin/develop"));
}

#[test]
fn status_gives_no_steps_onto_a_parent_that_is_gone() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    r.git_in(&a, &["commit", "-q", "--allow-empty", "-m", "start"]);
    std::fs::write(a.join("f.txt"), "one\n").unwrap();
    r.git_in(&a, &["add", "f.txt"]);
    r.git_in(&a, &["commit", "-q", "-m", "a one"]);
    let b = provision(&r, &f, "feat/b");
    r.git_in(&b, &["merge", "-q", "--ff-only", "feat/a"]);
    let write = |wt: &std::path::Path, what: &str| {
        std::fs::write(wt.join("f.txt"), what).unwrap();
        r.git_in(wt, &["commit", "-q", "-a", "-m", what.trim()]);
    };
    write(&b, "b\n");
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    write(&a, "a\n");
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc)[1], "held", "{doc}");
    let steps = || row_of(&r, &f, "feat/b")["hold"]["next"].to_string();
    assert!(steps().contains("git rebase"), "{}", steps());
    squash_merge(&r, &reqs, "feat/a");
    r.git_in(&elsewhere(&r), &["push", "-q", "origin", ":feat/a"]);
    r.git(&["fetch", "-q", "--prune", "origin"]);
    assert!(!steps().contains("git rebase"), "{}", steps());
    assert!(steps().contains("git paw land feat/b"), "{}", steps());
    // What that landing says then stands.
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert!(steps().contains("--onto origin/main"), "{}", steps());
}

// ---- Found by the test review --------------------------------------------------

#[test]
fn an_amend_stays_out_of_a_child_put_on_its_parent_by_a_rebase() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    let b = provision(&r, &f, "feat/b");
    with_debug(&r, &a);
    r.git_in(&b, &["rebase", "-q", "feat/a"]);
    commit_in(&r, &b, "b.txt");
    without_debug(&r, &a);
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let files = on_main(&r);
    assert!(
        files.contains("b.txt") && !files.contains("debug"),
        "{files} {doc}"
    );
}

#[test]
fn an_amend_stays_out_when_a_landed_parent_went_on_and_was_merged_by_hand() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "first.txt");
    land(&r, &f, &args(&["feat/a"]));
    with_debug(&r, &a);
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    without_debug(&r, &a);
    r.git(&["merge", "-q", "--no-ff", "--no-edit", "feat/a"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let files = on_main(&r);
    assert!(
        files.contains("b.txt") && !files.contains("debug"),
        "{files} {doc}"
    );
}

#[test]
fn a_branch_merged_on_main_and_then_on_staging_is_done() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.git(&["push", "-q", "origin", "main:staging"]);
    r.git(&["fetch", "-q", "origin"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    commit_in(&r, &a, "two.txt");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
    std::fs::write(other.join("a.txt"), "someone changed it later\n").unwrap();
    r.git_in(&other, &["commit", "-qam", "later"]);
    r.git_in(&other, &["push", "-q", "origin", "main"]);
    r.git(&["fetch", "-q", "origin"]);
    land(&r, &f, &onto("staging")(&["feat/a"]));
    merge_there(&r, "feat/a", "staging", "--squash");
    edit(&reqs, "feat/a", "state", "merged".into());
    land(&r, &f, &onto("staging")(&["feat/a"]));
    let (_, doc) = clean(&r, &f);
    assert!(!exists(&r, "feat/a"), "{doc}");
}

#[test]
fn a_parent_commit_git_threw_away_doesnt_stop_a_merged_child() {
    let f = Fakes::default();
    let (r, reqs, _) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    squash_merge(&r, &reqs, "feat/b");
    let env = r.env(&f);
    let mut rec = BranchRec::load(&*env.store, "feat/b").unwrap();
    rec.parent_tip = Some("1234567890".repeat(4));
    rec.save(&*env.store).unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
}

#[test]
fn a_branch_keeps_its_rebased_commit_that_another_took_and_amended() {
    let r = gated();
    let f = Fakes::default();
    fake_host(&r, &f);
    let b = provision(&r, &f, "feat/b");
    with_debug(&r, &b);
    commit_on(&r, "main", "since.txt");
    r.git_in(&b, &["rebase", "-q", "main"]);
    r.git(&["push", "-q", "origin", "feat/b:refs/heads/feat/a"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "-q", "feat/a", "origin/feat/a"]);
    let a = provision(&r, &f, "feat/a");
    without_debug(&r, &a);
    commit_in(&r, &b, "b.txt");
    r.git(&["merge", "-q", "--ff-only", "feat/a"]);
    land(&r, &f, &args(&["feat/b"]));
    let files = r.git(&["ls-tree", "--name-only", "feat/b"]);
    assert!(
        files.contains("b.txt") && files.contains("debug"),
        "{files}"
    );
}

#[test]
fn an_into_with_nothing_to_land_says_nothing_of_it() {
    let r = gated();
    let f = Fakes::default();
    r.git(&["branch", "staging", "main"]);
    let mut dry = onto("staging")(&[]);
    dry.dry_run = true;
    let (mut out, cap) = crate::testing::text();
    let _ = run(&r.env(&f), &dry, &mut out);
    let said = format!("{}{}", cap.stdout(), cap.stderr());
    assert!(!said.contains("moves none"), "{said}");
}

#[test]
fn work_under_an_amended_commit_that_was_taken_off_lands_with_the_child() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "first.txt");
    commit_in(&r, &a, "second.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.git_in(&a, &["commit", "-q", "--amend", "-m", "new"]);
    by_hand(&a, &["rebase", "-q", "--onto", "main", "HEAD~1"]);
    assert!(!a.join("first.txt").exists());
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert!(on_main(&r).contains("first.txt"), "{doc}");
}

#[test]
fn what_an_amend_took_out_stays_out_when_a_part_of_the_rest_went_too() {
    for alone in [true, false] {
        let r = gated();
        let f = Fakes::default();
        let a = provision(&r, &f, "feat/a");
        r.git_in(&a, &["commit", "-q", "--allow-empty", "-m", "start"]);
        commit_in(&r, &a, "first.txt");
        std::fs::write(a.join("scratch.txt"), "s\n").unwrap();
        r.git_in(&a, &["add", "scratch.txt"]);
        with_debug(&r, &a);
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        without_debug(&r, &a);
        r.git_in(&a, &["rm", "-q", "scratch.txt"]);
        r.git_in(&a, &["commit", "-q", "-m", "tidy"]);
        // Both become one with another message, as `git rebase -i` does.
        by_hand(
            &a,
            &[
                "-c",
                "sequence.editor=sed -i.bak '/^exec/d;s/^pick/fixup/;1s/^fixup/pick/;$a\\\nexec git -c user.name=t -c user.email=t@example.com commit -q --amend -m tidied'",
                "rebase",
                "-q",
                "-i",
                "main",
            ],
        );
        let now = r.git(&["log", "--format=%s", "main..feat/a"]);
        assert_eq!(now.trim(), "tidied");
        let mut doc = serde_json::Value::Null;
        if alone {
            land(&r, &f, &args(&["feat/a"]));
        } else {
            doc = land(&r, &f, &args(&["feat/a", "feat/b"])).1;
        }
        if alone {
            doc = land(&r, &f, &args(&["feat/b"])).1;
        }
        let files = on_main(&r);
        assert!(
            files.contains("b.txt") && !files.contains("debug"),
            "{files} {doc}"
        );
        let items = doc["plan"]["items"].as_array().unwrap();
        assert!(items.last().unwrap()["drops"].is_string(), "{doc}");
    }
}

#[test]
fn what_a_fixup_took_out_of_a_landed_parent_stays_out_of_its_child() {
    for host in [false, true] {
        let f = Fakes::default();
        let (r, _reqs) = host_repo(&f);
        if !host {
            r.config(GATED);
            r.git(&["push", "-q", "origin", "main"]);
        }
        let a = provision(&r, &f, "feat/a");
        with_debug(&r, &a);
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        commit_in(&r, &a, "more.txt");
        r.git_in(&a, &["rm", "-q", "debug.txt"]);
        r.git_in(&a, &["commit", "-q", "-m", "fixup! a one"]);
        let squash = ["rebase", "-q", "-i", "--autosquash", "main"];
        by_hand(&a, &[&["-c", "sequence.editor=true"], &squash[..]].concat());
        land(&r, &f, &args(&["feat/a"]));
        if !host {
            clean(&r, &f);
        }
        let (_, doc) = land(&r, &f, &args(&["feat/b"]));
        let on = if host { "origin/feat/b" } else { "main" };
        let files = r.git(&["ls-tree", "--name-only", on]);
        assert!(
            files.contains("b.txt") && !files.contains("debug"),
            "{host}: {files} {doc}"
        );
        assert!(doc["plan"]["items"][0]["drops"].is_string(), "{doc}");
    }
}

#[test]
fn the_plan_warns_of_an_amend_it_cant_follow() {
    for how in ["made before the branch", "all of it went"] {
        let r = gated();
        let f = Fakes::default();
        let first = how == "made before the branch";
        r.git(&[
            "checkout",
            "-q",
            if first { "--detach" } else { "-bfeat/a" },
        ]);
        commit_in(&r, &r.dir, "first.txt");
        with_debug(&r, &r.dir);
        if first {
            r.git(&["checkout", "-q", "-b", "feat/a"]);
        }
        let old = r.tip("feat/a").trim().to_string();
        r.git(&["branch", "feat/b", "feat/a"]);
        without_debug(&r, &r.dir);
        if !first {
            r.git(&["rm", "-q", "a.txt"]);
            commit_in(&r, &r.dir, "other.txt");
            let into_first = "sequence.editor=sed -i.bak '2,3s/^pick/fixup/'";
            by_hand(&r.dir, &["-c", into_first, "rebase", "-q", "-i", "main"]);
            assert_eq!(r.git(&["rev-list", "--count", "main..feat/a"]).trim(), "1");
        }
        r.git(&["checkout", "-q", "main"]);
        commit_on(&r, "feat/b", "b.txt");
        let mut dry = args(&["feat/a", "feat/b"]);
        dry.dry_run = true;
        let (_, doc) = land(&r, &f, &dry);
        let items = doc["plan"]["items"].as_array().unwrap();
        let told = |b: &str| &items.iter().find(|i| i["branch"] == b).unwrap()["outdated"];
        let want = serde_json::json!([["feat/a", old]]);
        assert_eq!(*told("feat/b"), want, "{how}: {doc}");
        assert_eq!(*told("feat/a"), serde_json::json!([]), "{how}: {doc}");
    }
}

#[test]
fn a_branch_isnt_built_on_one_that_gave_up_the_amended_commit() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "moved.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!(["feat/a"]));
    r.git_in(&a, &["commit", "-q", "--amend", "-m", "new"]);
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!(["feat/a"]));
    commit_in(&r, &a, "later.txt");
    by_hand(&a, &["rebase", "-q", "--onto", "main", "HEAD~1"]);
    assert_eq!(along(&r, &f, "feat/b"), serde_json::json!([]));
}

#[test]
fn what_a_colleague_amended_stays_out_in_a_clone_without_logs_of_the_copy() {
    let r = gated();
    let f = Fakes::default();
    fake_host(&r, &f);
    r.git(&["push", "-q", "origin", "main"]);
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-b", "feat/a", "origin/main"]);
    with_debug(&r, &other);
    r.git_in(&other, &["push", "-q", "origin", "feat/a"]);
    // As after a clone, which logs nothing for the branches it finds.
    r.git(&["-c", "core.logAllRefUpdates=false", "fetch", "-q", "origin"]);
    let a = r.tmp.path().join("a");
    let at = a.to_str().unwrap();
    r.git(&["worktree", "add", "-q", "-b", "feat/a", at, "origin/feat/a"]);
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    commit_in(&r, &a, "given-up.txt");
    without_debug(&r, &other);
    r.git_in(&other, &["push", "-q", "--force", "origin", "feat/a"]);
    r.git_in(
        &a,
        &[
            "-c",
            "core.logAllRefUpdates=always",
            "fetch",
            "-q",
            "origin",
        ],
    );
    r.git_in(&a, &["reset", "-q", "--hard", "origin/feat/a"]);
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let files = on_main(&r);
    assert!(
        files.contains("b.txt") && !files.contains("debug"),
        "{files} {doc}"
    );
}

#[test]
fn the_plan_warns_of_no_old_version_without_need() {
    let r = gated();
    let f = Fakes::default();
    let told = |b: &str| {
        let mut dry = args(&[b]);
        dry.dry_run = true;
        land(&r, &f, &dry).1["plan"]["items"][0]["outdated"].clone()
    };
    // Committed on `main` by mistake and moved to a branch.
    commit_on(&r, "main", "moved.txt");
    r.git(&["branch", "feat/x", "main"]);
    r.git(&["reset", "-q", "--hard", "HEAD~1"]);
    assert_eq!(told("feat/x"), serde_json::json!([]));
    // Or on another feature, that goes on with something else.
    let c = provision(&r, &f, "feat/c");
    commit_in(&r, &c, "c.txt");
    commit_in(&r, &c, "fix.txt");
    r.git(&["branch", "feat/fix", "feat/c"]);
    r.git_in(&c, &["reset", "-q", "--hard", "HEAD~1"]);
    assert_eq!(told("feat/fix"), serde_json::json!([]));
    commit_in(&r, &c, "more.txt");
    assert_eq!(told("feat/fix"), serde_json::json!([]));
    // Redone with the same work.
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.git_in(&a, &["reset", "-q", "--soft", "HEAD~1"]);
    r.git_in(&a, &["commit", "-q", "-m", "a better name"]);
    assert_eq!(told("feat/b"), serde_json::json!([]));
    // Another branch's own, amended on one that was moved forward onto it.
    let own = provision(&r, &f, "feat/own");
    commit_in(&r, &own, "own.txt");
    let copy = provision(&r, &f, "feat/d");
    r.git_in(&copy, &["merge", "-q", "--ff-only", "feat/own"]);
    r.git_in(&copy, &["mv", "own.txt", "other.txt"]);
    r.git_in(&copy, &["commit", "-q", "--amend", "--no-edit"]);
    commit_in(&r, &own, "next.txt");
    assert_eq!(told("feat/own"), serde_json::json!([]));
}

#[test]
fn what_a_landing_leaves_out_is_not_said_to_go_along() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    commit_in(&r, &a, "a-two.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    commit_on(&r, "main", "since.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git_in(&a, &["reset", "-q", "--hard", "main~2"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let told = &doc["plan"]["items"][0]["outdated"];
    assert_eq!(*told, serde_json::json!([]), "{doc}");
}

#[test]
fn what_the_first_of_two_amends_took_out_stays_out_when_the_second_redid_the_rest() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    with_debug(&r, &a);
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.git_in(&a, &["rm", "-q", "debug.txt"]);
    r.git_in(&a, &["commit", "-q", "--amend", "--no-edit"]);
    r.git_in(&a, &["rm", "-q", "a.txt"]);
    std::fs::write(a.join("instead.txt"), "all new\n").unwrap();
    r.git_in(&a, &["add", "instead.txt"]);
    r.git_in(&a, &["commit", "-q", "--amend", "-m", "another way"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["landed"; 2], "{doc}");
    let on_main = r.git(&["ls-tree", "--name-only", "main"]);
    assert!(!on_main.contains("debug.txt"), "{on_main}");
}

#[test]
fn on_a_host_a_redone_commit_that_stays_out_is_not_said_to_go_along() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "first.txt");
    with_debug(&r, &a);
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    land(&r, &f, &args(&["feat/a", "feat/b"]));
    r.git_in(&a, &["reset", "-q", "--soft", "HEAD~1"]);
    r.git_in(&a, &["rm", "-q", "-f", "debug.txt"]);
    r.git_in(&a, &["commit", "-q", "-m", "a one, again"]);
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let item = &doc["plan"]["items"][0];
    assert_eq!(item["outdated"], serde_json::json!([]), "{doc}");
    assert!(item["drops"].is_string(), "{doc}");
    let files = r.git(&["ls-tree", "--name-only", "origin/feat/b"]);
    assert!(!files.contains("debug"), "{files}");
}

#[test]
fn the_warning_names_the_last_of_several_given_up_commits() {
    let r = gated();
    let f = Fakes::default();
    let a = provision(&r, &f, "feat/a");
    for file in ["one.txt", "two.txt", "three.txt"] {
        commit_in(&r, &a, file);
    }
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    let last = r.tip("feat/a").trim().to_string();
    r.git_in(&a, &["reset", "-q", "--hard", "HEAD~2"]);
    let mut dry = args(&["feat/a", "feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let told = &doc["plan"]["items"][1]["outdated"];
    assert_eq!(*told, serde_json::json!([["feat/a", last]]), "{doc}");
}

#[test]
fn the_plan_says_how_many_more_colleagues_branches_there_are() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-b", "work", "origin/main"]);
    for n in 0..12 {
        commit_in(&r, &other, &format!("{n}.txt"));
        let to = format!("work:refs/heads/team/{n}");
        r.git_in(&other, &["push", "-q", "origin", &to]);
    }
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "-q", "--no-track", "fix/x", "origin/team/11"]);
    commit_on(&r, "fix/x", "x.txt");
    let mut dry = args(&["fix/x"]);
    dry.dry_run = true;
    let (mut out, cap) = crate::testing::text();
    run(&r.env(&f), &dry, &mut out).unwrap();
    let said = cap.stdout();
    assert!(said.contains("and of up to 2 more on the remote"), "{said}");
}

/// Runs the first step of a hold that has `start`, from there on.
fn follow(r: &Repo, wt: &std::path::Path, doc: &serde_json::Value, start: &str) {
    let steps = doc["outcomes"].as_array().unwrap().iter();
    let mut steps = steps.flat_map(|o| o["next"].as_array().unwrap());
    let step = steps.find_map(|s| s.as_str().unwrap().split_once(start));
    let rest = step.unwrap_or_else(|| panic!("no {start}: {doc}")).1;
    let rest = rest.split(',').next().unwrap();
    let words = start.split(' ').skip(1).chain(rest.split(' '));
    r.git_in(wt, &words.filter(|w| !w.is_empty()).collect::<Vec<_>>());
}

#[test]
fn the_steps_to_keep_a_merge_dont_bring_back_what_the_parent_gave_up() {
    for how in ["amended", "redone", "folded", "given up"] {
        let r = gated();
        let f = Fakes::default();
        let a = provision(&r, &f, "feat/a");
        with_debug(&r, &a);
        let b = provision(&r, &f, "feat/b");
        // The merge that has a change of its own is the child's or the parent's.
        let of_parent = ["folded", "given up"].contains(&how);
        if !of_parent {
            r.git_in(&b, &["merge", "-q", "--ff-only", "feat/a"]);
            commit_in(&r, &b, "b.txt");
        }
        commit_on(&r, "main", "m.txt");
        let at = if of_parent { &a } else { &b };
        r.git_in(at, &["merge", "-q", "--no-commit", "--no-ff", "main"]);
        put(&r, at, "in-merge.txt", "kept\n");
        commit_on(&r, "main", "since.txt");
        // What the merge brought from main may be undone there since.
        r.git(&["rm", "-q", "m.txt"]);
        r.git(&["commit", "-q", "-m", "undo m"]);
        if of_parent {
            r.git_in(&b, &["merge", "-q", "--ff-only", "feat/a"]);
            commit_in(&r, &b, "b.txt");
        }
        match how {
            "amended" => without_debug(&r, &a),
            "redone" | "given up" => {
                r.git_in(&a, &["reset", "-q", "--hard", "main~3"]);
                put(&r, &a, "a.txt", "another way\n");
            }
            _ => {
                let (_, doc) = land(&r, &f, &args(&["feat/a"]));
                r.git_in(&a, &["reset", "-q", "--soft", "main~2"]);
                r.git_in(&a, &["rm", "-q", "-f", "debug.txt"]);
                r.git_in(&a, &["commit", "-q", "-m", "one"]);
                follow(&r, &b, &doc, "git rebase --onto feat/a");
            }
        }
        let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
        if !of_parent {
            assert_eq!(results(&doc), ["landed", "held"], "{how}: {doc}");
        }
        if how == "amended" {
            follow(&r, &b, &doc, "git merge main");
            follow(&r, &b, &doc, "git reset --soft");
            r.git_in(&b, &["commit", "-q", "-m", "one"]);
            let (_, doc) = land(&r, &f, &args(&["feat/b"]));
            assert_eq!(results(&doc), ["landed"], "{how}: {doc}");
        }
        if how == "redone" {
            let merge = ["merge", "-q", "-X", "ours", "main"];
            r.git_in(&b, &merge);
            assert!(
                doc.to_string().contains("git merge main, git reset"),
                "{doc}"
            );
            follow(&r, &b, &doc, "git reset --soft");
            r.git_in(&b, &["commit", "-q", "-m", "one"]);
            follow(&r, &b, &doc, "git rebase --onto main");
            let (_, doc) = land(&r, &f, &args(&["feat/b"]));
            assert_eq!(results(&doc), ["landed"], "{how}: {doc}");
        }
        if how == "given up" {
            assert!(doc.to_string().contains("feat/a had that merge"), "{doc}");
            follow(&r, &b, &doc, "git rebase --onto main");
            let (_, doc) = land(&r, &f, &args(&["feat/b"]));
            assert_eq!(results(&doc), ["landed"], "{how}: {doc}");
        }
        let on_main = r.git(&["ls-tree", "--name-only", "main"]);
        assert!(on_main.contains("b.txt"), "{how}: {on_main}");
        assert!(!on_main.contains("debug.txt"), "{how}: {on_main}");
        assert!(!on_main.contains("m.txt"), "{how}: {on_main}");
        let kept = on_main.contains("in-merge.txt");
        assert_eq!(kept, how != "given up", "{how}: {on_main}");
    }
}

#[test]
fn the_steps_to_keep_a_merge_go_back_no_further_than_what_the_target_has() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    merge_there(&r, "feat/a", "main", "--no-ff");
    edit(&reqs, "feat/a", "state", "merged".into());
    main_moves(&r, "m.txt");
    r.git(&["fetch", "-q", "origin"]);
    r.git_in(
        &b,
        &["merge", "-q", "--no-commit", "--no-ff", "origin/main"],
    );
    put(&r, &b, "in-merge.txt", "kept\n");
    main_moves(&r, "since.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["landed", "held"], "{doc}");
    let next = doc["outcomes"][1]["next"].to_string();
    let step = "git reset --soft $(git merge-base origin/main HEAD), then git commit";
    assert!(next.contains(step), "{next}");
}

#[test]
fn a_branch_that_landed_by_way_of_its_parent_stays_landed() {
    for how in ["merged", "closed", "merged without it"] {
        let merged = how != "closed";
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        land(&r, &f, &args(&["feat/a", "feat/b"]));
        merge_there(&r, "feat/b", "feat/a", "--squash");
        edit(&reqs, "feat/b", "state", "merged".into());
        land(&r, &f, &args(&["feat/a", "feat/b"]));
        clean(&r, &f);
        if how == "merged without it" {
            let other = elsewhere(&r);
            let back = "origin/feat/a~1:refs/heads/feat/a";
            r.git_in(&other, &["push", "-q", "--force", "origin", back]);
            r.git_in(&a, &["reset", "-q", "--hard", "HEAD~1"]);
        }
        if merged {
            squash_merge(&r, &reqs, "feat/a");
            let head = r.tip("feat/a").trim().to_string();
            edit(&reqs, "feat/a", "head", head.into());
        } else {
            edit(&reqs, "feat/a", "state", "closed".into());
        }
        r.git(&["push", "-q", "origin", ":feat/a"]);
        let (_, landed) = land(&r, &f, &args(&["feat/a"]));
        let (_, gone) = clean_named(&r, &f, &["feat/a"]);
        if !merged {
            r.git(&["branch", "-D", "feat/a"]);
        }
        assert!(!exists(&r, "feat/a"), "{how}: {landed} {gone}");
        // Whatever becomes of that work there later.
        let other = elsewhere(&r);
        r.git_in(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
        put(&r, &other, "b.txt", "rewritten\n");
        r.git_in(&other, &["push", "-q", "origin", "main"]);
        r.git(&["fetch", "-q", "origin"]);
        let row = row_of(&r, &f, "feat/b");
        assert_eq!(row["landed"], how == "merged", "{how}: {row}");
    }
}

#[test]
fn a_branch_that_landed_by_way_of_its_parent_stays_landed_when_clean_hears_of_it_first() {
    // The host tells where its request went, or can't be asked.
    for (told, on) in [(true, &["feat/a", "main"][..]), (false, &["main"])] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        land(&r, &f, &args(&["feat/a", "feat/b"]));
        let how = if told { "--squash" } else { "--no-ff" };
        merge_unseen(&r, "feat/b", "feat/a", how);
        merge_unseen(&r, "feat/a", "main", how);
        for b in ["feat/a", "feat/b"] {
            edit(&reqs, b, "state", "merged".into());
        }
        if !told {
            silent_on(&f, "feat/b");
            r.git(&["fetch", "-q", "origin"]);
        }
        let other = elsewhere(&r);
        let head = r.git_in(&other, &["rev-parse", "origin/feat/a"]);
        edit(&reqs, "feat/a", "head", head.trim().into());
        r.git_in(&other, &["push", "-q", "origin", ":feat/a", ":feat/b"]);
        let (_, gone) = clean(&r, &f);
        assert!(!exists(&r, "feat/a"), "{told}: {gone}");
        let home = load(&r, &f, "feat/b").target.unwrap();
        assert_eq!(home, "main", "{told}: {gone}");
        let list = Landed::load(&*r.env(&f).store).unwrap().list;
        let noted = list.iter().filter(|l| l.branch == "feat/b");
        let noted: Vec<_> = noted.map(|l| &*l.target).collect();
        assert_eq!(noted, on, "{told}: {gone}");
    }
}

/// `feat/a`, with `feat/b` on it, tried on `staging`, which has a commit that
/// `main` lacks; and `feat/c`, which has nothing of it.
fn tried_on_staging(f: &Fakes) -> Repo {
    let r = gated();
    r.git(&["branch", "staging"]);
    commit_on(&r, "staging", "unreleased.txt");
    let a = provision(&r, f, "feat/a");
    commit_in(&r, &a, "a.txt");
    let mut into = args(&["feat/a"]);
    into.into = Some("staging".into());
    let (_, doc) = land(&r, f, &into);
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let b = provision(&r, f, "feat/b");
    r.git_in(&b, &["merge", "-q", "--ff-only", "feat/a"]);
    commit_in(&r, &b, "b.txt");
    let apart = provision(&r, f, "feat/c");
    commit_in(&r, &apart, "c.txt");
    r
}

#[test]
fn a_landing_of_all_leaves_out_what_would_bring_stagings_work_along() {
    let f = Fakes::default();
    let r = tried_on_staging(&f);
    let (exit, doc) = land(&r, &f, &every_branch());
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(doc["outcomes"].as_array().unwrap().len(), 1, "{doc}");
    assert_eq!(doc["outcomes"][0]["branch"], "feat/c", "{doc}");
    let left = doc["plan"]["left_out"].to_string();
    assert!(
        left.contains("the commits of staging to main too"),
        "{left}"
    );
    assert!(left.contains("waits on feat/a"), "{left}");
    let on_main = r.git(&["ls-tree", "--name-only", "main"]);
    assert!(!on_main.contains("unreleased.txt"), "{on_main}");
    // Named, it is meant.
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
}

#[test]
fn at_a_terminal_it_asks_before_it_brings_stagings_work_along() {
    for (yes, named) in [(true, true), (false, true), (true, false), (false, false)] {
        let f = Fakes::default();
        let r = tried_on_staging(&f);
        f.ask.answering(&[if yes { "y" } else { "n" }]);
        let which = args(&["feat/a", "feat/b", "feat/c"]);
        let (exit, doc) = land(&r, &f, &if named { which } else { every_branch() });
        let landed = doc["outcomes"].as_array().unwrap().len();
        assert_eq!(landed, if yes { 3 } else { 1 }, "{doc}");
        let short = named && !yes;
        let want = if short {
            Exit::StoppedShort
        } else {
            Exit::Done
        };
        assert_eq!(exit, want, "{doc}");
        let on_main = r.git(&["ls-tree", "--name-only", "main"]);
        assert_eq!(on_main.contains("unreleased.txt"), yes, "{on_main}");
    }
}

#[test]
fn a_release_takes_the_work_of_the_branch_its_type_starts_from_unasked() {
    let r = gated();
    let f = Fakes::default();
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    let types =
        "[branches.release]\nname = \"release/{name}\"\nbase = \"develop\"\nland = \"main\"\n";
    r.config(&(config + types));
    r.git(&["branch", "develop"]);
    r.git(&["branch", "feat/a", "develop"]);
    commit_on(&r, "feat/a", "a.txt");
    r.git(&["checkout", "-q", "develop"]);
    r.git(&["merge", "-q", "--no-ff", "feat/a"]);
    r.git(&["checkout", "-q", "main"]);
    commit_on(&r, "develop", "d.txt");
    r.git(&["branch", "release/one", "develop"]);
    commit_on(&r, "release/one", "notes.txt");
    // Nor about a long-lived branch itself.
    f.ask.answering(&["n"]);
    let mut on = args(&["develop"]);
    on.into = Some("staging".into());
    r.git(&["branch", "staging"]);
    let (_, doc) = land(&r, &f, &on);
    assert_eq!(doc["plan"]["items"][0]["carries"][0], "feat/a", "{doc}");
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let (_, doc) = land(&r, &f, &args(&["release/one"]));
    let along = doc["plan"]["items"][0]["carries"].to_string();
    assert!(
        along.contains("feat/a") && along.contains("develop"),
        "{doc}"
    );
    assert_eq!(results(&doc), ["landed"], "{doc}");
}

#[test]
fn it_asks_too_before_a_given_up_commit_or_a_colleagues_work_goes_along() {
    for what in ["given up", "colleague"] {
        let f = Fakes::default();
        let r = gated();
        if what == "given up" {
            let a = provision(&r, &f, "feat/a");
            with_debug(&r, &a);
            r.git(&["branch", "feat/b", "feat/a"]);
            commit_on(&r, "feat/b", "b.txt");
            r.git_in(&a, &["reset", "-q", "--hard", "HEAD~1"]);
            commit_in(&r, &a, "another-way.txt");
        } else {
            fake_host(&r, &f);
            r.git(&["push", "-q", "origin", "main"]);
            push_elsewhere(&r, "main", "theirs.txt");
            let other = elsewhere(&r);
            r.git_in(
                &other,
                &["push", "-q", "-f", "origin", "main~1:refs/heads/main"],
            );
            r.git_in(
                &other,
                &["push", "-q", "origin", "main:refs/heads/team/next"],
            );
            r.git(&["fetch", "-q", "origin"]);
            r.git(&["branch", "-q", "--no-track", "feat/b", "origin/team/next"]);
            commit_on(&r, "feat/b", "b.txt");
        }
        let before = r.tip("main");
        let (_, doc) = land(&r, &f, &every_branch());
        let left = doc["plan"]["left_out"].to_string();
        assert!(
            left.contains("name it to land all of that"),
            "{what}: {doc}"
        );
        f.ask.answering(&["n"]);
        let one = args(&["feat/b"]);
        assert!(run(&r.env(&f), &one, &mut text().0).is_err(), "{what}");
        let on_main = r.git(&["ls-tree", "--name-only", "main"]);
        assert!(!on_main.contains("b.txt"), "{what}: {on_main}");
        assert_eq!(what == "colleague", r.tip("main") == before, "{what}");
        // Asked once for a stack.
        r.git(&["branch", "feat/c", "feat/b"]);
        commit_on(&r, "feat/c", "c.txt");
        f.ask.answering(&["y"]);
        let (_, doc) = land(&r, &f, &args(&["feat/b", "feat/c"]));
        assert_eq!(results(&doc), ["landed"; 2], "{what}: {doc}");
    }
}

#[test]
fn on_a_host_a_landing_of_all_opens_the_request_that_shows_what_goes_along() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    to_develop(&r, true);
    commit_on(&r, "develop", "d.txt");
    r.git(&["push", "-q", "origin", "develop"]);
    r.git(&["branch", "fix/x", "develop"]);
    commit_on(&r, "fix/x", "x.txt");
    let (_, doc) = land(&r, &f, &args(&["fix/x"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    commit_on(&r, "fix/x", "more.txt");
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(doc["plan"]["items"][0]["carries"][0], "develop", "{doc}");
    assert_eq!(results(&doc), ["pushed"], "{doc}");
}

#[test]
fn work_that_arrives_after_the_plan_waits_for_the_next_landing() {
    for named in [true, false] {
        let r = gated();
        let f = Fakes::default();
        r.git(&["branch", "staging"]);
        commit_on(&r, "staging", "unreleased.txt");
        for b in ["feat/a", "feat/b"] {
            let file = format!("{}.txt", b.replace('/', "-"));
            r.branch(b, &file, "one\n");
        }
        r.git(&["branch", "feat/c", "feat/b"]);
        commit_on(&r, "feat/c", "c.txt");
        // The agent of feat/b goes on while the checks of feat/a run.
        let main = r.dir.clone();
        f.procs.on(&["run-tests"], move |_, _| {
            by_hand(
                &main,
                &["fetch", "-q", ".", "staging:refs/heads/feat/b", "-f"],
            );
            exits(0, "")
        });
        let which = args(&["feat/a", "feat/b", "feat/c"]);
        let (exit, doc) = land(&r, &f, &if named { which } else { every_branch() });
        assert_eq!(exit, Exit::StoppedShort, "{doc}");
        assert_eq!(results(&doc), ["landed", "skipped", "skipped"], "{doc}");
        let why = doc["outcomes"][1]["detail"].to_string();
        assert!(why.contains("changed after this plan was made"), "{doc}");
        let on_main = r.git(&["ls-tree", "--name-only", "main"]);
        assert!(on_main.contains("feat-a.txt"), "{on_main}");
        assert!(!on_main.contains("unreleased.txt"), "{on_main}");
    }
}

#[test]
fn a_long_lived_branch_lands_after_what_the_same_landing_put_on_it() {
    // Somebody else's commit on it meanwhile is no part of the plan.
    for theirs in [false, true] {
        let (r, f) = (gated(), Fakes::default());
        let on = "[branches.feature]\nbase = \"develop\"\nland = \"develop\"";
        r.config(&GATED.replace("[branches.feature]", on));
        r.git(&["branch", "develop"]);
        r.git(&["branch", "feat/x", "develop"]);
        commit_on(&r, "feat/x", "x.txt");
        commit_on(&r, "develop", "one.txt");
        r.branch("fix/a", "a.txt", "a\n");
        if theirs {
            let was = r.tip("develop").trim().to_string();
            r.git(&["branch", "other", "develop"]);
            commit_on(&r, "other", "theirs.txt");
            let main = r.dir.clone();
            first(&f, "run-tests", move || {
                let to = ["update-ref", "refs/heads/develop", "other", &was];
                by_hand(&main, &to);
                exits(0, "")
            });
        }
        let which: &[&str] = &["fix/a", "feat/x", "develop"];
        let (exit, doc) = land(&r, &f, &args(&which[usize::from(!theirs)..]));
        let last = if theirs { "skipped" } else { "landed" };
        let ended = ["landed", "landed", last];
        assert_eq!(results(&doc), ended[usize::from(!theirs)..], "{doc}");
        assert_eq!(exit == Exit::Done, !theirs, "{doc}");
    }
}

#[test]
fn a_branch_deleted_after_the_plan_is_skipped_with_what_is_built_on_it() {
    let (r, f) = (gated(), Fakes::default());
    r.branch("feat/a", "a.txt", "a\n");
    r.branch("feat/b", "b.txt", "b\n");
    r.git(&["branch", "feat/c", "feat/b"]);
    commit_on(&r, "feat/c", "c.txt");
    let main = r.dir.clone();
    f.procs.on(&["run-tests"], move |_, _| {
        by_hand(&main, &["branch", "-q", "-D", "feat/b"]);
        exits(0, "")
    });
    let (exit, doc) = land(&r, &f, &every_branch());
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert_eq!(results(&doc), ["landed", "skipped", "skipped"], "{doc}");
    let why = doc["outcomes"][1]["detail"].to_string();
    assert!(why.contains("gone since this plan was made"), "{doc}");
    assert!(!r.dir.join("b.txt").exists());
}

#[test]
fn what_a_cleaned_parent_gave_up_is_still_asked_about() {
    let f = Fakes::default();
    let r = gated();
    let a = provision(&r, &f, "feat/a");
    for (file, text) in [("app.txt", "one\ntwo\nthree\n"), ("debug.txt", "KEY\n")] {
        std::fs::write(a.join(file), text).unwrap();
        r.git_in(&a, &["add", file]);
    }
    r.git_in(&a, &["commit", "-q", "-m", "a one"]);
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    without_debug(&r, &a);
    std::fs::create_dir(a.join("src")).unwrap();
    r.git_in(&a, &["mv", "app.txt", "src/app.txt"]);
    r.git_in(&a, &["commit", "-q", "-m", "move it"]);
    r.git_in(&a, &["reset", "-q", "--soft", "main"]);
    r.git_in(&a, &["commit", "-q", "-m", "tidied"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    clean_named(&r, &f, &["feat/a"]);
    assert!(!exists(&r, "feat/a"));
    let before = r.tip("main");
    let (_, doc) = land(&r, &f, &every_branch());
    let left = doc["plan"]["left_out"].to_string();
    assert!(left.contains("which feat/a gave up, to main too"), "{doc}");
    assert_eq!(r.tip("main"), before);
    // The step it prints names the target, as the parent is gone.
    let said = printed(&r, &f, &["feat/b"]);
    assert!(said.contains("git rebase --onto main "), "{said}");
}

#[test]
fn a_plan_for_the_host_tells_what_a_cleaned_parent_gave_up() {
    // Whether a landing saw the merge before `clean` did.
    for seen in [true, false] {
        tells_what_a_cleaned_parent_gave_up(seen);
    }
}

fn tells_what_a_cleaned_parent_gave_up(seen: bool) {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    for (file, text) in [("app.txt", "one\ntwo\nthree\n"), ("debug.txt", "KEY\n")] {
        std::fs::write(a.join(file), text).unwrap();
        r.git_in(&a, &["add", file]);
    }
    r.git_in(&a, &["commit", "-q", "-m", "a one"]);
    let old = r.tip("feat/a");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    without_debug(&r, &a);
    std::fs::create_dir(a.join("src")).unwrap();
    r.git_in(&a, &["mv", "app.txt", "src/app.txt"]);
    r.git_in(&a, &["commit", "-q", "-m", "move it"]);
    r.git_in(&a, &["reset", "-q", "--soft", "main"]);
    r.git_in(&a, &["commit", "-q", "-m", "tidied"]);
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    if seen {
        let (_, doc) = land(&r, &f, &args(&["feat/a"]));
        assert_eq!(results(&doc), ["landed"], "{doc}");
    }
    clean_named(&r, &f, &["feat/a"]);
    assert!(!exists(&r, "feat/a"));
    let list = Landed::load(&*r.env(&f).store).unwrap().list;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0].target, "main");
    let mut dry = args(&["feat/b"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let told = &doc["plan"]["items"][0]["outdated"];
    assert_eq!(told, &serde_json::json!([["feat/a", old]]), "{doc}");
}

#[test]
fn a_task_branch_that_a_fix_landed_on_is_asked_about_too() {
    let f = Fakes::default();
    let r = gated();
    r.git(&["branch", "staging"]);
    commit_on(&r, "staging", "unreleased.txt");
    r.branch("feat/search", "s.txt", "s\n");
    r.git(&["branch", "fix/typo", "feat/search"]);
    commit_on(&r, "fix/typo", "typo.txt");
    for (b, on) in [("fix/typo", "feat/search"), ("feat/search", "staging")] {
        let mut into = args(&[b]);
        into.into = Some(on.into());
        let (_, doc) = land(&r, &f, &into);
        assert_eq!(results(&doc), ["landed"], "{doc}");
    }
    let (_, doc) = land(&r, &f, &every_branch());
    let left = doc["plan"]["left_out"].to_string();
    assert!(left.contains("the commits of staging to main too"), "{doc}");
    let on_main = r.git(&["ls-tree", "--name-only", "main"]);
    assert!(!on_main.contains("unreleased.txt"), "{on_main}");
}

/// Lands every branch without a terminal, and expects that nothing was left out.
fn all_land(r: &Repo, f: &Fakes, how_many: usize, why: &str) {
    let (_, doc) = land(r, f, &every_branch());
    assert_eq!(results(&doc), vec!["landed"; how_many], "{why}: {doc}");
    let left = doc["plan"]["left_out"].to_string();
    assert!(!left.contains("it would take"), "{why}: {doc}");
}

#[test]
fn nothing_is_asked_about_what_stays_out_or_is_the_branchs_own() {
    // The bottom of a stack of three was amended.
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    with_debug(&r, &a);
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.git(&["branch", "feat/c", "feat/b"]);
    commit_on(&r, "feat/c", "c.txt");
    without_debug(&r, &a);
    let mut dry = every_branch();
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    for item in doc["plan"]["items"].as_array().unwrap() {
        assert_eq!(item["outdated"], serde_json::json!([]), "{doc}");
    }
    all_land(&r, &f, 3, "amended");
    let on_main = r.git(&["ls-tree", "--name-only", "main"]);
    assert!(!on_main.contains("debug.txt"), "{on_main}");

    // Two were tried on `staging`, which has nothing but them.
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "staging"]);
    r.branch("feat/a", "a.txt", "a\n");
    r.branch("feat/b", "b.txt", "b\n");
    let mut into = args(&["feat/a", "feat/b"]);
    into.into = Some("staging".into());
    land(&r, &f, &into);
    commit_on(&r, "main", "m.txt");
    land(&r, &f, &args(&["feat/a"]));
    all_land(&r, &f, 1, "staging");

    // Its own backup.
    let (r, f) = (gated(), Fakes::default());
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["branch", "backup", "feat/a"]);
    commit_on(&r, "feat/a", "more.txt");
    all_land(&r, &f, 1, "backup");

    // A mark on a commit that its own rebase made.
    let (r, f) = (gated(), Fakes::default());
    r.branch("feat/a", "a.txt", "a\n");
    commit_on(&r, "feat/a", "more.txt");
    commit_on(&r, "main", "m.txt");
    r.git(&["checkout", "-q", "feat/a"]);
    r.git(&["rebase", "-q", "main"]);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["branch", "half", "feat/a~1"]);
    all_land(&r, &f, 1, "rebased");

    // It landed here before the last landings were undone.
    let (r, f) = (gated(), Fakes::default());
    r.branch("feat/a", "a.txt", "a\n");
    commit_on(&r, "main", "m.txt");
    all_land(&r, &f, 1, "at first");
    r.git(&["reset", "-q", "--hard", "HEAD~2"]);
    commit_on(&r, "feat/a", "more.txt");
    all_land(&r, &f, 1, "undone");
}

#[test]
fn a_merge_commit_alone_is_no_work_that_goes_along() {
    let (r, f) = (gated(), Fakes::default());
    to_develop(&r, false);
    commit_on(&r, "develop", "d.txt");
    // A release leaves a merge commit on `main` that `develop` lacks.
    r.git(&["merge", "-q", "--no-ff", "-m", "release", "develop"]);
    r.branch("feat/a", "a.txt", "a\n");
    all_land(&r, &f, 1, "released");
    r.write("hot.txt", "h\n");
    r.commit_all("hotfix");
    r.branch("feat/b", "b.txt", "b\n");
    let (_, doc) = land(&r, &f, &every_branch());
    let left = doc["plan"]["left_out"].to_string();
    assert!(left.contains("the commits of main to develop"), "{doc}");
}

#[test]
fn only_the_branch_the_work_came_from_is_named_and_not_a_backup() {
    let (r, f) = (gated(), Fakes::default());
    r.branch("other", "theirs.txt", "o\n");
    r.git(&["branch", "feat/a", "other"]);
    commit_on(&r, "feat/a", "a.txt");
    r.git(&["branch", "backup", "feat/a"]);
    commit_on(&r, "feat/a", "more.txt");
    let (_, doc) = land(&r, &f, &every_branch());
    let left = doc["plan"]["left_out"].to_string();
    assert!(left.contains("the commits of other to main too"), "{doc}");
}

#[test]
fn a_branch_without_a_type_that_others_land_on_takes_all_it_has() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "next"]);
    r.branch("feat/a", "a.txt", "a\n");
    let mut into = args(&["feat/a"]);
    into.into = Some("next".into());
    land(&r, &f, &into);
    r.branch("feat/q", "q.txt", "q\n");
    r.git(&["checkout", "-q", "next"]);
    r.git(&["merge", "-q", "--no-edit", "feat/q"]);
    r.git(&["checkout", "-q", "main"]);
    f.ask.answering(&["n"]);
    let mut dry = args(&["next"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    let along = &doc["plan"]["items"][0]["carries"];
    assert_eq!(along, &serde_json::json!(["feat/q"]), "{doc}");
    run(&r.env(&f), &args(&["next"]), &mut text().0).unwrap();
    let asked = f.ask.0.borrow().asked.clone();
    assert!(asked.is_empty(), "{asked:?}");
    assert!(r.dir.join("q.txt").exists() && r.dir.join("a.txt").exists());
}

#[test]
fn what_a_branch_only_started_from_is_not_what_it_gave_up() {
    let (r, f) = (gated(), Fakes::default());
    // Both start from one that is gone since, so that no log says whose it was.
    r.branch("feat/old", "old.txt", "old\n");
    r.git(&["branch", "feat/b", "feat/old"]);
    r.git(&["checkout", "-q", "-b", "feat/p", "feat/old"]);
    commit_in(&r, &r.dir, "p.txt");
    r.git(&["rebase", "-q", "--onto", "main", "feat/old"]);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["branch", "-q", "-D", "feat/old"]);
    commit_on(&r, "feat/b", "more.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let told = &doc["plan"]["items"][0]["outdated"];
    assert_eq!(told, &serde_json::json!([]), "{doc}");
}

#[test]
fn what_a_cleaned_branch_gave_up_and_another_was_moved_to_is_that_ones_own() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "x.txt");
    // Another tool moves the commit to a branch of its own.
    r.git(&["branch", "feat/b", "main"]);
    let x = r.tip("feat/a");
    r.git(&["update-ref", "refs/heads/feat/b", x.trim()]);
    r.git_in(&a, &["reset", "-q", "--hard", "main"]);
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    clean_named(&r, &f, &["feat/a"]);
    assert!(!exists(&r, "feat/a"));
    commit_on(&r, "feat/b", "b.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let told = &doc["plan"]["items"][0]["outdated"];
    assert_eq!(told, &serde_json::json!([]), "{doc}");
}

#[test]
fn what_the_remotes_copy_of_the_target_has_is_no_colleagues() {
    let (r, f) = (gated(), Fakes::default());
    fake_host(&r, &f);
    r.git(&["push", "-q", "origin", "main"]);
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-b", "team/x", "origin/main"]);
    commit_in(&r, &other, "theirs.txt");
    r.git_in(&other, &["push", "-q", "origin", "team/x"]);
    merge_there(&r, "team/x", "main", "--no-ff");
    r.git(&["branch", "-q", "--no-track", "feat/a", "origin/main"]);
    commit_on(&r, "feat/a", "a.txt");
    all_land(&r, &f, 1, "merged there");
}

#[test]
fn a_plan_with_a_branch_left_out_names_it_no_more() {
    let f = Fakes::default();
    let r = tried_on_staging(&f);
    f.ask.answering(&["n"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b", "feat/c"]));
    assert_eq!(doc["plan"]["command"], "git paw land feat/c", "{doc}");
}

#[test]
fn a_branch_left_out_asks_for_no_restack_of_another() {
    let f = Fakes::default();
    let r = tried_on_staging(&f);
    r.branch("feat/d", "a.txt", "d\n");
    commit_on(&r, "feat/d", "d2.txt");
    let after = |dry: bool| {
        let mut which = args(&["feat/a", "feat/d"]);
        which.dry_run = dry;
        let (_, doc) = land(&r, &f, &which);
        let items = doc["plan"]["items"].as_array().unwrap().clone();
        let d = items.into_iter().find(|i| i["branch"] == "feat/d");
        d.unwrap()["restack_after"].clone()
    };
    assert_eq!(after(true), "feat/a");
    f.ask.answering(&["n"]);
    assert!(after(false).is_null());
}

#[test]
fn the_hold_for_a_merge_names_no_branch_that_others_land_on() {
    let (r, f) = (gated(), Fakes::default());
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    commit_on(&r, "main", "m.txt");
    r.git_in(&b, &["merge", "-q", "--no-commit", "--no-ff", "main"]);
    put(&r, &b, "in-merge.txt", "kept\n");
    r.git(&["branch", "staging"]);
    r.git(&["branch", "feat/c", "feat/b"]);
    commit_on(&r, "feat/c", "c.txt");
    let mut into = args(&["feat/b"]);
    into.into = Some("staging".into());
    let (_, doc) = land(&r, &f, &into);
    assert_eq!(results(&doc), ["landed"], "{doc}");
    commit_on(&r, "main", "since.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let next = doc["outcomes"][0]["next"].to_string();
    assert!(next.contains("out of feat/c, where"), "{doc}");
}

#[test]
fn work_given_up_after_staging_had_it_is_asked_about() {
    for how in ["reset", "deleted", "committed there"] {
        let (r, f) = (gated(), Fakes::default());
        r.git(&["branch", "staging"]);
        if how == "committed there" {
            commit_on(&r, "staging", "z.txt");
        } else {
            r.branch("feat/z", "z.txt", "z\n");
            // Its landing has to rebase the next one.
            let mut into = args(&["feat/z"]);
            into.into = Some("staging".into());
            land(&r, &f, &into);
        }
        r.branch("feat/a", "a.txt", "a\n");
        let mut into = args(&["feat/a"]);
        into.into = Some("staging".into());
        let (_, doc) = land(&r, &f, &into);
        assert_eq!(results(&doc), ["landed"], "{how}: {doc}");
        if how != "committed there" {
            r.git(&["branch", "-q", "-D", "feat/z"]);
        }
        if how == "reset" {
            r.git(&["branch", "-q", "-f", "staging", "main"]);
        } else {
            r.git(&["branch", "-q", "-D", "staging"]);
        }
        let (_, doc) = land(&r, &f, &every_branch());
        let left = doc["plan"]["left_out"].to_string();
        assert!(
            left.contains("the commits of staging to main too"),
            "{how}: {doc}"
        );
        let on_main = r.git(&["ls-tree", "--name-only", "main"]);
        assert!(!on_main.contains("z.txt"), "{how}: {on_main}");
    }
}

#[test]
fn a_childs_own_copy_of_what_its_parent_amended_is_told_of() {
    for how in [
        "amended",
        "fixed up",
        "added to",
        "by a tool",
        "unchanged",
        "cherry-picked",
        "picked later",
    ] {
        let (r, f) = (gated(), Fakes::default());
        let a = provision(&r, &f, "feat/a");
        with_debug(&r, &a);
        commit_in(&r, &a, "more.txt");
        r.git(&["branch", "feat/b", "feat/a"]);
        if how == "cherry-picked" {
            r.git(&["branch", "-q", "-f", "feat/b", "main"]);
            r.git(&["checkout", "-q", "feat/b"]);
            r.git(&["cherry-pick", "feat/a~1"]);
            r.git(&["checkout", "-q", "main"]);
        }
        commit_on(&r, "feat/b", "b.txt");
        commit_on(&r, "main", "m.txt");
        if how != "cherry-picked" {
            r.git(&["checkout", "-q", "feat/b"]);
            r.git(&["rebase", "-q", "main"]);
            if how == "picked later" {
                // Not onto the same commit: that would give it the same id.
                commit_on(&r, "main", "m2.txt");
                r.git(&["checkout", "-q", "-B", "feat/b", "main"]);
                r.git(&["cherry-pick", "feat/a~1"]);
            }
            r.git(&["checkout", "-q", "main"]);
        }
        if how == "picked later" {
            commit_on(&r, "feat/b", "b2.txt");
        }
        // The last one the parent has another version of.
        let last = ["feat/b~2", "feat/b~1"][usize::from(["fixed up", "by a tool"].contains(&how))];
        let copy = r.git(&["rev-parse", last]).trim().to_string();
        match how {
            "fixed up" => {
                r.git_in(&a, &["rm", "-q", "debug.txt"]);
                r.git_in(&a, &["commit", "-q", "-m", "fixup! a one"]);
                by_hand(&a, &["rebase", "-q", "-i", "--autosquash", "main~1"]);
            }
            "added to" => {
                std::fs::write(a.join("extra.txt"), "extra\n").unwrap();
                r.git_in(&a, &["add", "extra.txt"]);
                r.git_in(&a, &["commit", "-q", "--amend", "--no-edit"]);
            }
            "unchanged" => {}
            "by a tool" => {
                r.git_in(&a, &["checkout", "-q", "--detach", "HEAD~1"]);
                without_debug(&r, &a);
                r.git_in(&a, &["cherry-pick", "feat/a"]);
                r.git_in(&a, &["update-ref", "refs/heads/feat/a", "HEAD"]);
            }
            _ => {
                r.git_in(&a, &["reset", "-q", "--hard", "HEAD~1"]);
                without_debug(&r, &a);
            }
        }
        let mut dry = args(&["feat/b"]);
        dry.dry_run = true;
        let (_, doc) = land(&r, &f, &dry);
        let told = &doc["plan"]["items"][0]["outdated"];
        if !["amended", "fixed up", "by a tool"].contains(&how) {
            assert_eq!(*told, serde_json::json!([]), "{how}: {doc}");
            continue;
        }
        assert_eq!(*told, serde_json::json!([["feat/a", copy]]), "{how}: {doc}");
        f.ask.answering(&["n"]);
        assert!(run(&r.env(&f), &args(&["feat/b"]), &mut text().0).is_err());
        let on_main = r.git(&["ls-tree", "--name-only", "main"]);
        assert!(!on_main.contains("debug.txt"), "{how}: {on_main}");
    }
}

#[test]
fn each_question_says_what_goes_along_and_the_last_counts_what_is_left() {
    let f = Fakes::default();
    let r = tried_on_staging(&f);
    r.git(&["branch", "feat/d", "staging~1"]);
    commit_on(&r, "feat/d", "zz.txt");
    // feat/a yes, feat/d no, then the rest.
    f.ask.answering(&["y", "n", "y"]);
    let (mut out, cap) = text();
    let exit = run(&r.env(&f), &LandArgs::default(), &mut out).unwrap();
    assert_eq!(exit, Exit::Done);
    let asked = f.ask.0.borrow().asked.clone();
    let want = |b: &str| format!("{b} takes the commits of staging to main too. Land all of that?");
    assert_eq!(
        asked,
        [
            want("feat/a"),
            want("feat/d"),
            "Land these 3 branches?".into()
        ],
    );
    let said = cap.stdout();
    assert!(
        said.contains(
            "left out: feat/d — you said no to taking the commits of staging to main too"
        ),
        "{said}"
    );
    let on_main = r.git(&["ls-tree", "--name-only", "main"]);
    assert!(
        on_main.contains("a.txt") && !on_main.contains("zz.txt"),
        "{on_main}"
    );
}

#[test]
fn the_reason_names_the_commit_the_parent_gave_up() {
    let f = Fakes::default();
    let r = gated();
    let a = provision(&r, &f, "feat/a");
    with_debug(&r, &a);
    let old = r.tip("feat/a").trim()[..10].to_string();
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.git_in(&a, &["reset", "-q", "--hard", "HEAD~1"]);
    commit_in(&r, &a, "another-way.txt");
    let (_, doc) = land(&r, &f, &every_branch());
    let left = doc["plan"]["left_out"].to_string();
    let want = format!("it would take {old}, which feat/a gave up, to main too");
    assert!(left.contains(&want), "{doc}");
}

#[test]
fn status_gives_no_steps_onto_a_local_target_that_is_gone() {
    let r = gated();
    let f = Fakes::default();
    to_develop(&r, false);
    let b = provision(&r, &f, "feat/b");
    put(&r, &b, "f.txt", "b\n");
    r.git(&["checkout", "-q", "develop"]);
    r.write("f.txt", "d\n");
    r.commit_all("f");
    r.git(&["checkout", "-q", "main"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    let steps = || row_of(&r, &f, "feat/b")["hold"]["next"].to_string();
    assert!(steps().contains("git rebase"), "{}", steps());
    r.git(&["branch", "-D", "develop"]);
    assert!(!steps().contains("git rebase"), "{}", steps());
}

#[test]
fn a_child_named_alone_asks_before_it_takes_its_unlanded_parent_along() {
    for yes in [false, true] {
        let (r, f) = (gated(), Fakes::default());
        r.branch("feat/a", "a.txt", "a\n");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        f.ask.answering(&[if yes { "y" } else { "n" }]);
        let done = run(&r.env(&f), &args(&["feat/b"]), &mut text().0);
        assert_eq!(done.is_ok(), yes);
        let asked = f.ask.0.borrow().asked.clone();
        let want = "feat/b takes the commits of feat/a to main too. Land all of that?";
        assert_eq!(asked, [want]);
        let on_main = r.git(&["ls-tree", "--name-only", "main"]);
        assert_eq!(on_main.contains("a.txt"), yes, "{on_main}");
    }
}

#[test]
fn a_parent_rewritten_by_the_rebase_of_its_child_keeps_its_old_commits_out() {
    for how in ["update-refs", "update-ref", "fetch"] {
        for alone in [false, true] {
            let (r, f) = (gated(), Fakes::default());
            r.git(&["checkout", "-q", "-b", "feat/a"]);
            with_debug(&r, &r.dir);
            commit_in(&r, &r.dir, "a2.txt");
            r.git(&["branch", "feat/b"]);
            commit_on(&r, "feat/b", "b.txt");
            r.git(&["checkout", "-q", "-b", "feat/c", "feat/a"]);
            commit_in(&r, &r.dir, "c.txt");
            // The parent's first commit is fixed from the child on top of it.
            r.git(&["rm", "-q", "debug.txt"]);
            r.git(&["commit", "-q", "--fixup", "HEAD~2"]);
            let onto = ["rebase", "-q", "-i", "--autosquash", "main"];
            let auto = ["-c", "sequence.editor=true"];
            if how == "update-refs" {
                r.git(&[&auto[..], &onto, &["--update-refs"]].concat());
            } else {
                r.git(&[&auto[..], &onto].concat());
            }
            match how {
                "update-ref" => r.git(&["update-ref", "refs/heads/feat/a", "HEAD~1"]),
                "fetch" => {
                    r.git(&["tag", "fixed", "HEAD~1"]);
                    r.git(&["fetch", "-q", ".", "+refs/tags/fixed:refs/heads/feat/a"])
                }
                _ => String::new(),
            };
            r.git(&["checkout", "-q", "main"]);
            assert!(
                !r.git(&["ls-tree", "--name-only", "feat/a"])
                    .contains("debug")
            );
            let which = if alone {
                args(&["feat/b"])
            } else {
                every_branch()
            };
            let (_, doc) = land(&r, &f, &which);
            if alone {
                // Named, it lands: the plan says what goes along.
                let old = &doc["plan"]["items"][0]["outdated"][0][0];
                assert_eq!(old, "feat/a", "{how}: {doc}");
                continue;
            }
            assert_eq!(results(&doc), ["landed"; 3], "{how}: {doc}");
            let on_main = r.git(&["ls-tree", "--name-only", "main"]);
            assert!(!on_main.contains("debug.txt"), "{how}: {on_main}");
            assert!(
                on_main.contains("b.txt") && on_main.contains("c.txt"),
                "{on_main}"
            );
        }
    }
}

#[test]
fn a_child_named_alone_is_told_of_a_parent_changed_with_a_fixup() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["checkout", "-q", "-b", "feat/a"]);
    with_debug(&r, &r.dir);
    commit_in(&r, &r.dir, "a2.txt");
    let old = r.tip("feat/a");
    r.git(&["branch", "feat/b"]);
    commit_on(&r, "feat/b", "b.txt");
    r.git(&["checkout", "-q", "feat/a"]);
    r.git(&["rm", "-q", "debug.txt"]);
    r.git(&["commit", "-q", "--fixup", "HEAD~1"]);
    let edit = "sequence.editor=true";
    r.git(&["-c", edit, "rebase", "-q", "-i", "--autosquash", "main"]);
    r.git(&["checkout", "-q", "main"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    let told = &doc["plan"]["items"][0]["outdated"];
    assert_eq!(told, &serde_json::json!([["feat/a", old]]), "{doc}");
}

/// Gives what landed on `main` another id, as a `git pull --rebase` does when
/// the remote has a commit this clone lacks.
fn repulled(r: &Repo) {
    let was = r.tip("main");
    r.git(&["checkout", "-q", "-b", "theirs", "main~1"]);
    commit_in(r, &r.dir, "theirs.txt");
    r.git(&["checkout", "-q", "main"]);
    r.git(&["rebase", "-q", "theirs"]);
    r.git(&["branch", "-D", "theirs"]);
    assert_ne!(r.tip("main"), was);
}

#[test]
fn a_landed_branch_never_lands_again_though_a_pull_gave_its_commit_another_id() {
    let (r, f) = (gated(), Fakes::default());
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    repulled(&r);
    // Taken out since: landing it again would bring it back.
    r.git(&["rm", "-q", "a.txt"]);
    r.git(&["commit", "-q", "-m", "drop a"]);
    r.branch("feat/b", "b.txt", "b\n");
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert!(
        doc["plan"]["left_out"]
            .to_string()
            .contains("nothing to land"),
        "{doc}"
    );
    assert!(!r.dir.join("a.txt").exists());
    // New work on it lands.
    commit_on(&r, "feat/a", "a2.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert!(r.dir.join("a2.txt").exists() && !r.dir.join("a.txt").exists());
}

#[test]
fn a_landed_parents_work_stays_undone_though_a_pull_gave_its_commit_another_id() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    land(&r, &f, &args(&["feat/a"]));
    repulled(&r);
    clean_named(&r, &f, &["feat/a"]);
    assert!(!exists(&r, "feat/a"));
    r.git(&["revert", "--no-edit", "HEAD"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let told = &doc["plan"]["items"][0]["leaves_out"];
    assert_eq!(told, &serde_json::json!(["feat/a"]), "{doc}");
    assert!(r.dir.join("b.txt").exists() && !r.dir.join("a.txt").exists());
}

#[test]
fn the_default_branch_is_taken_into_another_one_there() {
    for host in [false, true] {
        let f = Fakes::default();
        let r = if host { host_repo(&f).0 } else { gated() };
        r.git(&["branch", "develop"]);
        commit_on(&r, "develop", "unreleased.txt");
        r.write("hot.txt", "h\n");
        r.commit_all("hotfix");
        if host {
            r.git(&["push", "-q", "origin", "main", "develop"]);
        }
        let into = LandArgs {
            into: Some("develop".into()),
            ..args(&["main"])
        };
        let (_, doc) = land(&r, &f, &into);
        let why = doc["outcomes"][0].to_string();
        assert!(why.contains("it is the default branch"), "{doc}");
        assert!(!why.contains("merge develop into it"), "{why}");
        assert!(!why.contains("merge origin/develop into it"), "{why}");
    }
}

#[test]
fn a_branch_given_up_and_sent_again_is_the_persons_own() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    edit(&reqs, "feat/a", "author", "me".into());
    land(&r, &f, &args(&["feat/a"]));
    edit(&reqs, "feat/a", "state", "closed".into());
    clean_named(&r, &f, &["feat/a"]);
    edit(&reqs, "feat/a", "state", "open".into());
    if !exists(&r, "feat/a") {
        r.git(&["branch", "-q", "feat/a", "origin/feat/a"]);
    }
    commit_on(&r, "feat/a", "a2.txt");
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(doc["plan"]["items"][0]["branch"], "feat/a", "{doc}");
    edit(&reqs, "feat/a", "head", r.tip("feat/a").into());
    squash_merge(&r, &reqs, "feat/a");
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let (_, doc) = land(&r, &f, &every_branch());
    let left = doc["plan"]["left_out"].to_string();
    assert!(!left.contains("didn't make it"), "{left}");
}

#[test]
fn what_the_target_dropped_of_a_folded_parent_stays_out_of_its_child() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    put(&r, &a, "f.txt", "a\n");
    commit_on(&r, "main", "m.txt");
    r.git_in(&a, &["merge", "-q", "--no-commit", "--no-ff", "main"]);
    put(&r, &a, "in-merge.txt", "a\n");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.git_in(&a, &["reset", "-q", "--soft", "main"]);
    r.git_in(&a, &["commit", "-q", "-m", "folded"]);
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    r.git(&["rm", "-q", "in-merge.txt"]);
    r.git(&["commit", "-q", "-m", "drop it"]);
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let on_main = r.git(&["ls-tree", "--name-only", "main"]);
    assert!(on_main.contains("b.txt"), "{on_main}");
    assert!(!on_main.contains("in-merge.txt"), "{on_main}");
}

#[test]
fn clean_takes_the_worktree_that_is_there_not_one_deleted_by_hand_before_it() {
    let (r, f) = (gated(), Fakes::default());
    let old = provision(&r, &f, "feat/a");
    r.git(&["worktree", "remove", old.to_str().unwrap()]);
    r.git(&["branch", "-q", "-D", "feat/a"]);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    let (_, doc) = clean_named(&r, &f, &["feat/a"]);
    assert!(!a.exists() && !exists(&r, "feat/a"), "{doc}");
    // What the first one left goes with the next.
    clean(&r, &f);
    let all = crate::app::records::Worktrees::load(&*r.env(&f).store).unwrap();
    assert!(all.list.is_empty(), "{:?}", all.list);
}

#[test]
fn a_commit_dropped_from_the_parent_by_a_rebase_is_asked_about() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    for file in ["a.txt", "dropped.txt", "a3.txt"] {
        commit_in(&r, &a, file);
    }
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.git_in(&a, &["rebase", "-q", "--onto", "HEAD~2", "HEAD~1"]);
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let left = doc["plan"]["left_out"].to_string();
    assert!(left.contains("which feat/a gave up"), "{left}");
    assert!(!r.dir.join("dropped.txt").exists());
}

#[test]
fn a_ctrl_c_at_a_question_stops_the_landing_and_is_no_answer() {
    let f = Fakes::default();
    let r = tried_on_staging(&f);
    r.git(&["branch", "feat/d", "staging~1"]);
    commit_on(&r, "feat/d", "zz.txt");
    let main = r.tip("main");
    f.ask.answering(&["n", "y", "y"]);
    let on = Rc::clone(&f.procs.0);
    let stop = move || on.borrow_mut().signal_after = Some((0, 2));
    f.ask.0.borrow_mut().meanwhile = Some(Rc::new(stop));
    let (mut out, cap) = text();
    let stopped = run(&r.env(&f), &LandArgs::default(), &mut out);
    assert!(matches!(
        stopped,
        Err(crate::error::PawError::Interrupted(2))
    ));
    assert_eq!(f.ask.0.borrow().asked.len(), 1);
    assert!(!cap.stdout().contains("you said no"), "{}", cap.stdout());
    assert_eq!(r.tip("main"), main);
}

#[test]
fn a_child_of_a_branch_that_another_tool_writes_lands_after_it() {
    // The parent goes on with that tool, or with a plain commit.
    for on in [true, false] {
        let (r, f) = (gated(), Fakes::default());
        r.git(&["branch", "feat/a", "main"]);
        let next = |file: &str| {
            r.git(&["checkout", "-q", "--detach", "feat/a"]);
            commit_in(&r, &r.dir, file);
            r.git(&["update-ref", "refs/heads/feat/a", "HEAD"]);
            r.git(&["checkout", "-q", "main"]);
        };
        next("a.txt");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        if on {
            next("a2.txt");
        } else {
            commit_on(&r, "feat/a", "a2.txt");
        }
        let (_, doc) = land(&r, &f, &every_branch());
        let b = &doc["plan"]["items"][1];
        assert_eq!(b["branch"], "feat/b", "{doc}");
        assert_eq!(b["parent"], "feat/a", "{doc}");
        assert_eq!(results(&doc), ["landed"; 2], "{doc}");
    }
}

#[test]
fn older_tips_are_sorted_with_few_looks_at_them() {
    use crate::app::land::sift;
    use crate::ports::Sha;
    let r = Repo::new();
    let f = Fakes::default();
    r.git(&["checkout", "-q", "-b", "feat/a"]);
    let mut all: Vec<Sha> = Vec::new();
    for n in 1..=5 {
        let sha = commit_in(&r, &r.dir, &format!("{n}.txt"));
        all.insert(0, sha.trim().into());
    }
    r.git(&["checkout", "-q", "-b", "side", "feat/a~4"]);
    let side: Sha = commit_in(&r, &r.dir, "side.txt").trim().into();
    r.git(&["checkout", "-q", "main"]);
    let mut left = vec![side.clone()];
    left.extend(all.clone());
    let looks = std::cell::Cell::new(0);
    let is = |sha: &Sha| {
        looks.set(looks.get() + 1);
        Ok(all[2..].contains(sha))
    };
    let (mut with, mut without) = sift(&r.env(&f), "main", left, is).unwrap();
    with.sort();
    without.sort();
    let sorted = |list: &[Sha]| {
        let mut list = list.to_vec();
        list.sort();
        list
    };
    assert_eq!(with, sorted(&all[2..]));
    assert_eq!(without, sorted(&[&all[..2], &[side]].concat()));
    assert_eq!(looks.get(), 3);
}

#[test]
fn a_child_on_any_older_tip_of_a_cleaned_parent_leaves_the_old_work_out() {
    for how in ["fixed up", "redone by hand"] {
        let (r, f) = (gated(), Fakes::default());
        let a = provision(&r, &f, "feat/a");
        with_debug(&r, &a);
        for file in ["a2.txt", "a3.txt", "a4.txt"] {
            commit_in(&r, &a, file);
        }
        for n in 0..4 {
            let b = format!("feat/b{n}");
            r.git(&["branch", &b, &format!("feat/a~{n}")]);
            commit_on(&r, &b, &format!("b{n}.txt"));
        }
        if how == "fixed up" {
            r.git_in(&a, &["rm", "-q", "debug.txt"]);
            r.git_in(&a, &["commit", "-q", "-m", "fixup! a one"]);
            by_hand(&a, &["rebase", "-q", "-i", "--autosquash", "main"]);
        } else {
            r.git_in(&a, &["reset", "-q", "--soft", "main"]);
            r.git_in(&a, &["commit", "-q", "-m", "redone"]);
        }
        let (_, doc) = land(&r, &f, &args(&["feat/a"]));
        assert_eq!(results(&doc), ["landed"], "{how}: {doc}");
        clean_named(&r, &f, &["feat/a"]);
        assert!(!exists(&r, "feat/a"));
        if how == "redone by hand" {
            r.git(&["rm", "-q", "debug.txt"]);
            r.git(&["commit", "-q", "-m", "drop it"]);
        }
        let (_, doc) = land(&r, &f, &every_branch());
        assert_eq!(results(&doc), ["landed"; 4], "{how}: {doc}");
        let on_main = r.git(&["ls-tree", "--name-only", "main"]);
        assert!(!on_main.contains("debug.txt"), "{how}: {on_main}");
        for n in 0..4 {
            assert!(on_main.contains(&format!("b{n}.txt")), "{how}: {on_main}");
        }
    }
}

#[test]
fn a_branch_merged_by_hand_leaves_what_it_gave_up_when_it_goes() {
    for how in ["clean", "provision"] {
        let (r, f) = (gated(), Fakes::default());
        let a = provision(&r, &f, "feat/a");
        with_debug(&r, &a);
        commit_in(&r, &a, "a2.txt");
        let old = r.tip("feat/a");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        r.git_in(&a, &["reset", "-q", "--hard", "main"]);
        commit_in(&r, &a, "another-way.txt");
        r.git(&["merge", "-q", "--no-edit", "--no-ff", "feat/a"]);
        if how == "clean" {
            clean(&r, &f);
        } else {
            let gone = ProvisionArgs {
                remove: Some(a.display().to_string()),
                delete: true,
                ..ProvisionArgs::default()
            };
            crate::app::provision::run(&r.env(&f), &gone, &mut text().0).unwrap();
        }
        assert!(!exists(&r, "feat/a"), "{how}");
        let mut dry = args(&["feat/b"]);
        dry.dry_run = true;
        let (_, doc) = land(&r, &f, &dry);
        let told = &doc["plan"]["items"][0]["outdated"];
        assert_eq!(told, &serde_json::json!([["feat/a", old]]), "{how}: {doc}");
    }
}

#[test]
fn a_colleagues_branch_that_took_one_in_on_the_host_is_no_target_after_clean_saw_it() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["push", "-q", "origin", "feat/a"]);
    let theirs = serde_json::json!({
        "id": "9", "state": "open", "head": r.tip("feat/a").trim(), "target": "main",
        "author": "them", "url": "https://host/9",
    });
    reqs.borrow_mut().insert("feat/a".into(), theirs);
    let b = provision(&r, &f, "feat/b");
    commit_in(&r, &b, "b.txt");
    land(&r, &f, &args(&["feat/b"]));
    // Someone points its request at that branch, which then lands with it.
    edit(&reqs, "feat/b", "target", "feat/a".into());
    merge_unseen(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    squash_merge(&r, &reqs, "feat/a");
    let (_, doc) = clean(&r, &f);
    assert!(!exists(&r, "feat/b"), "{doc}");
    let list = Landed::load(&*r.env(&f).store).unwrap().list;
    let noted: Vec<_> = list.iter().map(|l| (&*l.target, l.stacked)).collect();
    assert_eq!(noted, [("feat/a", true), ("main", false)]);
    let (_, doc) = clean_named(&r, &f, &["feat/a"]);
    assert!(!doc.to_string().contains("others land on it"), "{doc}");
}

// ---- What a rebase copied from another branch -------------------------------

/// What `land` asks about `b`, answered with no: nothing lands then.
fn asked_of(r: &Repo, f: &Fakes, b: &str) -> Vec<String> {
    let main = r.tip("main");
    f.ask.answering(&["n"]);
    f.ask.0.borrow_mut().asked.clear();
    let _ = run(&r.env(f), &args(&[b]), &mut text().0);
    f.ask.0.borrow_mut().terminal = false;
    let asked = f.ask.0.borrow().asked.clone();
    assert!(asked.is_empty() || r.tip("main") == main, "{asked:?}");
    asked
}

/// Rebases `b` as a person does, solving a conflict in `same.txt`.
fn rebased_by_hand(r: &Repo, b: &str, args: &[&str]) {
    r.git(&["checkout", "-q", b]);
    by_hand(&r.dir, args);
    if r.git(&["status", "--porcelain"]).contains("same.txt") {
        r.write("same.txt", "both\n");
        by_hand(&r.dir, &["add", "same.txt"]);
        by_hand(&r.dir, &["rebase", "--continue"]);
    }
    r.git(&["checkout", "-q", "main"]);
}

#[test]
fn stagings_work_is_asked_about_also_after_a_plain_rebase() {
    let ways = [
        "tried",
        "pulled",
        "conflict",
        "made from",
        "merged in",
        "deleted since",
    ];
    for how in ways {
        let (r, f) = (gated(), Fakes::default());
        r.git(&["branch", "staging"]);
        commit_on(&r, "staging", "unreleased.txt");
        let from = if how == "made from" {
            "staging"
        } else {
            "main"
        };
        r.git(&["branch", "feat/a", from]);
        r.git(&["checkout", "-q", "feat/a"]);
        put(&r, &r.dir, "same.txt", "mine\n");
        if how == "merged in" {
            r.git(&["merge", "-q", "--no-edit", "staging"]);
            commit_in(&r, &r.dir, "more.txt");
        }
        r.git(&["checkout", "-q", "main"]);
        if !["made from", "merged in"].contains(&how) {
            let mut into = args(&["feat/a"]);
            into.into = Some("staging".into());
            assert_eq!(results(&land(&r, &f, &into).1), ["landed"], "{how}");
        }
        if how == "deleted since" {
            r.git(&["branch", "-q", "-D", "staging"]);
        }
        let theirs = if how == "conflict" {
            "same.txt"
        } else {
            "m.txt"
        };
        put(&r, &r.dir, theirs, "main\n");
        let by: &[&str] = match how {
            "pulled" => &["pull", "-q", "--rebase", ".", "main"],
            _ => &["rebase", "-q", "main"],
        };
        rebased_by_hand(&r, "feat/a", by);
        let has = r.git(&["log", "--format=%s", "main..feat/a"]);
        assert!(has.contains("unreleased.txt"), "{how}: {has}");
        assert!(
            r.git(&["merge-base", "main", "feat/a"]) == r.tip("main"),
            "{how}"
        );
        let asked = asked_of(&r, &f, "feat/a").concat();
        assert!(asked.contains("the commits of staging"), "{how}: {asked}");
        let (_, doc) = land(&r, &f, &every_branch());
        let left = doc["plan"]["left_out"].to_string();
        assert!(left.contains("the commits of staging"), "{how}: {doc}");
        assert!(!r.dir.join("unreleased.txt").exists(), "{how}: {doc}");
    }
}

#[test]
fn an_unlanded_parents_work_is_asked_about_also_after_a_plain_rebase() {
    let ways: [(&str, &[&str]); 5] = [
        ("feat/b", &["rebase", "-q", "main"]),
        ("feat/b", &["rebase", "-q", "--update-refs", "main"]),
        ("feat/a", &["rebase", "-q", "main"]),
        ("both", &["rebase", "-q", "main"]),
        ("neither", &[]),
    ];
    for (which, how) in ways {
        let (r, f) = (gated(), Fakes::default());
        r.branch("feat/a", "a.txt", "a\n");
        r.git(&["branch", "feat/b", "feat/a"]);
        commit_on(&r, "feat/b", "b.txt");
        put(&r, &r.dir, "m.txt", "main\n");
        for b in ["feat/a", "feat/b"] {
            if which == b || which == "both" {
                rebased_by_hand(&r, b, how);
            }
        }
        let asked = asked_of(&r, &f, "feat/b").concat();
        assert!(asked.contains("feat/a"), "{which} {how:?}: {asked}");
        // With the parent in the same landing there is nothing to ask.
        f.ask.answering(&[]);
        f.ask.0.borrow_mut().asked.clear();
        let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
        assert_eq!(results(&doc), ["landed"; 2], "{which} {how:?}: {doc}");
        assert!(f.ask.0.borrow().asked.is_empty(), "{which} {how:?}: {doc}");
    }
}

#[test]
fn a_branchs_own_work_is_not_asked_about_after_a_plain_rebase() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "staging"]);
    for file in ["a.txt", "a2.txt"] {
        r.git(&["checkout", "-q", "-B", "feat/a"]);
        commit_in(&r, &r.dir, file);
    }
    r.git(&["checkout", "-q", "main"]);
    let mut into = args(&["feat/a"]);
    into.into = Some("staging".into());
    land(&r, &f, &into);
    r.git(&["branch", "backup", "feat/a"]);
    for file in ["m.txt", "m2.txt"] {
        put(&r, &r.dir, file, "main\n");
        rebased_by_hand(&r, "feat/a", &["rebase", "-q", "main"]);
    }
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["landed"], "{doc}");
    assert_eq!(doc["plan"]["left_out"], serde_json::json!([]), "{doc}");
}

#[test]
fn a_colleagues_work_is_asked_about_also_after_a_plain_rebase() {
    let (r, f) = (gated(), Fakes::default());
    fake_host(&r, &f);
    r.git(&["push", "-q", "origin", "main"]);
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-b", "team/x", "origin/main"]);
    commit_in(&r, &other, "theirs.txt");
    r.git_in(&other, &["push", "-q", "origin", "team/x"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "-q", "--no-track", "feat/b", "origin/team/x"]);
    commit_on(&r, "feat/b", "b.txt");
    put(&r, &r.dir, "m.txt", "main\n");
    rebased_by_hand(&r, "feat/b", &["rebase", "-q", "main"]);
    let asked = asked_of(&r, &f, "feat/b").concat();
    assert!(asked.contains("origin/team/x"), "{asked}");
    land(&r, &f, &every_branch());
    assert!(!r.dir.join("theirs.txt").exists());
}

#[test]
fn what_only_the_remotes_develop_has_is_asked_about() {
    for local in ["behind", "missing"] {
        for by in ["a branch", "a branch deleted since", "a push"] {
            let (r, f) = (gated(), Fakes::default());
            fake_host(&r, &f);
            let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
            let on =
                "[branches.next]\nname = \"next/{name}\"\nbase = \"develop\"\nland = \"develop\"\n";
            r.config(&(config + on));
            r.git(&["branch", "develop"]);
            r.git(&["push", "-q", "origin", "main", "develop"]);
            let other = elsewhere(&r);
            let name = if by == "a push" { "develop" } else { "team/x" };
            r.git_in(&other, &["checkout", "-q", "-B", name, "origin/develop"]);
            commit_in(&r, &other, "unreleased.txt");
            r.git_in(&other, &["push", "-q", "origin", name]);
            if name == "team/x" {
                merge_there(&r, "team/x", "develop", "--no-ff");
            }
            if by == "a branch deleted since" {
                r.git_in(&other, &["push", "-q", "origin", ":team/x"]);
            }
            r.git(&["fetch", "-q", "--prune", "origin"]);
            if local == "missing" {
                r.git(&["branch", "-q", "-D", "develop"]);
            }
            r.git(&["branch", "-q", "--no-track", "feat/a", "origin/develop"]);
            commit_on(&r, "feat/a", "a.txt");
            let asked = asked_of(&r, &f, "feat/a").concat();
            assert!(asked.contains("develop"), "{local}, {by}: {asked}");
            land(&r, &f, &every_branch());
            assert!(!r.dir.join("unreleased.txt").exists(), "{local}, {by}");
        }
    }
}

#[test]
fn a_file_that_only_a_merge_commit_holds_is_asked_about() {
    let (r, f) = (gated(), Fakes::default());
    r.git(&["branch", "staging"]);
    r.git(&["branch", "side", "main"]);
    commit_on(&r, "side", "side.txt");
    r.git(&["checkout", "-q", "staging"]);
    r.git(&["merge", "-q", "--no-ff", "--no-commit", "side"]);
    r.git(&["reset", "-q", "--hard", "main"]);
    // A merge of what `main` has already, with a file nobody else knows.
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "side"]);
    r.write("hidden.txt", "x\n");
    r.git(&["add", "hidden.txt"]);
    r.git(&["commit", "-q", "-m", "merge"]);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--ff-only", "side"]);
    r.git(&["branch", "feat/a", "staging"]);
    commit_on(&r, "feat/a", "a.txt");
    let asked = asked_of(&r, &f, "feat/a").concat();
    assert!(asked.contains("staging"), "{asked}");
}

#[test]
fn a_move_that_makes_no_commit_leaves_the_parents_work_the_parents() {
    for how in ["merge -m", "am --abort"] {
        let (r, f) = (gated(), Fakes::default());
        r.git(&["checkout", "-q", "-b", "feat/a"]);
        commit_in(&r, &r.dir, "a.txt");
        r.write("secret.txt", "x\n");
        r.git(&["add", "secret.txt"]);
        commit_in(&r, &r.dir, "more.txt");
        if how == "merge -m" {
            r.git(&["checkout", "-q", "-b", "feat/b", "main"]);
            r.git(&["merge", "-q", "-m", "take feat/a", "feat/a"]);
        } else {
            r.git(&["checkout", "-q", "-b", "feat/b"]);
            let patches = r.tmp.path().join("patches");
            // The second one changes a file that isn't here.
            r.git(&["checkout", "-q", "-b", "patches"]);
            put(&r, &r.dir, "p2.txt", "one\n");
            commit_in(&r, &r.dir, "p1.txt");
            put(&r, &r.dir, "p2.txt", "two\n");
            let to = patches.to_str().unwrap();
            r.git(&["format-patch", "-q", "-2", "-o", to]);
            r.git(&["checkout", "-q", "feat/b"]);
            let mut all: Vec<_> = std::fs::read_dir(&patches)
                .unwrap()
                .map(|p| p.unwrap().path())
                .collect();
            all.sort();
            let mut am = vec!["am"];
            am.extend(all.iter().map(|p| p.to_str().unwrap()));
            by_hand(&r.dir, &am);
            by_hand(&r.dir, &["am", "--abort"]);
            let log = r.git(&["log", "-g", "--format=%gs", "feat/b"]);
            assert!(log.starts_with("am --abort"), "{log}");
        }
        let git = crate::adapters::git_cli::SystemGit::new(&r.dir);
        let past = crate::ports::Git::past(&git)
            .unwrap()
            .remove("feat/b")
            .unwrap();
        let tip = r.tip("feat/a").trim().to_string();
        assert!(
            !past.own.contains(&tip) && !past.made.contains(&tip),
            "{how}: {past:?}"
        );
        r.git(&["checkout", "-q", "main"]);
        commit_on(&r, "feat/b", "b.txt");
        let asked = asked_of(&r, &f, "feat/b").concat();
        assert!(asked.contains("feat/a"), "{how}: {asked}");
        r.git(&["checkout", "-q", "feat/a"]);
        r.git(&["rm", "-q", "secret.txt"]);
        r.git(&["commit", "-q", "--amend", "--no-edit"]);
        r.git(&["checkout", "-q", "main"]);
        let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b"]));
        assert_eq!(results(&doc), ["landed"; 2], "{how}: {doc}");
        assert!(
            r.git(&["log", "--format=%s", "main", "--", "secret.txt"])
                .is_empty(),
            "{how}"
        );
    }
}

// ---- What clean removes and notes -------------------------------------------

#[test]
fn a_commit_made_while_clean_runs_keeps_the_branch() {
    for (at, by) in [
        ("asked", "clean"),
        ("removing", "clean"),
        ("asked", "provision"),
        ("removing", "provision"),
    ] {
        let f = Fakes::default();
        let (r, reqs) = host_repo(&f);
        let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
        r.config(&(config + "[worktree.hooks]\non_remove = [\"undo\"]\n"));
        r.git(&["push", "-q", "origin", "main"]);
        let a = provision(&r, &f, "feat/a");
        commit_in(&r, &a, "a.txt");
        land(&r, &f, &args(&["feat/a"]));
        squash_merge(&r, &reqs, "feat/a");
        r.git(&["fetch", "-q", "origin"]);
        let (wt, list) = (a.clone(), reqs.borrow()["feat/a"].clone());
        first(&f, if at == "asked" { "host" } else { "undo" }, move || {
            std::fs::write(wt.join("late.txt"), "late\n").unwrap();
            for git in [&["add", "late.txt"][..], &["commit", "-q", "-m", "late"]] {
                let id = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
                let mut cmd = std::process::Command::new("git");
                cmd.args(id).args(git).current_dir(&wt).output().unwrap();
            }
            exits(0, &list.to_string())
        });
        let said = if by == "clean" {
            clean(&r, &f).1.to_string()
        } else {
            let gone = ProvisionArgs {
                remove: Some(a.display().to_string()),
                delete: true,
                ..ProvisionArgs::default()
            };
            let (mut out, cap) = text();
            crate::app::provision::run(&r.env(&f), &gone, &mut out).unwrap();
            cap.stdout()
        };
        let has = r.git(&["log", "--all", "--format=%s"]);
        assert!(has.contains("late"), "{at}, {by}: {said}");
        assert!(exists(&r, "feat/a"), "{at}, {by}: {said}");
        assert!(
            by != "clean" || said.contains("new commits while this ran"),
            "{at}: {said}"
        );
        assert_eq!(
            a.exists(),
            (at, by) == ("asked", "clean"),
            "{at}, {by}: {said}"
        );
    }
}

#[test]
fn what_main_took_back_of_a_parent_that_was_on_staging_first_stays_out() {
    for (host, commits) in [(true, 1), (true, 2), (false, 1), (false, 2)] {
        let f = Fakes::default();
        let (r, reqs) = if host {
            host_repo(&f)
        } else {
            (gated(), Requests::default())
        };
        r.git(&["branch", "staging"]);
        if host {
            r.git(&["push", "-q", "origin", "staging"]);
        }
        let a = provision(&r, &f, "feat/a");
        for file in &["a.txt", "a2.txt"][..commits] {
            commit_in(&r, &a, file);
        }
        r.git(&["branch", "feat/c", "feat/a"]);
        commit_on(&r, "feat/c", "c.txt");
        land(&r, &f, &onto("staging")(&["feat/a"]));
        if host {
            merge_there(&r, "feat/a", "staging", "--no-ff");
            edit(&reqs, "feat/a", "state", "merged".into());
            clean(&r, &f);
            land(&r, &f, &onto("main")(&["feat/a"]));
            squash_merge(&r, &reqs, "feat/a");
        } else {
            commit_on(&r, "staging", "s.txt");
            r.git(&["merge", "-q", "--squash", "feat/a"]);
            r.git(&["commit", "-q", "-m", "squashed"]);
        }
        clean(&r, &f);
        assert!(!exists(&r, "feat/a"), "{host} {commits}");
        if host {
            let other = elsewhere(&r);
            r.git_in(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
            r.git_in(&other, &["revert", "--no-edit", "HEAD"]);
            r.git_in(&other, &["push", "-q", "origin", "main"]);
            r.git(&["fetch", "-q", "origin"]);
        } else {
            r.git(&["revert", "--no-edit", "HEAD"]);
        }
        let (_, doc) = land(&r, &f, &args(&["feat/c"]));
        let told = doc["plan"]["items"][0]["leaves_out"].to_string();
        assert!(told.contains("feat/a"), "{host} {commits}: {doc}");
        let at = if host { "origin/feat/c" } else { "main" };
        let files = r.git(&["ls-tree", "--name-only", at]);
        assert!(files.contains("c.txt"), "{host} {commits}: {files} {doc}");
        assert!(
            !files.contains("a.txt") && !files.contains("a2.txt"),
            "{files} {doc}"
        );
    }
}

#[test]
fn a_child_brings_its_parents_commits_when_a_merge_by_hand_was_undone() {
    let (r, f) = (gated(), Fakes::default());
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    r.git(&["branch", "feat/b", "feat/a"]);
    commit_on(&r, "feat/b", "b.txt");
    r.git(&["merge", "-q", "--no-ff", "--no-edit", "feat/a"]);
    clean(&r, &f);
    assert!(!exists(&r, "feat/a"));
    r.git(&["reset", "-q", "--hard", "HEAD~1"]);
    land(&r, &f, &args(&["feat/b"]));
    let files = on_main(&r);
    assert!(
        files.contains("a.txt") && files.contains("b.txt"),
        "{files}"
    );
}

#[test]
fn a_colleagues_work_under_a_landed_branchs_name_is_told_of() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let a = provision(&r, &f, "feat/a");
    commit_in(&r, &a, "a.txt");
    land(&r, &f, &args(&["feat/a"]));
    r.git(&["branch", "feat/c", "feat/a"]);
    commit_on(&r, "feat/c", "c.txt");
    squash_merge(&r, &reqs, "feat/a");
    clean(&r, &f);
    // What landed itself is no news.
    let mut dry = args(&["feat/c"]);
    dry.dry_run = true;
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(
        doc["plan"]["items"][0]["carries"],
        serde_json::json!([]),
        "{doc}"
    );
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-B", "again", "origin/main"]);
    commit_in(&r, &other, "theirs.txt");
    r.git_in(&other, &["push", "-q", "-f", "origin", "again:feat/a"]);
    r.git(&["fetch", "-q", "origin"]);
    r.git(&["branch", "-q", "--no-track", "feat/d", "origin/feat/a"]);
    commit_on(&r, "feat/d", "d.txt");
    dry.branches = vec!["feat/d".into()];
    let (_, doc) = land(&r, &f, &dry);
    let along = doc["plan"]["items"][0]["carries"].to_string();
    assert!(along.contains("origin/feat/a"), "{doc}");
}
