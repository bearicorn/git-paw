//! What a landing refuses to lose, what its plan says and leaves out, and
//! host mode while others push and open requests.

use super::*;
use crate::app::records::{BranchRec, branch_key};

/// Writes a git hook in the main checkout's repository.
pub fn hook(r: &Repo, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    let rel = format!(".git/hooks/{name}");
    r.write(&rel, &format!("#!/bin/sh\n{script}\n"));
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(r.dir.join(rel), mode).unwrap();
}

/// Answers before any other script for the same program.
pub fn first(f: &Fakes, program: &str, script: impl Fn() -> crate::ports::RunOutput + 'static) {
    let entry: (Vec<String>, crate::testing::Script) =
        (vec![program.into()], Rc::new(move |_, _| script()));
    f.procs.0.borrow_mut().scripts.insert(0, entry);
}

/// Merges main into `feat/x`, with or without a change neither side made,
/// then moves main again.
fn merge_main(r: &Repo, extra: bool) {
    r.git(&["checkout", "-q", "feat/x"]);
    r.git(&["merge", "-q", "--no-commit", "--no-ff", "main"]);
    if extra {
        r.write("x.txt", "only in the merge\n");
        r.git(&["add", "x.txt"]);
    }
    r.git(&["commit", "-q", "-m", "merge main"]);
    r.git(&["checkout", "-q", "main"]);
    r.write("again.txt", "moved\n");
    r.commit_all("base moves again");
}

#[test]
fn a_merge_with_changes_of_its_own_is_held_and_a_plain_one_lands() {
    let r = behind();
    merge_main(&r, true);
    let before = r.tip("feat/x");
    let f = Fakes::default();
    let (exit, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert_eq!(doc["outcomes"][0]["files"][0], "x.txt");
    assert!(detail(&doc, 0).contains("changes of its own"), "{doc}");
    assert_eq!(r.tip("feat/x"), before);
    let r = behind();
    merge_main(&r, false);
    let (exit, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(r.git(&["log", "--merges", "--format=%s", "main"]), "");
}

#[test]
fn a_rebase_git_refuses_without_a_conflict_says_what_git_said() {
    let r = behind();
    hook(&r, "pre-rebase", "echo not on my watch >&2; exit 1");
    let before = r.tip("feat/x");
    let (_, doc) = land(&r, &Fakes::default(), &args(&["feat/x"]));
    assert_eq!(results(&doc), ["held"]);
    assert!(detail(&doc, 0).contains("not on my watch"), "{doc}");
    assert_eq!(doc["outcomes"][0]["files"].as_array().unwrap().len(), 0);
    assert_eq!(r.tip("feat/x"), before);
}

#[test]
fn a_conflict_names_a_file_with_an_odd_name_as_it_is() {
    let r = Repo::new();
    r.config(GATED);
    let odd = "blå \"bær\".txt";
    r.branch("feat/x", odd, "x\n");
    r.write(odd, "main\n");
    r.commit_all("base moves");
    let (_, doc) = land(&r, &Fakes::default(), &args(&["feat/x"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert_eq!(doc["outcomes"][0]["files"][0], odd);
    let forecast = &doc["plan"]["items"][0]["forecast"];
    assert_eq!(forecast["target_conflicts"][0], odd);
}

#[test]
fn a_rebase_someone_stopped_midway_is_left_to_them() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "same.txt", "x\n");
    let wt = worktree(&r, "feat/x");
    r.write("same.txt", "main\n");
    r.commit_all("base moves");
    let stops = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["rebase", "main"])
        .current_dir(&wt)
        .output()
        .unwrap();
    assert!(!stops.status.success(), "it stops at the conflict");
    let f = Fakes::default();
    let before = r.tip("feat/x");
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["skipped"], "{doc}");
    assert!(detail(&doc, 0).contains("under way"), "{doc}");
    assert_eq!(r.tip("feat/x"), before);
    let env = r.env(&f);
    assert!(r.git_in(&wt, &["status"]).contains("rebase in progress"));
    let (mut out, _cap) = text();
    let again = crate::args::ProvisionArgs {
        target: Some("feat/x".into()),
        ..Default::default()
    };
    let err = crate::app::provision::run(&env, &again, &mut out).unwrap_err();
    assert!(err.to_string().contains("under way"), "{err}");
}

#[test]
fn a_bisect_is_left_to_whoever_runs_it() {
    let r = behind();
    let wt = worktree(&r, "feat/x");
    r.git_in(&wt, &["bisect", "start"]);
    r.git_in(&wt, &["checkout", "-q", "--detach"]);
    let before = r.tip("feat/x");
    let f = Fakes::default();
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["skipped"], "{doc}");
    assert!(detail(&doc, 0).contains("under way"), "{doc}");
    assert_eq!(r.tip("feat/x"), before);
}

#[test]
fn a_file_the_checks_leave_holds_the_branch_and_keeps_no_result() {
    // Nothing moved, so the branch keeps its commit and a result could be
    // taken again.
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "x.txt", "x\n");
    let wt = worktree(&r, "feat/x");
    let f = Fakes::default();
    let left = wt.join("generated.txt");
    f.procs.on(&["run-tests"], move |_, _| {
        std::fs::write(&left, "made by the check\n").unwrap();
        exits(0, "")
    });
    let before = r.tip("feat/x");
    let (exit, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert_eq!(doc["outcomes"][0]["files"][0], "generated.txt");
    assert_eq!(r.tip("feat/x"), before);
    std::fs::remove_file(wt.join("generated.txt")).unwrap();
    let forced = LandArgs {
        force: true,
        ..args(&["feat/x"])
    };
    let (exit, doc) = land(&r, &f, &forced);
    assert_eq!(exit, Exit::Done, "{doc}");
    let runs = f.procs.ran(&["run-tests"]).len();
    assert_eq!(runs, 2, "the first result isn't reused");
}

#[test]
fn a_killed_land_is_undone_even_when_the_worktree_was_deleted() {
    let r = behind();
    let wt = worktree(&r, "feat/x");
    let before = r.tip("feat/x");
    let f = Fakes::default();
    killed(&r, &f);
    assert_ne!(r.tip("feat/x"), before);
    std::fs::remove_dir_all(&wt).unwrap();
    let (mut out, _cap) = text();
    crate::app::land::restore_killed(&r.env(&Fakes::default()), &mut out).unwrap();
    assert_eq!(r.tip("feat/x"), before);
}

#[test]
fn a_target_another_land_holds_attempts_nothing() {
    let r = behind();
    let f = Fakes::default();
    let env = r.env(&f);
    let name = format!("target-{}", branch_key("main"));
    let _held = env.store.lock(&name, std::time::Duration::ZERO).unwrap();
    let main = r.tip("main");
    let (mut out, _cap) = json();
    let err = run(&r.env(&f), &args(&["feat/x"]), &mut out).unwrap_err();
    assert_eq!(err.code(), 2, "{err}");
    assert_eq!(r.tip("main"), main);
    assert!(f.procs.ran(&["run-tests"]).is_empty());
}

#[test]
fn a_target_edited_while_the_gate_ran_is_not_overwritten() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "README.md", "changed\n");
    let f = Fakes::default();
    let readme = r.dir.join("README.md");
    f.procs.on(&["run-tests"], move |_, _| {
        std::fs::write(&readme, "typed meanwhile\n").unwrap();
        exits(0, "")
    });
    let main = r.tip("main");
    let (exit, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert_eq!(doc["outcomes"][0]["files"][0], "README.md");
    assert_eq!(r.tip("main"), main);
    let now = std::fs::read_to_string(r.dir.join("README.md")).unwrap();
    assert_eq!(now, "typed meanwhile\n");
}

#[test]
fn a_target_that_moved_while_the_gate_ran_says_to_land_again() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "x.txt", "x\n");
    let f = Fakes::default();
    let main = r.dir.clone();
    f.procs.on(&["run-tests"], move |_, _| {
        let made = ["commit", "-q", "--allow-empty", "-m", "meanwhile"];
        super::later::by_hand(&main, &made);
        exits(0, "")
    });
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    let says = doc["outcomes"][0]["detail"].as_str().unwrap();
    assert!(says.contains("moved while its checks ran"), "{says}");
    assert!(!says.contains("--no-ff"), "{says}");
}

#[test]
fn a_failed_setup_holds_the_branch_and_runs_no_check() {
    let r = Repo::new();
    r.config(&GATED.replace("[verify]\n", "[verify]\nsetup = [\"install\"]\n"));
    r.branch("feat/x", "x.txt", "x\n");
    let f = Fakes::default();
    f.procs.on(&["install"], |_, _| exits(1, "no network"));
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
    assert!(doc["outcomes"][0].to_string().contains("setup"), "{doc}");
    assert!(f.procs.ran(&["run-tests"]).is_empty());
    assert_ne!(r.tip("main"), r.tip("feat/x"));
}

#[test]
fn an_error_midway_still_says_what_landed_before_it() {
    let r = two_targets();
    r.git(&["branch", "release", "main"]);
    let f = Fakes::default();
    let env = r.env(&f);
    let name = format!("target-{}", branch_key("release"));
    let _held = env.store.lock(&name, std::time::Duration::ZERO).unwrap();
    let (mut out, cap) = json();
    let both = args(&["feat/a", "fix/b"]);
    let err = run(&r.env(&f), &both, &mut out).unwrap_err();
    assert_eq!(results(&cap.json()), ["landed"], "{err}");
    assert_eq!(r.tip("main"), r.tip("feat/a"));
    assert_eq!(err.code(), 1, "something was attempted: {err}");
}

#[test]
fn a_branch_that_loosens_the_gate_is_held_to_the_one_on_the_base() {
    let r = behind();
    r.git(&["checkout", "-q", "feat/x"]);
    let looser = GATED.replace("gate = [\"test\"]", "gate = []");
    assert_ne!(looser, GATED);
    r.write(".git-paw/config.toml", &looser);
    r.commit_all("no gate");
    r.git(&["checkout", "-q", "main"]);
    let f = Fakes::default();
    f.procs.on(&["run-tests"], |_, _| exits(1, ""));
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["held"], "{doc}");
}

// ---- The plan ----------------------------------------------------------------

#[test]
fn the_plan_names_old_tips_and_a_change_to_git_paws_own_config() {
    let r = behind();
    r.git(&["checkout", "-q", "feat/x"]);
    r.write(".git-paw/config.toml", &format!("{GATED}# looser\n"));
    r.commit_all("config");
    r.git(&["checkout", "-q", "main"]);
    let tip = r.tip("feat/x");
    let (mut out, cap) = text();
    let dry = LandArgs {
        dry_run: true,
        ..args(&["feat/x"])
    };
    run(&r.env(&Fakes::default()), &dry, &mut out).unwrap();
    let plan = cap.stdout();
    assert!(plan.contains(&tip[..10]), "{plan}");
    assert!(plan.contains("changes .git-paw/config.toml"), "{plan}");
}

/// Two branch types: features land on main, fixes on `release`.
fn two_targets() -> Repo {
    let r = Repo::new();
    r.config(&format!(
        "{GATED}[branches.fix]\nname = \"fix/{{name}}\"\nland = \"release\"\n"
    ));
    r.branch("feat/a", "a.txt", "a\n");
    r.branch("fix/b", "b.txt", "b\n");
    r
}

#[test]
fn a_branch_whose_target_is_missing_is_left_out_with_the_command_that_makes_it() {
    let r = two_targets();
    let f = Fakes::default();
    let (exit, doc) = land(&r, &f, &args(&["feat/a", "fix/b"]));
    assert_eq!(exit, Exit::StoppedShort, "one that was named didn't land");
    assert_eq!(r.tip("main"), r.tip("feat/a"));
    let why = doc["plan"]["left_out"][0]["reason"].as_str().unwrap();
    assert!(why.contains("git branch release main"), "{why}");
}

#[test]
fn into_moves_one_named_branch_and_leaves_other_types_their_target() {
    let r = two_targets();
    r.git(&["branch", "release", "main"]);
    r.git(&["branch", "next", "main"]);
    let f = Fakes::default();
    let targets = |names: &[&str]| -> Vec<String> {
        let into = LandArgs {
            dry_run: true,
            into: Some("next".into()),
            ..args(names)
        };
        let (_, doc) = land(&r, &f, &into);
        let items = doc["plan"]["items"].as_array().unwrap().clone();
        let target = |i: &serde_json::Value| i["target"].as_str().unwrap().to_string();
        items.iter().map(target).collect()
    };
    assert_eq!(targets(&["feat/a", "fix/b"]), ["next", "release"]);
    assert_eq!(targets(&["fix/b"]), ["next"]);
}

#[test]
fn a_bare_local_land_leaves_out_a_branch_someone_else_pushed() {
    let r = Repo::new();
    let f = Fakes::default();
    fake_host(&r, &f);
    r.config(GATED);
    r.git(&["push", "-q", "origin", "main"]);
    r.branch("feat/theirs", "t.txt", "t\n");
    r.git(&["push", "-q", "-u", "origin", "feat/theirs"]);
    crate::app::worktree::touched(&r.env(&f), "feat/theirs").unwrap();
    let (exit, doc) = land(&r, &f, &every_branch());
    assert_eq!(exit, Exit::NotAttempted, "{doc}");
    let why = doc["plan"]["left_out"][0]["reason"].as_str().unwrap();
    assert!(why.contains("name it to land it"), "{why}");
    let (exit, _) = land(&r, &f, &args(&["feat/theirs"]));
    assert_eq!(exit, Exit::Done);
}

// ---- Host mode, while others are at work -------------------------------------

#[test]
fn a_branch_its_agent_pushed_from_a_provisioned_worktree_is_the_persons() {
    let r = Repo::new();
    let f = Fakes::default();
    fake_host(&r, &f);
    r.config(GATED);
    r.git(&["push", "-q", "origin", "main"]);
    let (mut out, cap) = text();
    let provision = crate::args::ProvisionArgs {
        target: Some("feat/a".into()),
        ..crate::args::ProvisionArgs::default()
    };
    crate::app::provision::run(&r.env(&f), &provision, &mut out).unwrap();
    let wt = std::path::PathBuf::from(cap.stdout().lines().last().unwrap());
    commit_in(&r, &wt, "a.txt");
    r.git_in(&wt, &["push", "-q", "-u", "origin", "feat/a"]);
    let (exit, doc) = land(&r, &f, &every_branch());
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(results(&doc), ["landed"], "{doc}");
}

#[test]
fn a_bare_host_land_leaves_out_a_request_someone_else_opened() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/mine", "m.txt", "m\n");
    r.branch("feat/theirs", "t.txt", "t\n");
    land(&r, &f, &args(&["feat/mine"]));
    reqs.borrow_mut().get_mut("feat/mine").unwrap()["author"] = "me".into();
    land(&r, &f, &args(&["feat/mine"]));
    // Theirs was pushed and opened by hand, then landed once by name.
    r.git(&["push", "-q", "origin", "feat/theirs"]);
    let theirs = serde_json::json!({
        "state": "open", "id": "77", "head": r.tip("feat/theirs"), "target": "main", "author": "them",
    });
    reqs.borrow_mut().insert("feat/theirs".into(), theirs);
    land(&r, &f, &args(&["feat/theirs"]));
    let (_, doc) = land(&r, &f, &every_branch());
    let left = doc["plan"]["left_out"].to_string();
    assert!(left.contains("them opened its request"), "{doc}");
    assert_eq!(doc["plan"]["items"][0]["branch"], "feat/mine");
    // One the person pushed first is theirs once git-paw opened its request.
    r.branch("feat/pushed", "p.txt", "p\n");
    r.git(&["push", "-q", "-u", "origin", "feat/pushed"]);
    land(&r, &f, &args(&["feat/pushed"]));
    let (_, doc) = land(&r, &f, &every_branch());
    let left = doc["plan"]["left_out"].to_string();
    assert!(!left.contains("feat/pushed"), "{doc}");
}

#[test]
fn a_push_during_the_gate_is_never_overwritten() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    commit_on(&r, "feat/a", "mine.txt");
    let before = r.tip("feat/a");
    let r = Rc::new(r);
    let theirs = Rc::new(RefCell::new(String::new()));
    let (repo, tip) = (Rc::clone(&r), Rc::clone(&theirs));
    first(&f, "run-tests", move || {
        *tip.borrow_mut() = push_elsewhere(&repo, "feat/a", "theirs.txt");
        exits(0, "")
    });
    let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert_eq!(remote_tip(&r, "feat/a"), *theirs.borrow());
    assert_eq!(r.tip("feat/a"), before);
    let rec = BranchRec::load(&*r.env(&f).store, "feat/a").unwrap();
    assert!(!rec.pushed.contains(&before), "it never got there");
}

#[test]
fn a_push_that_arrived_though_git_said_it_failed_counts_as_pushed() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    // Sends the commit itself, then fails git-paw's own push.
    hook(
        &r,
        "pre-push",
        "while read local sha ref old; do git push -q --no-verify origin \"$sha:$ref\"; done; exit 1",
    );
    let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(results(&doc), ["requested"]);
    assert_eq!(remote_tip(&r, "feat/a"), r.tip("feat/a"));
}

#[test]
fn with_checks_none_the_requests_ci_is_the_gate() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    let config = std::fs::read_to_string(r.dir.join(".git-paw/config.toml")).unwrap();
    r.config(&config.replace("[land]\n", "[land]\nchecks = \"none\"\n"));
    r.git(&["push", "-q", "origin", "main"]);
    r.branch("feat/a", "a.txt", "a\n");
    let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(remote_tip(&r, "feat/a"), r.tip("feat/a"));
    assert!(f.procs.ran(&["run-tests"]).is_empty());
}

#[test]
fn a_retarget_the_host_refuses_is_said_and_tried_again() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    stacked(&r);
    land(&r, &f, &args(&["feat/parent", "feat/child"]));
    squash_merge(&r, &reqs, "feat/parent");
    first(&f, "host", || exits(1, "no rights"));
    f.procs.0.borrow_mut().scripts[0].0.push("retarget".into());
    let (exit, doc) = land(&r, &f, &every_branch());
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert!(doc.to_string().contains("no rights"), "{doc}");
    assert_eq!(reqs.borrow()["feat/child"]["target"], "feat/parent");
    f.procs.0.borrow_mut().scripts.remove(0);
    let (exit, doc) = land(&r, &f, &every_branch());
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(reqs.borrow()["feat/child"]["target"], "main");
}

#[test]
fn a_host_command_that_fails_without_a_word_is_named() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    first(&f, "host", || exits(1, ""));
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    let said = detail(&doc, 0);
    assert!(said.contains("`host state feat/a` said nothing"), "{doc}");
}

#[test]
fn a_host_that_does_not_answer_holds_the_branch_and_pushes_nothing() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    first(&f, "host", || crate::ports::RunOutput {
        timed_out: true,
        ..exits(1, "")
    });
    let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert!(detail(&doc, 0).contains("no answer in"), "{doc}");
    assert!(r.git(&["ls-remote", "origin", "feat/a"]).is_empty());
}

#[test]
fn a_branch_pushed_again_under_a_cleaned_name_keeps_its_record() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    let env = r.env(&f);
    let mut rec = BranchRec::load(&*env.store, "feat/a").unwrap();
    (rec.landed, rec.cleaned) = (true, true);
    rec.landed_tip = Some(r.tip("main"));
    rec.save(&*env.store).unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(results(&doc), ["requested"], "{doc}");
    let (mut out, _cap) = text();
    crate::app::clean::run(&r.env(&f), &crate::args::CleanArgs::default(), &mut out).unwrap();
    let rec = BranchRec::load(&*r.env(&f).store, "feat/a").unwrap();
    assert_eq!(rec.pushed, [r.tip("feat/a")]);
}

#[test]
fn ticks_from_both_sides_are_kept_through_a_merge() {
    let r = Repo::new();
    r.config(GATED);
    r.write("tasks.md", "- [ ] one\n- [ ] two\n");
    r.commit_all("tasks");
    r.branch("feat/x", "tasks.md", "- [x] one\n- [ ] two\n");
    r.write("tasks.md", "- [ ] one\n- [x] two\n");
    r.commit_all("two");
    r.git(&["checkout", "-q", "feat/x"]);
    // Stops on the conflict, which the person solves by keeping both ticks.
    let merge = std::process::Command::new("git")
        .args(["merge", "-q", "--no-commit", "main"])
        .current_dir(&r.dir)
        .output();
    assert!(!merge.unwrap().status.success());
    r.write("tasks.md", "- [x] one\n- [x] two\n");
    r.commit_all("merge main");
    r.git(&["checkout", "-q", "main"]);
    r.write("again.txt", "x\n");
    r.commit_all("again");
    let (exit, doc) = land(&r, &Fakes::default(), &args(&["feat/x"]));
    assert_eq!(exit, Exit::Done, "{doc}");
    let ticks = std::fs::read_to_string(r.dir.join("tasks.md")).unwrap();
    assert_eq!(ticks, "- [x] one\n- [x] two\n");
}

#[test]
fn a_gate_that_failed_and_left_files_is_tried_again_once_they_are_gone() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "x.txt", "x\n");
    let wt = worktree(&r, "feat/x");
    let f = Fakes::default();
    let left = wt.join("made.txt");
    f.procs.on(&["run-tests"], move |_, _| {
        std::fs::write(&left, "x").unwrap();
        exits(1, "")
    });
    land(&r, &f, &args(&["feat/x"]));
    std::fs::remove_file(wt.join("made.txt")).unwrap();
    let (exit, doc) = land(&r, &Fakes::default(), &every_branch());
    assert_eq!(exit, Exit::Done, "{doc}");
}

#[test]
fn a_change_a_minute_ago_counts_as_work_going_on() {
    let r = Repo::new();
    r.config(GATED);
    let f = Fakes::default();
    r.branch("feat/x", "x.txt", "x\n");
    let (mut out, _cap) = text();
    let provision = crate::args::ProvisionArgs {
        target: Some("feat/x".into()),
        ..crate::args::ProvisionArgs::default()
    };
    crate::app::provision::run(&r.env(&f), &provision, &mut out).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let env = r.env(&f);
    let mut rec = BranchRec::load(&*env.store, "feat/x").unwrap();
    rec.touched_at = Some(now - 600);
    rec.save(&*env.store).unwrap();
    f.clock.0.set(now + 60);
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["skipped"], "{doc}");
}

#[test]
fn a_branch_of_two_types_lands_nowhere_until_it_is_told_where() {
    let r = Repo::new();
    r.config(&format!(
        "{GATED}[branches.other]\nname = \"feat/{{name}}\"\nland = \"release\"\n"
    ));
    r.branch("feat/x", "x.txt", "x\n");
    let main = r.tip("main");
    let (exit, doc) = land(&r, &Fakes::default(), &args(&["feat/x"]));
    assert_eq!(exit, Exit::NotAttempted, "{doc}");
    let why = doc["plan"]["left_out"][0]["reason"].as_str().unwrap();
    assert!(why.contains("feature and other"), "{why}");
    assert_eq!(r.tip("main"), main);
}

#[test]
fn without_a_config_only_named_branches_land() {
    let r = Repo::new();
    r.branch("feat/x", "x.txt", "x\n");
    let f = Fakes::default();
    let main = r.tip("main");
    let (mut out, _cap) = json();
    let err = run(&r.env(&f), &every_branch(), &mut out).unwrap_err();
    assert_eq!(err.code(), 2, "{err}");
    assert!(err.to_string().contains("feat/x"), "{err}");
    assert_eq!(r.tip("main"), main);
    let dry = LandArgs {
        dry_run: true,
        ..every_branch()
    };
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(doc["plan"]["items"][0]["branch"], "feat/x", "{doc}");
    let (exit, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(exit, Exit::Done, "{doc}");
}

#[test]
fn a_run_that_only_skipped_before_it_was_refused_attempted_nothing() {
    let r = two_targets();
    r.git(&["branch", "release", "main"]);
    let busy = worktree(&r, "feat/a");
    let f = Fakes::default();
    f.procs.0.borrow_mut().busy.push(busy);
    let env = r.env(&f);
    let name = format!("target-{}", branch_key("release"));
    let _held = env.store.lock(&name, std::time::Duration::ZERO).unwrap();
    let (mut out, cap) = json();
    let err = run(&r.env(&f), &every_branch(), &mut out).unwrap_err();
    let doc = cap.json();
    assert_eq!(results(&doc), ["skipped"], "{doc}");
    assert_eq!(err.code(), 2, "{err}");
    let why = doc["stopped_by"].as_str().unwrap();
    assert!(why.contains("release"), "{doc}");
}

#[test]
fn hooks_v023_left_are_named_with_the_command_that_removes_them() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "x.txt", "x\n");
    hook(&r, "pre-push", "# >>> git-paw managed hook >>>\nexit 0");
    let (mut out, cap) = text();
    let named = args(&["feat/x"]);
    run(&r.env(&Fakes::default()), &named, &mut out).unwrap();
    let said = cap.stderr();
    assert!(said.contains("git paw doctor --fix"), "{said}");
}

#[test]
fn a_fast_forward_git_refuses_is_told_in_its_words() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "x.txt", "x\n");
    let f = Fakes::default();
    std::fs::write(r.dir.join(".git/index.lock"), "").unwrap();
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    let says = detail(&doc, 0);
    assert!(says.contains("couldn't be fast-forwarded"), "{says}");
    assert!(!says.contains("moved while"), "{says}");
}
