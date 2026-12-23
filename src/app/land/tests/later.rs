//! What an earlier run, or someone in between, leaves for the next one:
//! parents that landed before, merges on the host at a bad moment, and work
//! done by hand after a landing stopped.

use super::host::{clean, edit, exists, load, provision, rows};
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
fn a_child_merged_into_a_parent_that_had_landed_is_not_landed() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    let c = provision(&r, &f, "feat/c");
    r.git_in(&c, &["merge", "-q", "--ff-only", "feat/b"]);
    commit_in(&r, &c, "c.txt");
    land(&r, &f, &args(&["feat/c"]));
    squash_merge(&r, &reqs, "feat/a");
    merge_there(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    let (_, doc) = land(&r, &f, &args(&["feat/a", "feat/b", "feat/c"]));
    assert_eq!(results(&doc), ["landed", "held", "held"], "{doc}");
    assert!(detail(&doc, 1).contains("after feat/a had landed"), "{doc}");
    clean(&r, &f);
    assert!(b.exists() && exists(&r, "feat/b"));
    // Landed again, it goes where it was meant to.
    let (_, doc) = land(&r, &f, &args(&["feat/b"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
    let own = r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]);
    assert_eq!(own, "b.txt");
}

#[test]
fn clean_knows_a_child_that_merged_too_late_is_not_landed() {
    let f = Fakes::default();
    let (r, reqs, [_, b]) = two_high(&f);
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &args(&["feat/a"]));
    merge_there(&r, "feat/b", "feat/a", "--squash");
    edit(&reqs, "feat/b", "state", "merged".into());
    let (_, doc) = clean(&r, &f);
    assert!(b.exists() && exists(&r, "feat/b"), "{doc}");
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
    // By hand from the start, or only the end of git-paw's own rebase.
    for (phase, whole) in [("started", true), ("rebasing", true), ("rebasing", false)] {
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
        if whole {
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
        assert!(said[0].contains("stays as it is"), "{said:?}");
        let text = std::fs::read_to_string(wt.join("same.txt")).unwrap();
        assert_eq!(text, "both\n", "{phase}: {said:?}");
    }
}

// ---- Submodules --------------------------------------------------------------

const FILES: [&str; 2] = ["-c", "protocol.file.allow=always"];

/// `feat/x` in a worktree with `sub` checked out; `more` goes in `.gitmodules`.
fn with_submodule(f: &Fakes, more: &str) -> (Repo, std::path::PathBuf) {
    let r = gated();
    let sub = r.tmp.path().join("sub-origin");
    r.git(&["init", "-q", "-b", "main", sub.to_str().unwrap()]);
    commit_in(&r, &sub, "s.txt");
    let url = format!("file://{}", sub.display());
    let add = ["submodule", "--quiet", "add", &url, "sub"];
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
    std::fs::write(wt.join("sub/s.txt"), "edited\n").unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let (exit, _) = clean(&r, &f);
    assert_eq!(exit, Exit::StoppedShort);
    assert!(wt.join("sub/s.txt").exists());
}

#[test]
fn commits_in_a_submodule_the_branch_dropped_keep_the_worktree() {
    let f = Fakes::default();
    let (r, wt) = with_submodule(&f, "");
    commit_in(&r, &wt.join("sub"), "mine.txt");
    r.git_in(&wt, &["rm", "-q", "-f", "sub"]);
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
        let sub = wt.join("sub");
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
    let remotes = r.git_in(&wt.join("sub"), &["branch", "-r", "--contains", "HEAD"]);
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
