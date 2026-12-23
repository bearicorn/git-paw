//! What an earlier run, or someone in between, leaves for the next one:
//! parents that landed before, merges on the host at a bad moment, and work
//! done by hand after a landing stopped.

use super::host::{clean, clean_named, edit, exists, load, provision, rows};
use super::safety::first;
use super::*;
use crate::app::records::{Journal, JournalEntry, write};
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
    let other = elsewhere(r);
    let git = |args: &[&str]| r.git_in(&other, args);
    git(&["checkout", "-q", "-B", into, &format!("origin/{into}")]);
    git(&["merge", "-q", how, &format!("origin/{from}")]);
    if how == "--squash" {
        git(&["commit", "-q", "-m", "squashed"]);
    }
    git(&["push", "-q", "origin", into]);
    r.git(&["fetch", "-q", "origin"]);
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
        doc.to_string().contains("feat/a, which had merged itself"),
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
    clean(r, f);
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
        assert!(!doc.to_string().contains("branch -D"), "{doc}");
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
fn by_hand(wt: &std::path::Path, args: &[&str]) {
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
