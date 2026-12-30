//! `git paw land` in host mode through the binary, over two days, against a
//! bare remote and a fake host CLI that keeps requests in files. The rules
//! are tested in-process in `src/app/land/tests.rs`.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use common::Repo;

const FAKE_HOST: &str = r#"#!/bin/sh
dir="$(dirname "$0")/requests"
mkdir -p "$dir"
cmd=$1; b=$2; f="$dir/$(echo "$b" | tr / _).json"
case $cmd in
  state) if [ -f "$f" ]; then cat "$f"; else echo '[]'; fi ;;
  request)
    n=$(ls "$dir" | wc -l | tr -d ' '); n=$((n+1))
    head=$(git rev-parse "refs/remotes/origin/$b")
    printf '[{"state":"open","id":"%s","head":"%s","target":"%s","url":"https://host/%s"}]\n' "$n" "$head" "$3" "$n" > "$f"
    echo "https://host/$n" ;;
  retarget) sed "s/\"target\":\"[^\"]*\"/\"target\":\"$3\"/" "$f" > "$f.tmp" && mv "$f.tmp" "$f" ;;
esac
"#;

struct Host {
    r: Repo,
    script: PathBuf,
}

impl Host {
    fn new() -> Self {
        let r = Repo::new();
        let remote = r.tmp.path().join("remote.git");
        r.git(&[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            remote.to_str().unwrap(),
        ]);
        r.git(&["remote", "add", "origin", remote.to_str().unwrap()]);
        let script = r.tmp.path().join("fakehost");
        std::fs::write(&script, FAKE_HOST).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let s = script.display();
        r.config(&format!(
            r#"version = 3
[branches.feature]
name = "feat/{{name}}"
[verify]
gate = ["test"]
[verify.checks]
test = ["sh", "-c", "test ! -f broken"]
[land]
mode = "host"
request = ["{s}", "request", "{{branch}}", "{{target}}"]
state = ["{s}", "state", "{{branch}}"]
retarget = ["{s}", "retarget", "{{branch}}", "{{target}}"]
"#
        ));
        r.git(&["push", "-q", "origin", "main"]);
        r.git(&["remote", "set-head", "origin", "main"]);
        Host { r, script }
    }

    fn request(&self, branch: &str) -> serde_json::Value {
        let f = self
            .script
            .parent()
            .unwrap()
            .join("requests")
            .join(format!("{}.json", branch.replace('/', "_")));
        serde_json::from_str(&std::fs::read_to_string(f).unwrap()).unwrap()
    }

    fn set_request(&self, branch: &str, v: &serde_json::Value) {
        let f = self
            .script
            .parent()
            .unwrap()
            .join("requests")
            .join(format!("{}.json", branch.replace('/', "_")));
        std::fs::write(f, v.to_string()).unwrap();
    }
}

#[test]
fn lands_a_stack_over_two_days_through_a_squash_merge() {
    let h = Host::new();
    let r = &h.r;
    r.branch("feat/a", "a.txt", "a\n");
    r.git(&["checkout", "-q", "-b", "feat/b", "feat/a"]);
    r.write("b.txt", "b\n");
    r.commit_all("feat/b");
    r.git(&["checkout", "-q", "main"]);

    // Day one: push both, open a request each; the child's targets its parent.
    let doc = r
        .paw(&["land", "feat/a", "feat/b", "--json"])
        .expect(0)
        .json();
    let results: Vec<&str> = doc["outcomes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["result"].as_str().unwrap())
        .collect();
    assert_eq!(results, ["requested", "requested"], "{doc}");
    assert_eq!(h.request("feat/a")[0]["target"], "main");
    assert_eq!(h.request("feat/b")[0]["target"], "feat/a");
    assert_eq!(r.tip("refs/remotes/origin/feat/b"), r.tip("feat/b"));
    assert_eq!(
        r.git(&["rev-parse", "--abbrev-ref", "feat/a@{upstream}"]),
        "origin/feat/a"
    );
    let a_tip = r.tip("feat/a");

    // Running again changes nothing and opens no second request.
    let doc = r.paw(&["land", "--all", "--json"]).expect(0).json();
    let results: Vec<&str> = doc["outcomes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["result"].as_str().unwrap())
        .collect();
    assert_eq!(results, ["up_to_date", "waiting"], "{doc}");

    // Someone squash-merges A on the host.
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
    let mut a = h.request("feat/a");
    a[0]["state"] = "merged".into();
    h.set_request("feat/a", &a);

    // Day two: A is landed by its request; B is restacked onto main without
    // A's commit, force-pushed with a lease and retargeted.
    let doc = r.paw(&["land", "--all", "--json"]).expect(0).json();
    let results: Vec<&str> = doc["outcomes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["result"].as_str().unwrap())
        .collect();
    assert_eq!(results, ["landed", "pushed"], "{doc}");
    let only_b = r.git(&[
        "log",
        "--format=%s",
        "refs/remotes/origin/main..refs/remotes/origin/feat/b",
    ]);
    assert_eq!(only_b, "feat/b");
    assert!(
        !r.git(&["branch", "-r", "--contains", &a_tip])
            .contains("origin/feat/b")
    );
    assert_eq!(h.request("feat/b")[0]["target"], "main");
    assert!(
        doc["outcomes"][1]["next"][0]
            .as_str()
            .unwrap()
            .contains("--force-with-lease=feat/b:"),
        "{doc}"
    );

    // Clean deletes A's remote copy, which git-paw pushed, and keeps the
    // branch, which git-paw didn't create.
    let run = r.paw(&["clean", "feat/a", "--json"]).expect(0);
    let c = &run.json()["cleaned"][0];
    assert_eq!(c["deleted_remote"], true, "{}", run.out());
    assert_eq!(c["deleted_branch"], false);
    let remote_heads = r.git(&["ls-remote", "--heads", "origin"]);
    assert!(
        !remote_heads.contains("refs/heads/feat/a"),
        "{remote_heads}"
    );
}
