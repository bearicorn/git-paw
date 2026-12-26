//! `git paw land` in local mode through the binary: the wiring, real check
//! processes, real activity lookups and real signals. The landing rules are
//! tested in-process in `src/app/land/tests.rs`.

mod common;

use common::{GATED, Repo};

fn ticked(r: &Repo, branch: &str, from: &str, to: &str) {
    r.git(&["checkout", "-q", "-b", branch, "main"]);
    let text = std::fs::read_to_string(r.dir.join("tasks.md"))
        .unwrap()
        .replace(from, to);
    r.write("tasks.md", &text);
    r.write(&format!("{}.txt", branch.replace('/', "-")), "work\n");
    r.commit_all(branch);
    r.git(&["checkout", "-q", "main"]);
}

#[test]
fn lands_in_order_and_keeps_every_tick() {
    let r = Repo::new();
    r.config(GATED);
    r.write("tasks.md", "- [ ] one\n- [ ] two\n");
    r.commit_all("tasks");
    ticked(&r, "feat/one", "- [ ] one", "- [x] one");
    ticked(&r, "feat/two", "- [ ] two", "- [x] two");
    r.write("base.txt", "moved\n");
    r.commit_all("base moves");
    let run = r.paw(&["land", "feat/one", "feat/two", "--json"]).expect(0);
    let doc = run.json();
    assert_eq!(doc["schema_version"], 1);
    let results: Vec<&str> = doc["outcomes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["result"].as_str().unwrap())
        .collect();
    assert_eq!(results, ["landed", "landed"]);
    assert_eq!(
        std::fs::read_to_string(r.dir.join("tasks.md")).unwrap(),
        "- [x] one\n- [x] two\n"
    );
    assert_eq!(r.tip("main"), r.tip("feat/two"));
    assert!(r.git(&["log", "--format=%s", "main"]).contains("feat/one"));
    let landed = std::fs::read_to_string(r.state().join("landed.json")).unwrap();
    assert!(landed.contains("\"feat/one\"") && landed.contains("\"fast-forward\""));
}

#[test]
fn a_failed_gate_holds_the_branch_on_its_old_tip_and_keeps_the_rebased_commit() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/bad", "broken", "x\n");
    r.write("base.txt", "moved\n");
    r.commit_all("base moves");
    let before = r.tip("feat/bad");
    let main_before = r.tip("main");
    let run = r.paw(&["land", "feat/bad", "--json"]).expect(3);
    let o = &run.json()["outcomes"][0];
    assert_eq!(o["result"], "held");
    assert_eq!(o["checks"][0][0], "test");
    assert!(
        std::path::Path::new(o["checks"][0][1].as_str().unwrap()).exists(),
        "the check's output is saved"
    );
    assert_eq!(
        r.tip("feat/bad"),
        before,
        "the branch is back on its old tip"
    );
    assert_eq!(r.tip("main"), main_before);
    let held = r.tip("refs/paw/held/feat/bad");
    assert_ne!(held, before);
    assert_eq!(
        r.git(&["rev-parse", &format!("{held}^")]),
        main_before,
        "the held ref is the rebased commit"
    );
    let status = r.paw(&["status"]).expect(0).out();
    assert!(status.contains("HELD feat/bad"), "{status}");
    // Unchanged since the hold, a bare land leaves it out.
    let plan = r.paw(&["land", "--dry-run", "--json"]).expect(0).json();
    assert_eq!(plan["plan"]["items"].as_array().unwrap().len(), 0);
    assert!(
        plan["plan"]["left_out"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("held")
    );
}

#[test]
fn a_dry_run_needs_no_config_and_takes_every_branch_ahead() {
    let r = Repo::new();
    r.branch("one", "1.txt", "1\n");
    r.branch("two", "2.txt", "2\n");
    let doc = r.paw(&["land", "--dry-run", "--json"]).expect(0).json();
    assert_eq!(doc["schema_version"], 1);
    assert_eq!(doc["dry_run"], true);
    let names: Vec<&str> = doc["plan"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["branch"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["one", "two"]);
    assert!(
        doc["plan"]["items"][0]["why"]
            .as_str()
            .unwrap()
            .contains("no branch type")
    );
    assert_eq!(r.tip("main"), r.git(&["rev-parse", "HEAD"]));
}

#[test]
fn a_worktree_in_use_is_skipped_and_a_bare_land_of_only_those_attempts_nothing() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "x.txt", "x\n");
    let path = r
        .paw(&["provision", "feat/x"])
        .expect(0)
        .out()
        .lines()
        .last()
        .unwrap()
        .to_string();
    let mut sleeper = std::process::Command::new("sleep")
        .arg("30")
        .current_dir(&path)
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let run = r.paw(&["land", "--all", "--json"]);
    let _ = sleeper.kill();
    let _ = sleeper.wait();
    let run = run.expect(2);
    assert_eq!(run.json()["outcomes"][0]["result"], "skipped");
}

#[test]
fn a_real_land_refuses_an_uncommitted_config_and_a_dry_run_goes_on() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "x.txt", "x\n");
    r.write(".git-paw/config.toml", &format!("{GATED}\n# edited\n"));
    let run = r.paw(&["land", "feat/x"]).expect(2);
    assert!(run.err().contains("undo the edit"), "{}", run.err());
    let run = r.paw(&["land", "feat/x", "--dry-run"]).expect(0);
    assert!(run.err().contains("not committed"), "{}", run.err());
}

#[test]
fn a_signal_puts_back_what_land_rebased() {
    let r = Repo::new();
    r.config(
        "version = 3\n[branches.feature]\nname = \"feat/{name}\"\n[verify]\ngate = [\"slow\"]\n[verify.checks]\nslow = [\"sh\", \"-c\", \"kill -INT $PPID; sleep 5\"]\n",
    );
    r.branch("feat/x", "x.txt", "x\n");
    r.write("base.txt", "moved\n");
    r.commit_all("base moves");
    let before = r.tip("feat/x");
    let main_before = r.tip("main");
    r.paw(&["land", "feat/x"]).expect(130);
    assert_eq!(r.tip("feat/x"), before);
    assert_eq!(r.tip("main"), main_before);
    let journals = std::fs::read_dir(r.state().join("land")).map_or(0, std::iter::Iterator::count);
    assert_eq!(journals, 0, "the journal is cleared");
}

#[test]
fn a_signal_during_the_rebase_ends_the_run_and_holds_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "x.txt", "x\n");
    r.write("base.txt", "moved\n");
    r.commit_all("base moves");
    // The hook's parent is git, and git's is git-paw.
    let hook = r.dir.join(".git/hooks/pre-rebase");
    r.write(
        ".git/hooks/pre-rebase",
        "#!/bin/sh\nkill -INT $(ps -o ppid= -p $PPID)\nsleep 0.3\nexit 1\n",
    );
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let before = r.tip("feat/x");
    r.paw(&["land", "feat/x"]).expect(130);
    assert_eq!(r.tip("feat/x"), before);
    let board = r.paw(&["status"]).expect(0);
    assert!(!board.out().contains("HELD"), "{}", board.out());
}

#[test]
fn git_paws_own_folder_does_not_count_as_someone_at_work() {
    let r = Repo::new();
    r.config(GATED);
    r.branch("feat/x", "x.txt", "x\n");
    r.paw(&["land", "feat/x", "--dry-run"]).expect(0);
    r.git(&["checkout", "-q", "feat/x"]);
    let run = r.paw(&["land", "--all", "--json"]);
    assert!(!run.out().contains("working in it"), "{}", run.out());
}

#[test]
fn a_check_does_not_get_the_git_folder_this_run_was_given() {
    let r = Repo::new();
    r.config("version = 3\n[branches.feature]\nname = \"feat/{name}\"\n[verify]\ngate = [\"t\"]\n[verify.checks]\nt = [\"sh\", \"-c\", \"test -z \\\"$GIT_DIR\\\"\"]\n");
    r.branch("feat/x", "x.txt", "x\n");
    let own = r.dir.join(".git");
    r.paw_with(("GIT_DIR", own.to_str().unwrap()), &["verify", "feat/x"])
        .expect(0);
}

/// A `PATH` whose `git` does `how` once `when`, a shell test, holds for a call.
fn git_that(r: &Repo, when: &str, how: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let bin = r.tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let text =
        format!("#!/bin/sh\nPATH=\"${{PATH#*:}}\"\nif {when}; then {how}; fi\nexec git \"$@\"\n");
    std::fs::write(bin.join("git"), text).unwrap();
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(bin.join("git"), mode).unwrap();
    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap())
}

/// Once the gate has run, reading the branches' logs is interrupted or fails.
#[test]
fn a_stop_between_the_gate_and_the_landing_lands_nothing() {
    for (how, code) in [("kill -INT $PPID", 130), ("exit 1", 1)] {
        let r = Repo::new();
        let flag = r.tmp.path().join("gated");
        r.config(&GATED.replace("test ! -f broken", &format!("touch '{}'", flag.display())));
        r.branch("feat/a", "a.txt", "a\n");
        r.git(&["branch", "feat/b", "feat/a"]);
        r.git(&["checkout", "-q", "feat/a"]);
        r.git(&["commit", "-q", "--amend", "-m", "again"]);
        r.git(&["checkout", "-q", "main"]);
        let logs = "case \" $* \" in *' --branches '*) true ;; *) false ;; esac";
        let path = git_that(&r, &format!("[ -f '{}' ] && {logs}", flag.display()), how);
        let main = r.tip("main");
        r.paw_with(("PATH", &path), &["land", "feat/a"])
            .expect(code);
        assert!(flag.exists(), "{how}: the gate ran");
        assert_eq!(r.tip("main"), main, "{how}");
        r.paw(&["land", "feat/a"]).expect(0);
        let landed = std::fs::read_to_string(r.state().join("landed.json")).unwrap();
        assert!(landed.contains(&r.tip("feat/b")), "{how}: {landed}");
    }
}

/// `main` has moved, and git-paw looks at the next branch.
#[test]
fn a_stop_between_two_branches_still_tells_what_landed() {
    for (how, code) in [("kill -INT $PPID; sleep 1; exit 1", 130), ("exit 1", 1)] {
        let r = Repo::new();
        r.config(GATED);
        r.branch("feat/a", "a.txt", "a\n");
        r.branch("feat/b", "b.txt", "b\n");
        let main = r.tip("main");
        let when =
            format!("[ \"$1\" = for-each-ref ] && [ \"$(git rev-parse main)\" != '{main}' ]");
        let path = git_that(&r, &when, how);
        let args = ["land", "feat/a", "feat/b", "--json"];
        let run = r.paw_with(("PATH", &path), &args).expect(code);
        let doc = run.json();
        assert_eq!(doc["outcomes"][0]["result"], "landed", "{how}: {doc}");
        assert!(r.git(&["ls-tree", "--name-only", "main"]).contains("a.txt"));
        r.paw(&["land", "feat/b"]).expect(0);
    }
}
