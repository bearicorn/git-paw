//! `land` in-process: real git in a scratch repository, with the gate's
//! checks, the host's commands, busy worktrees, signals and the person at the
//! terminal scripted.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

mod host;
mod killed;
mod later;
mod odd;
mod safety;
mod whose;

use super::run;
use crate::args::LandArgs;
use crate::error::{Exit, PawError};
use crate::testing::{Fakes, GATED, Repo, exits, json, text};

fn args(branches: &[&str]) -> LandArgs {
    LandArgs {
        branches: branches.iter().map(ToString::to_string).collect(),
        json: true,
        ..LandArgs::default()
    }
}

fn results(doc: &serde_json::Value) -> Vec<String> {
    doc["outcomes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["result"].as_str().unwrap().to_string())
        .collect()
}

/// A repository with the gated config and `feat/x` one commit behind `main`.
fn behind() -> Repo {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "x.txt", "x\n");
    r.write("base.txt", "moved\n");
    r.commit_all("base moves");
    r
}

#[test]
fn the_gate_runs_once_on_the_rebased_commit_and_main_fast_forwards() {
    let r = behind();
    let f = Fakes::default();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = Rc::clone(&seen);
    f.procs.on(&["run-tests"], move |_, o| {
        s.borrow_mut().push(o.cwd.clone().unwrap());
        exits(0, "")
    });
    let (mut out, cap) = json();
    let exit = run(&r.env(&f), &args(&["feat/x"]), &mut out).unwrap();
    assert_eq!(exit, Exit::Done);
    assert_eq!(results(&cap.json()), ["landed"]);
    assert_eq!(seen.borrow().len(), 1, "the gate runs once");
    assert_eq!(r.tip("main"), r.tip("feat/x"));
    assert_eq!(
        r.git(&["rev-parse", "feat/x^"]),
        r.tip("main^"),
        "rebased onto the moved main"
    );
}

#[test]
fn a_failed_check_holds_the_branch_and_names_the_check() {
    let r = behind();
    let f = Fakes::default();
    f.procs.on(&["run-tests"], |_, _| exits(1, "1 test failed"));
    let before = r.tip("feat/x");
    let main = r.tip("main");
    let (mut out, cap) = json();
    let exit = run(&r.env(&f), &args(&["feat/x"]), &mut out).unwrap();
    assert_eq!(exit, Exit::StoppedShort);
    let doc = cap.json();
    assert_eq!(results(&doc), ["held"]);
    assert_eq!(doc["outcomes"][0]["checks"][0][0], "test");
    let log = doc["outcomes"][0]["checks"][0][1].as_str().unwrap();
    assert!(
        std::fs::read_to_string(log)
            .unwrap()
            .contains("1 test failed")
    );
    assert_eq!(r.tip("feat/x"), before);
    assert_eq!(r.tip("main"), main);
    assert_eq!(r.git(&["rev-parse", "refs/paw/held/feat/x^"]), main);
}

#[test]
fn a_busy_worktree_is_skipped_until_it_is_named() {
    let r = behind();
    let wt = worktree(&r, "feat/x");
    let f = Fakes::default();
    f.procs.0.borrow_mut().busy.push(wt);
    let (exit, doc) = land(&r, &f, &every_branch());
    assert_eq!(
        exit,
        Exit::NotAttempted,
        "every branch skipped: nothing attempted"
    );
    assert_eq!(results(&doc), ["skipped"]);
    assert!(f.procs.ran(&["run-tests"]).is_empty());
    let (mut out, cap) = text();
    let named = args(&["feat/x"]);
    assert_eq!(run(&r.env(&f), &named, &mut out).unwrap(), Exit::Done);
    assert_eq!(r.tip("main"), r.tip("feat/x"));
    assert!(
        cap.stderr().contains("agent (pid 999) working in it"),
        "{}",
        cap.stderr()
    );
}

#[test]
fn a_signal_during_the_gate_puts_the_branch_back() {
    let r = behind();
    let f = Fakes::default();
    f.procs.0.borrow_mut().signal_after = Some((1, 15));
    let before = r.tip("feat/x");
    let main = r.tip("main");
    let (mut out, _cap) = text();
    let err = run(&r.env(&f), &args(&["feat/x"]), &mut out).unwrap_err();
    assert!(matches!(err, PawError::Interrupted(15)), "{err}");
    assert_eq!(err.code(), 143);
    assert_eq!(r.tip("feat/x"), before);
    assert_eq!(r.tip("main"), main);
}

#[test]
fn a_signal_does_not_keep_a_scratch_worktrees_removal_hook_from_running() {
    let r = behind();
    r.config(&format!(
        "{GATED}[worktree.hooks]\non_create = [\"db\", \"up\"]\non_remove = [\"db\", \"down\"]\n"
    ));
    let f = Fakes::default();
    f.procs.0.borrow_mut().signal_after = Some((2, 15));
    let (mut out, _cap) = text();
    let err = run(&r.env(&f), &args(&["feat/x"]), &mut out).unwrap_err();
    assert!(matches!(err, PawError::Interrupted(15)), "{err}");
    assert_eq!(f.procs.ran(&["run-tests"]).len(), 1);
    assert_eq!(f.procs.ran(&["db", "down"]).len(), 1);
}

#[test]
fn a_bare_land_asks_first_at_a_terminal() {
    let r = behind();
    let f = Fakes::default();
    f.ask.answering(&["n"]);
    let main = r.tip("main");
    let (mut out, _cap) = text();
    let bare = LandArgs::default();
    let err = run(&r.env(&f), &bare, &mut out).unwrap_err();
    assert_eq!(err.code(), 2, "a no attempts nothing: {err}");
    assert_eq!(r.tip("main"), main);
    assert_eq!(f.ask.0.borrow().asked.len(), 1);
    f.ask.answering(&["y"]);
    let (mut out, _cap) = text();
    assert_eq!(run(&r.env(&f), &bare, &mut out).unwrap(), Exit::Done);
    assert_eq!(r.tip("main"), r.tip("feat/x"));
}

/// A host whose requests live in a map, keyed by branch: `request` opens one,
/// `state` lists it, `retarget` moves it.
fn fake_host(r: &Repo, f: &Fakes) -> Rc<RefCell<BTreeMap<String, serde_json::Value>>> {
    let reqs: Rc<RefCell<BTreeMap<String, serde_json::Value>>> = Rc::default();
    let q = Rc::clone(&reqs);
    let remote = r.tmp.path().join("remote.git");
    let dir = r.dir.clone();
    f.procs.on(&["host", "request"], move |argv, _| {
        let (branch, target) = (&argv[2], &argv[3]);
        let head = std::process::Command::new("git")
            .args(["rev-parse", &format!("refs/remotes/origin/{branch}")])
            .current_dir(&dir)
            .output()
            .unwrap();
        let n = q.borrow().len() + 1;
        q.borrow_mut().insert(
            branch.clone(),
            serde_json::json!({ "state": "open", "id": n.to_string(), "head": String::from_utf8_lossy(&head.stdout).trim(), "target": target, "url": format!("https://host/{n}") }),
        );
        exits(0, &format!("https://host/{n}\n"))
    });
    let q = Rc::clone(&reqs);
    f.procs.on(&["host", "state"], move |argv, _| {
        let list = match q.borrow().get(&argv[2]) {
            Some(serde_json::Value::Array(several)) => several.clone(),
            one => one.cloned().into_iter().collect(),
        };
        exits(0, &serde_json::to_string(&list).unwrap())
    });
    let q = Rc::clone(&reqs);
    f.procs.on(&["host", "retarget"], move |argv, _| {
        if let Some(v) = q.borrow_mut().get_mut(&argv[2]) {
            v["target"] = argv[3].clone().into();
        }
        exits(0, "")
    });
    f.procs.on(&["run-tests"], |_, _| exits(0, ""));
    r.git(&[
        "init",
        "-q",
        "--bare",
        "-b",
        "main",
        remote.to_str().unwrap(),
    ]);
    r.git(&["remote", "add", "origin", remote.to_str().unwrap()]);
    reqs
}

#[test]
fn host_mode_lands_a_stack_over_two_days_through_a_squash_merge() {
    let r = Repo::new();
    let f = Fakes::default();
    let reqs = fake_host(&r, &f);
    r.config(&format!(
        "{GATED}[land]\nmode = \"host\"\nrequest = [\"host\", \"request\", \"{{branch}}\", \"{{target}}\"]\nstate = [\"host\", \"state\", \"{{branch}}\"]\nretarget = [\"host\", \"retarget\", \"{{branch}}\", \"{{target}}\"]\n"
    ));
    r.git(&["push", "-q", "origin", "main"]);
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["checkout", "-q", "-b", "feat/b", "feat/a"]);
    r.write("b.txt", "b\n");
    r.commit_all("feat/b");
    r.git(&["checkout", "-q", "main"]);

    // Day one: a request each; the child's targets its parent.
    let (mut out, cap) = json();
    assert_eq!(
        run(&r.env(&f), &args(&["feat/a", "feat/b"]), &mut out).unwrap(),
        Exit::Done
    );
    assert_eq!(results(&cap.json()), ["requested", "requested"]);
    assert_eq!(reqs.borrow()["feat/b"]["target"], "feat/a");

    // The host squash-merges A.
    let other = r.tmp.path().join("other");
    r.git(&[
        "clone",
        "-q",
        r.tmp.path().join("remote.git").to_str().unwrap(),
        other.to_str().unwrap(),
    ]);
    r.git_in(&other, &["merge", "-q", "--squash", "origin/feat/a"]);
    r.git_in(&other, &["commit", "-q", "-m", "A, squashed"]);
    r.git_in(&other, &["push", "-q", "origin", "main"]);
    reqs.borrow_mut().get_mut("feat/a").unwrap()["state"] = "merged".into();

    // Day two: A is recorded as landed; B is restacked onto main without
    // A's commit, pushed with a lease and retargeted.
    let all = LandArgs {
        all: true,
        json: true,
        ..LandArgs::default()
    };
    let (mut out, cap) = json();
    assert_eq!(run(&r.env(&f), &all, &mut out).unwrap(), Exit::Done);
    assert_eq!(results(&cap.json()), ["landed", "pushed"]);
    assert_eq!(
        r.git(&["log", "--format=%s", "origin/main..origin/feat/b"]),
        "feat/b"
    );
    assert_eq!(reqs.borrow()["feat/b"]["target"], "main");
    assert_eq!(
        f.procs.ran(&["host", "request"]).len(),
        2,
        "no second request"
    );
}

#[test]
fn a_conflict_holds_the_later_branch_on_its_old_tip() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/a", "same.txt", "a\n");
    r.branch("feat/b", "same.txt", "b\n");
    let f = Fakes::default();
    let b = r.tip("feat/b");
    let (mut out, cap) = json();
    let exit = run(&r.env(&f), &args(&["feat/a", "feat/b"]), &mut out).unwrap();
    assert_eq!(exit, Exit::StoppedShort);
    let doc = cap.json();
    assert_eq!(
        doc["plan"]["items"][1]["forecast"]["collides_with"][0],
        "feat/a"
    );
    assert_eq!(results(&doc), ["landed", "held"]);
    assert_eq!(doc["outcomes"][1]["files"][0], "same.txt");
    assert_eq!(r.tip("feat/b"), b);
    assert_eq!(r.tip("main"), r.tip("feat/a"));
}

#[test]
fn a_stacked_child_lands_after_its_parent_without_replaying_it() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/parent", "p.txt", "p\n");
    r.git(&["checkout", "-q", "-b", "feat/child", "feat/parent"]);
    r.write("c.txt", "c\n");
    r.commit_all("child");
    r.git(&["checkout", "-q", "main"]);
    r.write("base.txt", "moved\n");
    r.commit_all("base moves");
    let f = Fakes::default();
    let (mut out, cap) = json();
    assert_eq!(
        run(&r.env(&f), &args(&["feat/child", "feat/parent"]), &mut out).unwrap(),
        Exit::Done
    );
    let doc = cap.json();
    let order: Vec<&str> = doc["plan"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["branch"].as_str().unwrap())
        .collect();
    assert_eq!(order, ["feat/parent", "feat/child"]);
    assert_eq!(
        r.git(&["log", "--format=%s", "main"])
            .matches("feat/parent")
            .count(),
        1
    );
    assert_eq!(r.tip("main"), r.tip("feat/child"));
}

#[test]
fn with_no_gate_a_branch_that_needs_a_rebase_is_held() {
    let r = Repo::new();
    r.config("version = 3\n[branches.feature]\nname = \"feat/{name}\"\n");
    r.branch("feat/x", "x.txt", "x\n");
    r.write("base.txt", "moved\n");
    r.commit_all("base moves");
    let before = r.tip("feat/x");
    let f = Fakes::default();
    let (mut out, cap) = text();
    assert_eq!(
        run(&r.env(&f), &args(&["feat/x"]), &mut out).unwrap(),
        Exit::StoppedShort
    );
    assert!(
        cap.stdout().contains("no gate configured"),
        "{}",
        cap.stdout()
    );
    assert_eq!(r.tip("feat/x"), before);
}

#[test]
fn a_bare_land_off_a_terminal_needs_names_or_all() {
    let r = behind();
    let f = Fakes::default();
    let (mut out, _cap) = text();
    let err = run(&r.env(&f), &LandArgs::default(), &mut out).unwrap_err();
    assert_eq!(err.code(), 2);
    assert!(err.to_string().contains("--all"), "{err}");
}

#[test]
fn uncommitted_changes_hold_the_branch_even_with_force_and_its_agent_cannot_land_it() {
    let r = behind();
    let wt = r.tmp.path().join("wt-x");
    r.git(&["worktree", "add", "-q", wt.to_str().unwrap(), "feat/x"]);
    std::fs::write(wt.join("x.txt"), "edited\n").unwrap();
    let f = Fakes::default();
    let forced = LandArgs {
        force: true,
        ..args(&["feat/x"])
    };
    let (mut out, cap) = json();
    assert_eq!(
        run(&r.env(&f), &forced, &mut out).unwrap(),
        Exit::StoppedShort
    );
    assert_eq!(cap.json()["outcomes"][0]["files"][0], "x.txt");
    // Run from a worktree git-paw provisioned, land refuses outright.
    let r2 = behind();
    let f2 = Fakes::default();
    let (mut out, cap) = text();
    crate::app::provision::run(
        &r2.env(&f2),
        &crate::args::ProvisionArgs {
            target: Some("feat/x".into()),
            ..Default::default()
        },
        &mut out,
    )
    .unwrap();
    let path = cap.stdout().lines().last().unwrap().to_string();
    let mut env = r2.env(&f2);
    env.cwd = std::path::PathBuf::from(path);
    let (mut out, _cap) = text();
    let err = run(&env, &args(&["feat/x"]), &mut out).unwrap_err();
    assert_eq!(err.code(), 2);
    assert!(err.to_string().contains("main checkout"), "{err}");
}

#[test]
fn the_target_is_not_moved_over_uncommitted_changes_it_would_overwrite() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "README.md", "changed\n");
    r.write("README.md", "local edit\n");
    let main = r.tip("main");
    let f = Fakes::default();
    let (mut out, cap) = json();
    assert_eq!(
        run(&r.env(&f), &args(&["feat/x"]), &mut out).unwrap(),
        Exit::StoppedShort
    );
    assert_eq!(cap.json()["outcomes"][0]["files"][0], "README.md");
    assert_eq!(r.tip("main"), main);
}

fn host_repo(f: &Fakes) -> (Repo, Rc<RefCell<BTreeMap<String, serde_json::Value>>>) {
    let r = Repo::new();
    let reqs = fake_host(&r, f);
    r.config(&format!(
        "{GATED}[land]\nmode = \"host\"\nrequest = [\"host\", \"request\", \"{{branch}}\", \"{{target}}\"]\nstate = [\"host\", \"state\", \"{{branch}}\"]\nretarget = [\"host\", \"retarget\", \"{{branch}}\", \"{{target}}\"]\n"
    ));
    r.git(&["push", "-q", "origin", "main"]);
    (r, reqs)
}

#[test]
fn a_closed_request_holds_the_branch_and_names_the_way_on() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    let (mut out, _cap) = text();
    assert_eq!(
        run(&r.env(&f), &args(&["feat/a"]), &mut out).unwrap(),
        Exit::Done
    );
    reqs.borrow_mut().get_mut("feat/a").unwrap()["state"] = "closed".into();
    let (mut out, cap) = text();
    assert_eq!(
        run(&r.env(&f), &args(&["feat/a"]), &mut out).unwrap(),
        Exit::StoppedShort
    );
    assert!(cap.stdout().contains("reopen it"), "{}", cap.stdout());
}

#[test]
fn a_remote_copy_the_person_pushed_is_replaced_only_with_a_yes() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["push", "-q", "origin", "feat/a"]);
    r.write("main.txt", "moved\n");
    r.commit_all("main moves");
    r.git(&["push", "-q", "origin", "main"]);
    let theirs = r.tip("feat/a");
    let remote_tip = |r: &Repo| {
        r.git(&["ls-remote", "origin", "refs/heads/feat/a"])
            .split_whitespace()
            .next()
            .unwrap()
            .to_string()
    };
    // Off a terminal: skipped, the remote copy untouched.
    let (mut out, cap) = json();
    assert_eq!(
        run(&r.env(&f), &args(&["feat/a"]), &mut out).unwrap(),
        Exit::StoppedShort
    );
    assert_eq!(results(&cap.json()), ["skipped"]);
    assert_eq!(remote_tip(&r), theirs);
    // At a terminal, a no keeps it too; a yes replaces it.
    f.ask.answering(&["n"]);
    let (mut out, _cap) = json();
    assert_eq!(
        run(&r.env(&f), &args(&["feat/a"]), &mut out).unwrap(),
        Exit::StoppedShort
    );
    assert_eq!(remote_tip(&r), theirs);
    f.ask.answering(&["y"]);
    let (mut out, _cap) = json();
    assert_eq!(
        run(&r.env(&f), &args(&["feat/a"]), &mut out).unwrap(),
        Exit::Done
    );
    assert_ne!(remote_tip(&r), theirs);
}

#[test]
fn a_stacked_child_waits_when_its_parent_is_skipped_as_in_use() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/parent", "p.txt", "p\n");
    let wt = r.tmp.path().join("wt-parent");
    r.git(&["worktree", "add", "-q", wt.to_str().unwrap(), "feat/parent"]);
    r.git(&["branch", "feat/child", "feat/parent"]);
    let child_wt = r.tmp.path().join("wt-child");
    r.git(&[
        "worktree",
        "add",
        "-q",
        child_wt.to_str().unwrap(),
        "feat/child",
    ]);
    r.git_in(&child_wt, &["commit", "-q", "--allow-empty", "-m", "child"]);
    let f = Fakes::default();
    f.procs.0.borrow_mut().busy.push(wt);
    let main = r.tip("main");
    let (mut out, cap) = json();
    let all = LandArgs {
        all: true,
        json: true,
        ..LandArgs::default()
    };
    assert_eq!(run(&r.env(&f), &all, &mut out).unwrap(), Exit::NotAttempted);
    let doc = cap.json();
    assert_eq!(results(&doc), ["skipped", "skipped"]);
    assert!(
        doc["outcomes"][1]["detail"]
            .as_str()
            .unwrap()
            .contains("waits on feat/parent")
    );
    assert_eq!(
        r.tip("main"),
        main,
        "main must not take the parent's commits through the child"
    );
}

// ---- Putting branches back -------------------------------------------------

/// A branch's own worktree, outside the repository.
fn worktree(r: &Repo, branch: &str) -> std::path::PathBuf {
    let wt = r.tmp.path().join(branch.replace('/', "-"));
    r.git(&["worktree", "add", "-q", wt.to_str().unwrap(), branch]);
    wt.canonicalize().unwrap()
}

/// Commits a file in a worktree, the way an agent still at work would.
fn commit_in(r: &Repo, wt: &std::path::Path, file: &str) -> String {
    std::fs::write(wt.join(file), "work\n").unwrap();
    r.git_in(wt, &["add", file]);
    r.git_in(wt, &["commit", "-q", "-m", file]);
    r.git_in(wt, &["rev-parse", "HEAD"])
}

fn every_branch() -> LandArgs {
    LandArgs {
        all: true,
        json: true,
        ..LandArgs::default()
    }
}

/// Runs `land` and returns its exit code and JSON.
fn land(r: &Repo, f: &Fakes, args: &LandArgs) -> (Exit, serde_json::Value) {
    let (mut out, cap) = json();
    let exit = run(&r.env(f), args, &mut out).unwrap();
    (exit, cap.json())
}

fn detail(doc: &serde_json::Value, n: usize) -> &str {
    doc["outcomes"][n]["detail"].as_str().unwrap()
}

#[test]
fn a_commit_made_while_the_gate_ran_is_kept_and_both_tips_are_named() {
    let r = behind();
    let wt = worktree(&r, "feat/x");
    let before = r.tip("feat/x");
    let f = Fakes::default();
    let (dir, made) = (wt.clone(), Rc::new(RefCell::new(String::new())));
    let m = Rc::clone(&made);
    f.procs.on(&["run-tests"], move |_, _| {
        let r = std::process::Command::new("sh")
            .args(["-c", "echo late > late.txt && git add late.txt && git -c user.name=t -c user.email=t@example.com commit -q -m late && git rev-parse HEAD"])
            .current_dir(&dir)
            .output()
            .unwrap();
        *m.borrow_mut() = String::from_utf8_lossy(&r.stdout).trim().to_string();
        exits(1, "")
    });
    let (exit, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(exit, Exit::StoppedShort);
    assert_eq!(r.tip("feat/x"), *made.borrow(), "the new commit stays");
    assert!(wt.join("late.txt").exists());
    let said = detail(&doc, 0);
    assert!(
        said.contains(&before) && said.contains(made.borrow().as_str()),
        "{said}"
    );
}

#[test]
fn an_edit_made_while_the_gate_ran_survives_a_failed_gate() {
    let r = behind();
    let wt = worktree(&r, "feat/x");
    let f = Fakes::default();
    let edited = wt.join("x.txt");
    f.procs.on(&["run-tests"], move |_, _| {
        std::fs::write(&edited, "half-done\n").unwrap();
        exits(1, "")
    });
    let before = r.tip("feat/x");
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(
        std::fs::read_to_string(wt.join("x.txt")).unwrap(),
        "half-done\n"
    );
    assert!(detail(&doc, 0).contains(&before), "{doc}");
}

#[test]
fn a_branch_worked_on_while_a_passing_gate_ran_does_not_land() {
    let r = behind();
    let wt = worktree(&r, "feat/x");
    let f = Fakes::default();
    let edited = wt.join("x.txt");
    f.procs.on(&["run-tests"], move |_, _| {
        std::fs::write(&edited, "half-done\n").unwrap();
        exits(0, "")
    });
    let main = r.tip("main");
    let (exit, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(exit, Exit::StoppedShort, "{doc}");
    assert_eq!(doc["outcomes"][0]["files"][0], "x.txt");
    assert_eq!(r.tip("main"), main);
}

/// Runs a `land` that dies while its gate runs, leaving everything as a
/// killed process does.
fn killed(r: &Repo, f: &Fakes) {
    f.procs.on(&["run-tests"], |_, _| panic!("killed"));
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let (mut out, _cap) = json();
        let _ = run(&r.env(f), &args(&["feat/x"]), &mut out);
    }));
    assert!(died.is_err(), "the gate was reached");
    let env = r.env(f);
    crate::app::records::Worktrees::update(&*env.store, |all| {
        for w in all.list.iter_mut().filter(|w| w.purpose == "scratch") {
            w.pid = Some(7);
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn the_next_land_puts_back_what_a_killed_one_left() {
    let r = behind();
    let before = r.tip("feat/x");
    let f = Fakes::default();
    killed(&r, &f);
    assert_ne!(r.tip("feat/x"), before, "it died with the branch rebased");
    assert_eq!(r.git(&["worktree", "list"]).lines().count(), 2);
    let f = Fakes::default();
    f.procs.on(&["run-tests"], |_, _| exits(1, ""));
    let (mut out, cap) = text();
    run(&r.env(&f), &args(&["feat/x"]), &mut out).unwrap();
    assert_eq!(r.tip("feat/x"), before);
    assert_eq!(
        r.git(&["worktree", "list"]).lines().count(),
        1,
        "its scratch worktree is gone"
    );
    let said = cap.stderr();
    assert!(said.contains("feat/x is back on its old tip"), "{said}");
}

#[test]
fn what_was_committed_after_a_killed_land_is_never_reset() {
    let r = behind();
    let wt = worktree(&r, "feat/x");
    let f = Fakes::default();
    killed(&r, &f);
    let new = commit_in(&r, &wt, "after.txt");
    let f = Fakes::default();
    let env = r.env(&f);
    let (mut out, _cap) = text();
    let said = super::restore_killed(&env, &mut out).unwrap().join("\n");
    assert_eq!(r.tip("feat/x"), new);
    assert!(
        said.contains(&new) && said.contains("gained commits"),
        "{said}"
    );
    assert!(
        super::restore_killed(&env, &mut out).unwrap().is_empty(),
        "it is reported once"
    );
}

#[test]
fn a_scratch_worktree_goes_once_its_command_ended() {
    let r = behind();
    let f = Fakes::default();
    let env = r.env(&f);
    let left = crate::app::worktree::scratch(&env, "feat/x").unwrap();
    let (mut out, _cap) = text();
    super::restore_killed(&env, &mut out).unwrap();
    assert!(std::path::Path::new(&left.path).exists(), "still in use");
    crate::app::records::Worktrees::update(&*env.store, |all| {
        all.list[0].pid = Some(7);
        Ok(())
    })
    .unwrap();
    super::restore_killed(&env, &mut out).unwrap();
    assert!(!std::path::Path::new(&left.path).exists());
}

#[test]
fn a_running_land_is_left_alone() {
    let r = behind();
    let f = Fakes::default();
    killed(&r, &f);
    let rebased = r.tip("feat/x");
    let env = r.env(&f);
    let _held = env
        .store
        .lock(
            &format!("target-{}", crate::app::records::branch_key("main")),
            std::time::Duration::ZERO,
        )
        .unwrap();
    crate::app::records::Worktrees::update(&*env.store, |all| {
        all.list[0].pid = Some(77);
        Ok(())
    })
    .unwrap();
    f.procs.0.borrow_mut().alive.push(77);
    let (mut out, _cap) = text();
    assert!(
        super::restore_killed(&r.env(&f), &mut out)
            .unwrap()
            .is_empty()
    );
    assert_eq!(r.tip("feat/x"), rebased);
    assert_eq!(r.git(&["worktree", "list"]).lines().count(), 2);
}

#[test]
fn a_signal_midway_still_reports_and_counts_what_landed() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/a", "a.txt", "a\n");
    r.branch("feat/b", "b.txt", "b\n");
    let f = Fakes::default();
    f.procs.0.borrow_mut().signal_after = Some((2, 15));
    let b = r.tip("feat/b");
    let (mut out, cap) = json();
    let env = r.env(&f);
    let err = run(&env, &args(&["feat/a", "feat/b"]), &mut out).unwrap_err();
    assert!(matches!(err, PawError::Interrupted(15)), "{err}");
    assert_eq!(results(&cap.json()), ["landed", "held"]);
    assert_eq!(r.tip("main"), r.tip("feat/a"));
    assert_eq!(r.tip("feat/b"), b);
    let log = env.store.read("usage.jsonl").unwrap().unwrap();
    assert_eq!(log.lines().count(), 1, "one line for one land: {log}");
    assert!(log.contains("feat/a") && !log.contains("feat/b"), "{log}");
}

#[test]
fn a_signal_at_the_question_stops_the_land() {
    let r = behind();
    let f = Fakes::default();
    f.ask.answering(&["n"]);
    f.procs.0.borrow_mut().signal_after = Some((0, 2));
    let (mut out, _cap) = text();
    let err = run(&r.env(&f), &LandArgs::default(), &mut out).unwrap_err();
    assert_eq!(err.code(), 130, "{err}");
}

// ---- What a landing takes ---------------------------------------------------

#[test]
fn untracked_files_hold_a_branch_until_it_is_named_with_force() {
    let r = behind();
    let wt = worktree(&r, "feat/x");
    std::fs::write(wt.join("forgotten.txt"), "needed\n").unwrap();
    let f = Fakes::default();
    let (exit, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(exit, Exit::StoppedShort);
    assert_eq!(doc["outcomes"][0]["files"][0], "forgotten.txt");
    assert!(
        f.procs.ran(&["run-tests"]).is_empty(),
        "no gate for nothing"
    );
    let forced = LandArgs {
        force: true,
        ..args(&["feat/x"])
    };
    let (exit, doc) = land(&r, &f, &forced);
    assert_eq!(exit, Exit::Done, "{doc}");
    assert!(wt.join("forgotten.txt").exists());
}

#[test]
fn gits_index_lock_skips_even_a_named_branch() {
    let r = behind();
    let wt = worktree(&r, "feat/x");
    let lock = r.git_in(&wt, &["rev-parse", "--absolute-git-dir"]) + "/index.lock";
    std::fs::write(&lock, "").unwrap();
    let f = Fakes::default();
    let (exit, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(exit, Exit::StoppedShort);
    assert_eq!(results(&doc), ["skipped"]);
    assert!(detail(&doc, 0).contains("index lock"), "{doc}");
}

#[test]
fn a_branch_whose_worktree_folder_is_gone_is_held_with_the_way_on() {
    let r = behind();
    let wt = worktree(&r, "feat/x");
    std::fs::remove_dir_all(&wt).unwrap();
    let f = Fakes::default();
    let (exit, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(exit, Exit::StoppedShort);
    assert!(detail(&doc, 0).contains("git worktree prune"), "{doc}");
}

/// `feat/child` on top of `feat/parent`, in separate worktrees of nobody.
fn stacked(r: &Repo) {
    r.branch("feat/parent", "p.txt", "p\n");
    r.git(&["checkout", "-q", "-b", "feat/child", "feat/parent"]);
    r.write("c.txt", "c\n");
    r.commit_all("feat/child");
    r.git(&["checkout", "-q", "main"]);
}

#[test]
fn a_bare_land_leaves_out_what_is_built_on_a_held_branch() {
    let r = Repo::new();
    r.config(GATED);
    stacked(&r);
    let f = Fakes::default();
    f.procs.on(&["run-tests"], |_, _| exits(1, ""));
    let (_, doc) = land(&r, &f, &args(&["feat/parent"]));
    assert_eq!(results(&doc), ["held"]);
    let f = Fakes::default();
    let main = r.tip("main");
    let (exit, doc) = land(&r, &f, &every_branch());
    assert_eq!(exit, Exit::NotAttempted, "{doc}");
    assert_eq!(r.tip("main"), main, "the held commits didn't come along");
    let why = doc["plan"]["left_out"].to_string();
    assert!(why.contains("waits on feat/parent"), "{why}");
}

#[test]
fn a_named_branch_says_whose_commits_it_takes_along() {
    let r = Repo::new();
    r.config(GATED);
    stacked(&r);
    let f = Fakes::default();
    let mut dry = LandArgs {
        dry_run: true,
        ..args(&["feat/child"])
    };
    let (exit, doc) = land(&r, &f, &dry);
    let left = &doc["plan"]["left_out"][0];
    let why = left["reason"].as_str().unwrap();
    assert_eq!(exit, Exit::Done, "{doc}");
    assert!(why.contains("made from feat/parent"), "{why}");
    assert!(
        why.contains("git paw land feat/child --base main;"),
        "{why}"
    );
    assert_eq!(left["commits"][0]["subject"], "feat/parent", "{doc}");
    dry.base = Some("main".into());
    let (_, doc) = land(&r, &f, &dry);
    assert_eq!(doc["plan"]["items"][0]["carries"][0], "feat/parent");
}

#[test]
fn a_bare_land_tries_again_what_no_commit_would_fix() {
    let r = behind();
    let wt = worktree(&r, "feat/x");
    std::fs::write(wt.join("x.txt"), "edited\n").unwrap();
    let f = Fakes::default();
    let (_, doc) = land(&r, &f, &args(&["feat/x"]));
    assert_eq!(results(&doc), ["held"]);
    r.git_in(&wt, &["checkout", "-q", "--", "x.txt"]);
    let (exit, doc) = land(&r, &f, &every_branch());
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(results(&doc), ["landed"]);
}

// ---- Host mode ---------------------------------------------------------------

type Requests = Rc<RefCell<BTreeMap<String, serde_json::Value>>>;

fn remote_tip(r: &Repo, branch: &str) -> String {
    r.git(&["ls-remote", "origin", &format!("refs/heads/{branch}")])
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string()
}

/// Another clone of the remote, where the host's own commits are made.
fn elsewhere(r: &Repo) -> std::path::PathBuf {
    let other = r.tmp.path().join("other");
    if !other.exists() {
        let remote = r.tmp.path().join("remote.git");
        r.git(&[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            other.to_str().unwrap(),
        ]);
    }
    r.git_in(&other, &["fetch", "-q", "origin"]);
    other
}

/// The host squash-merges a branch into main.
fn squash_merge(r: &Repo, reqs: &Requests, branch: &str) {
    let other = elsewhere(r);
    r.git_in(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
    r.git_in(
        &other,
        &["merge", "-q", "--squash", &format!("origin/{branch}")],
    );
    r.git_in(&other, &["commit", "-q", "-m", "squashed"]);
    r.git_in(&other, &["push", "-q", "origin", "main"]);
    reqs.borrow_mut().get_mut(branch).unwrap()["state"] = "merged".into();
}

/// Someone else pushes a commit to a branch on the host.
fn push_elsewhere(r: &Repo, branch: &str, file: &str) -> String {
    let other = elsewhere(r);
    r.git_in(
        &other,
        &["checkout", "-q", "-B", branch, &format!("origin/{branch}")],
    );
    let tip = commit_in(r, &other, file);
    r.git_in(&other, &["push", "-q", "origin", branch]);
    tip
}

/// Main moves on the host.
fn main_moves(r: &Repo, file: &str) {
    let other = elsewhere(r);
    r.git_in(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
    commit_in(r, &other, file);
    r.git_in(&other, &["push", "-q", "origin", "main"]);
}

/// Commits on a branch in the main checkout, then goes back to main.
fn commit_on(r: &Repo, branch: &str, file: &str) {
    r.git(&["checkout", "-q", branch]);
    r.write(file, "more\n");
    r.commit_all(file);
    r.git(&["checkout", "-q", "main"]);
}

#[test]
fn a_bare_host_land_takes_only_branches_it_pushed_before() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    r.branch("feat/private", "p.txt", "p\n");
    land(&r, &f, &args(&["feat/a"]));
    // Known to git-paw, but never pushed.
    let env = r.env(&f);
    crate::app::worktree::touched(&env, "feat/private").unwrap();
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["up_to_date"]);
    assert_eq!(doc["plan"]["others"][0], "feat/private");
    assert_eq!(remote_tip(&r, "feat/private"), "");
    assert_eq!(reqs.borrow().len(), 1);
}

#[test]
fn commits_someone_pushed_to_the_remote_copy_are_never_overwritten() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    let theirs = push_elsewhere(&r, "feat/a", "review-fix.txt");
    commit_on(&r, "feat/a", "mine.txt");
    let forced = LandArgs {
        rewrite_remote: true,
        force: true,
        ..args(&["feat/a"])
    };
    let (exit, doc) = land(&r, &f, &forced);
    assert_eq!(exit, Exit::StoppedShort);
    assert_eq!(results(&doc), ["held"]);
    assert_eq!(remote_tip(&r, "feat/a"), theirs);
    let next = doc["outcomes"][0]["next"][1].as_str().unwrap();
    assert!(next.contains("pull --rebase origin feat/a"), "{next}");
}

#[test]
fn a_branch_with_nothing_of_its_own_takes_the_remote_commits_first() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    let theirs = push_elsewhere(&r, "feat/a", "review-fix.txt");
    main_moves(&r, "moved.txt");
    // It takes them at once; rewriting them on the host needs a yes.
    let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(exit, Exit::StoppedShort);
    assert_eq!(results(&doc), ["skipped"], "{doc}");
    assert_eq!(r.tip("feat/a"), theirs);
    assert_eq!(remote_tip(&r, "feat/a"), theirs);
    let allowed = LandArgs {
        rewrite_remote: true,
        ..args(&["feat/a"])
    };
    let (exit, doc) = land(&r, &f, &allowed);
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(
        r.git(&["log", "--format=%s", "origin/main..origin/feat/a"]),
        "review-fix.txt\nfeat/a",
        "rebased with the commit from the host"
    );
    assert_eq!(remote_tip(&r, "feat/a"), r.tip("feat/a"));
    assert_ne!(remote_tip(&r, "feat/a"), theirs);
}

#[test]
fn a_merge_the_host_added_counts_as_nothing_new_and_goes_with_the_next_push() {
    let f = Fakes::default();
    let (r, _reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    main_moves(&r, "moved.txt");
    // The host's "update branch" button.
    let other = elsewhere(&r);
    r.git_in(&other, &["checkout", "-q", "-B", "feat/a", "origin/feat/a"]);
    r.git_in(&other, &["merge", "-q", "--no-edit", "origin/main"]);
    r.git_in(&other, &["push", "-q", "origin", "feat/a"]);
    let merged = remote_tip(&r, "feat/a");
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["up_to_date"], "{doc}");
    assert_eq!(remote_tip(&r, "feat/a"), merged);
    commit_on(&r, "feat/a", "more.txt");
    let (exit, doc) = land(&r, &f, &every_branch());
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(
        r.git(&["log", "--format=%s", "origin/main..origin/feat/a"]),
        "more.txt\nfeat/a"
    );
    let next = doc["outcomes"][0]["next"][0].as_str().unwrap();
    assert!(next.contains("without the merge the host added"), "{next}");
}

#[test]
fn commits_after_the_merge_get_a_request_of_their_own() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    r.branch("feat/a", "a.txt", "a\n");
    land(&r, &f, &args(&["feat/a"]));
    squash_merge(&r, &reqs, "feat/a");
    commit_on(&r, "feat/a", "after.txt");
    let (_, doc) = land(&r, &f, &every_branch());
    assert_eq!(results(&doc), ["landed"]);
    let next = doc["outcomes"][0]["next"][0].as_str().unwrap();
    assert!(next.contains("1 commit(s) since"), "{next}");
    let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(results(&doc), ["requested"]);
    assert_eq!(f.procs.ran(&["host", "request"]).len(), 2);
    assert_eq!(
        r.git(&["log", "--format=%s", "origin/main..origin/feat/a"]),
        "after.txt",
        "only the new commit"
    );
}

#[test]
fn a_host_command_that_failed_is_tried_again_by_the_next_bare_land() {
    let f = Fakes::default();
    let down = Rc::new(RefCell::new(true));
    let d = Rc::clone(&down);
    let (r, _reqs) = {
        // Answers before the host's own script, while the host is down.
        let (r, reqs) = host_repo(&f);
        let real = f
            .procs
            .0
            .borrow()
            .scripts
            .iter()
            .find(|(p, _)| p == &["host", "request"])
            .map(|(_, s)| Rc::clone(s))
            .unwrap();
        f.procs.0.borrow_mut().scripts.insert(
            0,
            (
                vec!["host".into(), "request".into()],
                Rc::new(move |argv, opts| {
                    if *d.borrow() {
                        exits(1, "")
                    } else {
                        real(argv, opts)
                    }
                }),
            ),
        );
        (r, reqs)
    };
    r.branch("feat/a", "a.txt", "a\n");
    let (exit, doc) = land(&r, &f, &args(&["feat/a"]));
    assert_eq!(exit, Exit::StoppedShort);
    assert_eq!(results(&doc), ["held"]);
    assert_eq!(
        remote_tip(&r, "feat/a"),
        r.tip("feat/a"),
        "pushed all the same"
    );
    *down.borrow_mut() = false;
    let (exit, doc) = land(&r, &f, &every_branch());
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(results(&doc), ["requested"]);
    assert_eq!(
        f.procs.ran(&["run-tests"]).len(),
        1,
        "the gate's result kept"
    );
}

#[test]
fn a_child_of_a_landed_parent_lands_on_a_later_day() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    stacked(&r);
    land(&r, &f, &args(&["feat/parent", "feat/child"]));
    squash_merge(&r, &reqs, "feat/parent");
    // The day the parent's merge is noticed, the child's gate fails.
    let bad = Fakes {
        procs: f.procs.clone(),
        ..Fakes::default()
    };
    bad.procs
        .0
        .borrow_mut()
        .scripts
        .insert(0, (vec!["run-tests".into()], Rc::new(|_, _| exits(1, ""))));
    let (_, doc) = land(&r, &bad, &every_branch());
    assert_eq!(results(&doc), ["landed", "held"], "{doc}");
    f.procs.0.borrow_mut().scripts.remove(0);
    // Cleaning the parent away keeps what the child is moved by.
    let (mut out, _cap) = text();
    crate::app::clean::run(&r.env(&f), &crate::args::CleanArgs::default(), &mut out).unwrap();
    let on_remote = |b: &str| {
        !r.git(&["ls-remote", "origin", &format!("refs/heads/{b}")])
            .is_empty()
    };
    assert!(on_remote("feat/parent"), "the child's request targets it");
    r.git(&["branch", "-D", "feat/parent"]);
    commit_on(&r, "feat/child", "fix.txt");
    let (exit, doc) = land(&r, &f, &every_branch());
    assert_eq!(exit, Exit::Done, "{doc}");
    assert_eq!(results(&doc), ["pushed"]);
    assert_eq!(
        r.git(&["log", "--format=%s", "origin/main..origin/feat/child"]),
        "fix.txt\nfeat/child"
    );
    assert_eq!(reqs.borrow()["feat/child"]["target"], "main");
    // Once the child landed too, nothing needs the parent's record.
    squash_merge(&r, &reqs, "feat/child");
    land(&r, &f, &every_branch());
    let known = |env: &crate::app::Env| {
        let all = crate::app::records::BranchRec::all(&*env.store).unwrap();
        all.iter().any(|b| b.branch == "feat/parent")
    };
    assert!(known(&r.env(&f)));
    for _ in 0..2 {
        let (mut out, _cap) = text();
        crate::app::clean::run(&r.env(&f), &crate::args::CleanArgs::default(), &mut out).unwrap();
    }
    assert!(!known(&r.env(&f)), "it is dropped at last");
    assert!(!on_remote("feat/parent"), "and so is its remote copy");
}

#[test]
fn the_host_plan_names_each_push_retarget_and_approved_request() {
    let f = Fakes::default();
    let (r, reqs) = host_repo(&f);
    stacked(&r);
    let dry = |names: &[&str]| LandArgs {
        dry_run: true,
        ..args(names)
    };
    let (_, doc) = land(&r, &f, &dry(&["feat/parent", "feat/child"]));
    let first = doc["plan"]["items"][0]["host"].clone();
    assert_eq!(first["step"]["action"], "push");
    assert_eq!(first["step"]["open"], true);
    assert_eq!(
        remote_tip(&r, "feat/parent"),
        "",
        "a dry run pushes nothing"
    );
    land(&r, &f, &args(&["feat/parent", "feat/child"]));
    let old = remote_tip(&r, "feat/child");
    squash_merge(&r, &reqs, "feat/parent");
    reqs.borrow_mut().get_mut("feat/child").unwrap()["review"] = "approved".into();
    let (mut out, cap) = text();
    let bare = LandArgs {
        dry_run: true,
        ..LandArgs::default()
    };
    run(&r.env(&f), &bare, &mut out).unwrap();
    let plan = cap.stdout();
    for want in [
        "its request merged: record it as landed",
        &format!("force-push over origin/feat/child at {}", &old[..10]),
        "rewrites an approved request",
        "retarget its request to main",
    ] {
        assert!(plan.contains(want), "no {want:?} in:\n{plan}");
    }
    assert_eq!(remote_tip(&r, "feat/child"), old);
}
