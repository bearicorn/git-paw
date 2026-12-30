//! Repositories that are ordinary but odd: spacing-only fixes, detached
//! worktrees, ignored files, submodules, names that differ in case, branches
//! with two parents, landings someone undid.

use super::host::{clean, clean_named, edit, exists, load, provision, rows};
use super::*;
use crate::args::{ProvisionArgs, StatusArgs};

/// `f.txt` with a loop body at some depth, committed in `wt`.
fn body(r: &Repo, wt: &std::path::Path, spaces: usize, amend: bool) {
    let text = format!("for x in y:\n{}save()\n", " ".repeat(spaces));
    std::fs::write(wt.join("f.py"), text).unwrap();
    r.git_in(wt, &["add", "f.py"]);
    let more: &[&str] = if amend { &["--amend"] } else { &[] };
    r.git_in(wt, &[&["commit", "-q", "-m", "f"], more].concat());
}

fn gated() -> Repo {
    let r = Repo::new();
    r.config(GATED);
    r
}

fn pick_onto_main(r: &Repo, rev: &str) {
    r.write("other.txt", "moved\n");
    r.commit_all("moves");
    r.git(&["cherry-pick", rev]);
}

// ---- Commits that look like ones the target has ------------------------------

#[test]
fn a_spacing_only_fix_is_never_taken_for_the_commit_it_amends() {
    let r = gated();
    let f = Fakes::default();
    let wt = provision(&r, &f, "feat/x");
    body(&r, &wt, 4, false);
    pick_onto_main(&r, "feat/x");
    body(&r, &wt, 0, true);
    let fixed = r.tip("feat/x");
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert_eq!(doc["outcomes"][0]["files"][0], "f.py");
    clean(&r, &f);
    assert_eq!(r.tip("feat/x"), fixed);
}

#[test]
fn a_change_the_target_took_and_undid_lands_again_and_one_it_kept_goes_once() {
    for undone in [true, false] {
        let r = gated();
        r.branch("feat/x", "x.txt", "x\n");
        commit_on(&r, "feat/x", "y.txt");
        pick_onto_main(&r, "feat/x^");
        if undone {
            r.git(&["revert", "--no-edit", "HEAD"]);
        }
        let (_, doc) = land(&r, &Fakes::default(), &args(&["feat/x"]));
        assert_eq!(results(&doc), ["landed"], "{doc}");
        assert!(r.dir.join("x.txt").exists() && r.dir.join("y.txt").exists());
        let own = r.git(&["rev-list", "--count", "ORIG_HEAD..main"]);
        assert_eq!(own, if undone { "2" } else { "1" });
    }
}

#[test]
fn a_spacing_only_fix_made_after_the_push_is_a_commit_since_the_merge() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/a");
    body(&r, &wt, 4, false);
    land(&r, &f, &args(&["feat/a"]));
    body(&r, &wt, 0, true);
    squash_merge(&r, &reqs, "feat/a");
    let (_, doc) = clean(&r, &f);
    assert!(wt.exists() && exists(&r, "feat/a"), "{doc}");
}

#[test]
fn a_reviewers_spacing_only_amend_is_never_pushed_over() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let wt = provision(&r, &f, "feat/a");
    body(&r, &wt, 4, false);
    land(&r, &f, &args(&["feat/a"]));
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "feat/a"]);
    body(&r, &other, 0, true);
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
fn a_branch_whose_changes_the_remote_already_has_is_not_pushed_empty() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "work\n");
    main_moves(&r, "m.txt");
    main_moves(&r, "a.txt");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert!(detail(&doc, 0).contains("nothing is left"), "{doc}");
    assert!(remote_tip(&r, "feat/a").is_empty());
    assert!(f.procs.ran(&["host", "request"]).is_empty());
}

// ---- What a worktree holds that nothing else does ------------------------------

pub(super) fn remove_and_delete(
    r: &Repo,
    f: &Fakes,
    wt: &std::path::Path,
) -> crate::error::Result<Exit> {
    let (mut out, _cap) = text();
    let gone = ProvisionArgs {
        remove: Some(wt.display().to_string()),
        delete: true,
        ..ProvisionArgs::default()
    };
    crate::app::provision::run(&r.env(f), &gone, &mut out)
}

#[test]
fn a_worktree_with_a_commit_on_no_branch_stays() {
    for place in ["refs/heads/kept", "refs/tags/v1", "refs/remotes/origin/z"] {
        let r = gated();
        let f = Fakes::default();
        let wt = provision(&r, &f, "feat/x");
        commit_in(&r, &wt, "x.txt");
        land(&r, &f, &args(&["feat/x"]));
        r.git_in(&wt, &["switch", "-q", "--detach"]);
        let lone = commit_in(&r, &wt, "more.txt");
        let (exit, doc) = clean(&r, &f);
        assert_eq!(exit, Exit::StoppedShort, "{doc}");
        assert!(
            doc.to_string().contains(&lone),
            "it names the commit: {doc}"
        );
        let err = remove_and_delete(&r, &f, &wt).unwrap_err();
        assert!(err.to_string().contains(&lone), "{err}");
        assert!(wt.exists());
        r.git(&["update-ref", place, &lone]);
        clean(&r, &f);
        assert!(!wt.exists(), "{place} has it now");
    }
}

#[test]
fn a_worktree_switched_to_another_branch_stays() {
    let r = gated();
    let f = Fakes::default();
    let wt = provision(&r, &f, "feat/x");
    commit_in(&r, &wt, "x.txt");
    land(&r, &f, &args(&["feat/x"]));
    r.git_in(&wt, &["switch", "-q", "-c", "feat/y"]);
    let (_, doc) = clean(&r, &f);
    assert!(wt.exists() && doc.to_string().contains("feat/y"), "{doc}");
    assert!(remove_and_delete(&r, &f, &wt).is_err());
}

#[test]
fn branches_that_move_a_submodule_apart_collide_and_leave_the_others_alone() {
    // git takes the second name for a pattern.
    for lib in ["lib", ":!lib"] {
        two_that_move_a_submodule(lib);
    }
}

fn two_that_move_a_submodule(lib: &str) {
    let (r, f) = (gated(), Fakes::default());
    let to = |b: &str, digit: &str| {
        r.git(&["checkout", "-q", "-B", b]);
        let entry = format!("160000,{},{lib}", digit.repeat(40));
        r.git(&["update-index", "--add", "--cacheinfo", &entry]);
        r.git(&["commit", "-q", "-m", b]);
    };
    to("main", "1");
    for (b, digit) in [("feat/a", "2"), ("feat/b", "3")] {
        to(b, digit);
        r.git(&["checkout", "-q", "main"]);
    }
    r.branch("feat/c", "c.txt", "c\n");
    let (exit, doc) = land(&r, &f, &args(&["feat/a", "feat/b", "feat/c"]));
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert_eq!(results(&doc), ["landed", "held", "landed"], "{doc}");
    let seen = &doc["plan"]["items"][1]["forecast"]["collides_with"];
    assert_eq!(seen[0], "feat/a", "{doc}");
    let (mut out, cap) = json();
    crate::app::status::run(&r.env(&f), &StatusArgs::default(), &mut out).unwrap();
    assert!(cap.stdout().contains("feat/b"));
}

/// `main` with a submodule, and `feat/x` in a worktree that has it checked
/// out, with a commit of its own.
fn with_submodule(f: &Fakes) -> (Repo, std::path::PathBuf) {
    let r = gated();
    let sub = r.tmp.path().join("sub-origin");
    r.git(&["init", "-q", "-b", "main", sub.to_str().unwrap()]);
    commit_in(&r, &sub, "s.txt");
    let ok = "protocol.file.allow=always";
    let add = ["-c", ok, "submodule", "--quiet", "add"];
    r.git(&[&add[..], &[sub.to_str().unwrap(), "sub"]].concat());
    r.commit_all("add sub");
    let wt = provision(&r, f, "feat/x");
    r.git_in(&wt, &["-c", ok, "submodule", "--quiet", "update", "--init"]);
    commit_in(&r, &wt, "x.txt");
    (r, wt)
}

#[test]
fn a_moved_submodule_is_named_with_its_way_out_and_the_worktree_goes() {
    let f = Fakes::default();
    let (r, wt) = with_submodule(&f);
    commit_in(&r, &r.tmp.path().join("sub-origin"), "s2.txt");
    r.git_in(&r.dir.join("sub"), &["fetch", "-q"]);
    r.git_in(&r.dir.join("sub"), &["checkout", "-q", "origin/main"]);
    r.commit_all("bump sub");
    for _ in 0..2 {
        let (_, doc) = land(&r, &f, &args(&["feat/x"]));
        assert_eq!(results(&doc), ["held"], "{doc}");
        assert!(detail(&doc, 0).contains("git submodule update"), "{doc}");
    }
    r.git_in(
        &wt,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "--quiet",
            "update",
        ],
    );
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["landed"], "{doc}");
    let (exit, doc) = clean(&r, &f);
    assert_eq!(exit, Exit::Done, "{doc}");
    assert!(!wt.exists());
}

#[test]
fn a_submodule_commit_that_is_nowhere_else_keeps_the_worktree_even_with_force() {
    let f = Fakes::default();
    let (r, wt) = with_submodule(&f);
    commit_in(&r, &wt.join("sub"), "mine.txt");
    r.git_in(&wt, &["commit", "-q", "-am", "bump"]);
    land(&r, &f, &args(&["feat/x"]));
    let force = crate::args::CleanArgs {
        force: true,
        branches: vec!["feat/x".into()],
        ..crate::args::CleanArgs::default()
    };
    let (mut out, cap) = json();
    let exit = crate::app::clean::run(&r.env(&f), &force, &mut out).unwrap();
    assert_eq!(exit, Exit::StoppedShort);
    assert!(wt.join("sub/mine.txt").exists());
    assert!(cap.json().to_string().contains("on no remote"));
}

// ---- Files git ignores -------------------------------------------------------

#[test]
fn an_ignored_file_in_the_way_of_a_landing_is_kept() {
    // In the main checkout, which the fast-forward would write to.
    let r = gated();
    r.branch("feat/x", "secrets.env", "from the branch\n");
    r.write(".git/info/exclude", "secrets.env\n");
    r.write("secrets.env", "mine\n");
    let (_, doc) = land(&r, &Fakes::default(), &args(&["feat/x"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    let kept = |p: std::path::PathBuf| std::fs::read_to_string(p).unwrap();
    assert_eq!(kept(r.dir.join("secrets.env")), "mine\n");
    // In the branch's own worktree, which the rebase would write to.
    let r = gated();
    r.branch("feat/x", "x.txt", "x\n");
    let wt = worktree(&r, "feat/x");
    r.write(".git/info/exclude", "secrets.env\n");
    std::fs::write(wt.join("secrets.env"), "the agent's\n").unwrap();
    r.write("secrets.env", "tracked now\n");
    r.git(&["add", "-f", "secrets.env"]);
    r.git(&["commit", "-q", "-m", "track it"]);
    let f = Fakes::default();
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert_eq!(doc["outcomes"][0]["files"][0], "secrets.env");
    assert_eq!(kept(wt.join("secrets.env")), "the agent's\n");
    assert!(
        f.procs.ran(&["run-tests"]).is_empty(),
        "told before the gate"
    );
}

// ---- Names -------------------------------------------------------------------

#[test]
fn a_name_in_another_case_is_no_branch() {
    let r = gated();
    r.branch("feat/login", "x.txt", "x\n");
    let f = Fakes::default();
    let env = r.env(&f);
    assert!(env.tip_of("feat/login").unwrap().is_some());
    for wrong in [
        args(&["Feat/login"]),
        LandArgs {
            into: Some("Main".into()),
            ..args(&["feat/login"])
        },
    ] {
        let (mut out, _cap) = text();
        let err = run(&env, &wrong, &mut out).unwrap_err();
        assert!(err.to_string().contains("no branch"), "{err}");
    }
}

#[test]
fn a_branch_waits_for_a_held_parent_that_shares_its_name_with_a_tag() {
    let r = gated();
    stacked(&r);
    r.git(&["tag", "feat/parent", "main"]);
    let f = Fakes::default();
    let ran = std::cell::Cell::new(false);
    f.procs.on(&["run-tests"], move |_, _| {
        exits(i32::from(!ran.replace(true)), "")
    });
    let main = r.tip("main");
    let (_, doc) = land(&r, &f, &args(&["feat/parent", "feat/child"]));
    assert_eq!(results(&doc), ["held", "held"], "{doc}");
    assert_eq!(r.tip("main"), main);
}

#[test]
fn a_branch_built_on_two_waits_for_both() {
    let r = gated();
    r.branch("feat/a", "a.txt", "a\n");
    r.branch("feat/b", "b.txt", "b\n");
    r.git(&["checkout", "-q", "-b", "feat/c", "feat/a"]);
    r.git(&["merge", "-q", "--no-edit", "feat/b"]);
    r.write("c.txt", "c\n");
    r.commit_all("feat/c");
    r.git(&["checkout", "-q", "main"]);
    let f = Fakes::default();
    f.procs.on(&["run-tests"], |_, o| {
        let b_alone =
            |d: &std::path::PathBuf| d.join("b.txt").exists() && !d.join("c.txt").exists();
        exits(i32::from(o.cwd.as_ref().is_some_and(b_alone)), "")
    });
    // Named first, it still goes after both.
    let (_, doc) = land(&r, &f, &args(&["feat/c", "feat/a", "feat/b"]));
    assert_eq!(results(&doc), ["landed", "held", "held"], "{doc}");
    assert_eq!(doc["outcomes"][2]["branch"], "feat/c");
    assert!(!r.dir.join("b.txt").exists());
}

// ---- The target ----------------------------------------------------------------

#[test]
fn an_undone_landing_has_not_landed_and_a_rebased_one_has() {
    for undone in [true, false] {
        let r = gated();
        let f = Fakes::default();
        let wt = provision(&r, &f, "feat/x");
        commit_in(&r, &wt, "x.txt");
        land(&r, &f, &args(&["feat/x"]));
        r.git(&["reset", "-q", "--hard", "HEAD~1"]);
        if !undone {
            r.write("pulled.txt", "from others\n");
            r.commit_all("others");
            r.git(&["cherry-pick", "feat/x"]);
        }
        clean(&r, &f);
        assert_eq!(exists(&r, "feat/x"), undone);
        assert_eq!(wt.exists(), undone);
    }
}

#[test]
fn a_target_that_cannot_move_holds_the_branch_before_its_gate() {
    let r = Repo::new();
    r.config(GATED);
    r.write("same.txt", "one\n");
    r.commit_all("same");
    r.branch("feat/x", "x.txt", "x\n");
    r.branch("other", "same.txt", "two\n");
    r.write("same.txt", "three\n");
    r.commit_all("three");
    let stops = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["rebase", "other"])
        .current_dir(&r.dir)
        .output()
        .unwrap();
    assert!(!stops.status.success(), "it stops at the conflict");
    let main = r.tip("main");
    let f = Fakes::default();
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert!(detail(&doc, 0).contains("under way"), "{doc}");
    assert_eq!(r.tip("main"), main);
    assert!(f.procs.ran(&["run-tests"]).is_empty());
    r.git(&["rebase", "--abort"]);
    // The target's own worktree, deleted by hand.
    r.git(&["branch", "release"]);
    std::fs::remove_dir_all(worktree(&r, "release")).unwrap();
    let onto = LandArgs {
        into: Some("release".into()),
        ..args(&["feat/x"])
    };
    let (_, doc) = land(&r, &f, &onto);
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert!(detail(&doc, 0).contains("git worktree prune"), "{doc}");
}

#[test]
fn a_branch_others_land_on_is_never_rebased() {
    let r = gated();
    r.branch("release", "r.txt", "r\n");
    r.write("m.txt", "m\n");
    r.commit_all("main moves");
    let main = r.tip("main");
    let onto = LandArgs {
        into: Some("release".into()),
        ..args(&["main"])
    };
    let (_, doc) = land(&r, &Fakes::default(), &onto);
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert_eq!(r.tip("main"), main);
}

// ---- One branch that can't, and the rest that can --------------------------------

#[test]
fn a_branch_with_no_history_in_common_does_not_stop_the_plan() {
    let r = gated();
    r.git(&["checkout", "-q", "--orphan", "gh-pages"]);
    r.write("README.md", "a site\n");
    r.commit_all("site");
    r.git(&["checkout", "-q", "main"]);
    r.branch("feat/x", "x.txt", "x\n");
    let f = Fakes::default();
    let (_, doc) = land(&r, &f, &args(&["gh-pages", "feat/x"]));
    assert_eq!(results(&doc), ["held", "landed"], "{doc}");
    let forecast = &doc["plan"]["items"][0]["forecast"]["target_conflicts"];
    assert!(
        forecast[0].as_str().unwrap().contains("no history"),
        "{doc}"
    );
}

#[test]
fn a_stopped_git_am_is_left_alone_and_the_next_branch_lands() {
    let r = behind();
    r.branch("feat/y", "y.txt", "y\n");
    let wt = worktree(&r, "feat/x");
    let patch = "From 1 Mon Sep 17 00:00:00 2001\nFrom: t <t@example.com>\nSubject: p\n\n---\n\n--- a/no.txt\n+++ b/no.txt\n@@ -1 +1 @@\n-a\n+b\n-- \n2\n";
    let file = r.tmp.path().join("p.patch");
    std::fs::write(&file, patch).unwrap();
    let am = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "am"])
        .arg(&file)
        .current_dir(&wt)
        .output()
        .unwrap();
    assert!(!am.status.success(), "it doesn't apply");
    let (_, doc) = land(&r, &Fakes::default(), &args(&["feat/x", "feat/y"]));
    assert_eq!(results(&doc), ["held", "landed"], "{doc}");
    assert!(detail(&doc, 0).contains("git am"), "{doc}");
    r.git_in(&wt, &["am", "--abort"]);
}

#[test]
fn a_ref_left_by_an_older_name_does_not_stop_a_failed_gate() {
    let r = gated();
    r.branch("feat/x", "x.txt", "x\n");
    r.git(&["update-ref", "refs/paw/held/feat", "main"]);
    let f = Fakes::default();
    f.procs.on(&["run-tests"], |_, _| exits(1, ""));
    let (exit, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(
        (exit, results(&doc)),
        (Exit::StoppedShort, vec!["held".into()])
    );
    assert_eq!(r.tip("refs/paw/held/feat/x"), r.tip("feat/x"));
}

#[test]
fn ticks_in_a_file_that_is_not_utf8_are_a_conflict_and_keep_their_bytes() {
    let r = Repo::new();
    r.config(&format!("{GATED}[land]\nticks = [\"tasks.md\"]\n"));
    let tasks = |one: &str, two: &str| {
        [
            format!("- [{one}] caf").as_bytes(),
            b"\xe9\n",
            format!("- [{two}] b\n").as_bytes(),
        ]
        .concat()
    };
    std::fs::write(r.dir.join("tasks.md"), tasks(" ", " ")).unwrap();
    r.commit_all("tasks");
    r.git(&["checkout", "-q", "-b", "feat/x"]);
    std::fs::write(r.dir.join("tasks.md"), tasks("x", " ")).unwrap();
    r.commit_all("one");
    r.git(&["checkout", "-q", "main"]);
    std::fs::write(r.dir.join("tasks.md"), tasks(" ", "x")).unwrap();
    r.commit_all("two");
    let (_, doc) = land(&r, &Fakes::default(), &args(&["feat/x"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert_eq!(
        std::fs::read(r.dir.join("tasks.md")).unwrap(),
        tasks(" ", "x")
    );
}

// ---- Before and after --------------------------------------------------------------

#[test]
fn provisioning_a_branch_only_the_remote_has_starts_from_it_and_leaves_it_theirs() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/theirs", "t.txt", "t\n");
    r.git(&["push", "-q", "origin", "feat/theirs"]);
    let tip = r.tip("feat/theirs");
    r.git(&["branch", "-D", "feat/theirs"]);
    let wt = provision(&r, &f, "feat/theirs");
    assert_eq!(r.git_in(&wt, &["rev-parse", "HEAD"]), tip);
    let env = r.env(&f);
    let all = crate::app::records::Worktrees::load(&*env.store).unwrap();
    assert!(!all.list[0].made_branch, "clean must not delete it");
}

#[test]
fn a_landed_branch_git_paw_did_not_make_stays_landed_once_cleaned() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    land(&r, &f, &every_branch());
    clean(&r, &f);
    let (_, doc) = clean(&r, &f);
    assert_eq!(doc["cleaned"].as_array().unwrap().len(), 0, "{doc}");
    let next = rows(&r, &f)[0]["next"].to_string();
    assert!(next.contains("git branch -D feat/a"), "{next}");
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), Vec::<String>::new(), "{doc}");
    // Work added since is work to land.
    commit_on(&r, "feat/a", "again.txt");
    edit(&reqs, "feat/a", "state", "merged".into());
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    assert!(!load(&r, &f, "feat/a").cleaned);
}

#[test]
fn clean_leaves_a_branch_another_land_is_taking_elsewhere() {
    use crate::app::records::{Journal, JournalEntry, write};
    let r = gated();
    let f = Fakes::default();
    let wt = provision(&r, &f, "feat/x");
    let env = r.env(&f);
    let running = Journal {
        target: "release".into(),
        pid: 77,
        at: 1,
        entries: vec![JournalEntry {
            branch: "feat/x".into(),
            phase: "rebasing".into(),
            ..JournalEntry::default()
        }],
    };
    write(&*env.store, &Journal::rel("release"), &running).unwrap();
    let name = format!("target-{}", crate::app::records::branch_key("release"));
    let landing = env.store.lock(&name, std::time::Duration::ZERO).unwrap();
    let (_, doc) = clean_named(&r, &f, &["feat/x"]);
    assert!(
        wt.exists() && doc.to_string().contains("is running"),
        "{doc}"
    );
    // It was killed, and another program has its process id by now.
    drop(landing);
    f.procs.0.borrow_mut().alive.push(77);
    clean_named(&r, &f, &["feat/x"]);
    assert!(!wt.exists(), "no land runs");
}

#[test]
fn a_config_git_ignores_is_not_landed_without() {
    let r = Repo::new();
    r.write(".gitignore", ".git-paw/\n");
    r.commit_all("ignore");
    r.write(".git-paw/config.toml", GATED);
    r.branch("feat/x", "x.txt", "x\n");
    let (mut out, _cap) = text();
    let err = run(&r.env(&Fakes::default()), &args(&["feat/x"]), &mut out).unwrap_err();
    assert!(err.to_string().contains("not committed"), "{err}");
}
