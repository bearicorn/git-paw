# Host presets

In host mode, `git paw land` pushes each branch and follows its request until it merges: a pull
request on GitHub, a merge request on GitLab. git-paw talks to the host through four commands in
`[land]`:

| Command | Placeholders | Does |
|---|---|---|
| `request` | `{branch}`, `{target}` | Opens a request for `{branch}` into `{target}` |
| `state` | `{branch}`, `{target}` | Prints `{branch}`'s requests as a JSON array |
| `retarget` | `{branch}`, `{target}` | Changes the target of `{branch}`'s request to `{target}` |
| `login` | none | Checks the host login without changing anything |

git-paw has no code for any host. A preset is these four commands, written for the host's own
CLI, `gh` or `glab`. You can use a preset, override one of its commands, or write all four for
another host.

All four run in the main checkout, as argument lists with no shell. See
[Commands in the config](../configuration/README.md#commands-in-the-config) for how they are
written.

They come from the repository's committed config, or your own files. In host mode
`git paw land --dry-run`, `status`, `git paw` alone, `clean`, `provision --remove` and `doctor` run
`state` or `login` too, so read the config of a repository you don't trust before you run any of them
there.

## Choosing a preset

```toml
[land]
mode = "host"
host = "github"   # or "gitlab"
```

The preset fills in each of the four commands you leave unset. A command you set yourself, in
any layer, wins. `git paw config check` shows which ones came from the preset:

```text
  land.host <- repository
  land.login <- preset github
  land.mode <- repository
  land.request <- preset github
  land.retarget <- preset github
  land.state <- preset github
```

Install the host's CLI and log in with it first. `git paw doctor` checks that its program is on
`PATH` and runs `login`.

## What `host = "github"` fills in

```toml
{{#include ../../../presets/hosts/github.toml}}
```

- `request` runs `gh pr create --fill`, which takes the title and body from the branch's commits.
- `state` lists the branch's pull requests in every state, and turns each into git-paw's form with
  `gh`'s own `--jq` filter.
- `retarget` runs `gh pr edit --base`.
- `login` runs `gh auth status`.

How `state` maps GitHub's fields:

| git-paw field | From GitHub |
|---|---|
| `state` | `state`, lower-cased: `open`, `merged`, anything else `closed` |
| `id` | `number` |
| `url` | `url` |
| `head` | `headRefOid` |
| `target` | `baseRefName` |
| `author` | `author.login` |
| `fork` | `isCrossRepository` |
| `review` | `reviewDecision`: `APPROVED` is `approved`, `CHANGES_REQUESTED` is `changes`, anything else `null` |
| `conflicting` | `mergeable` is `CONFLICTING` |
| `checks` | `statusCheckRollup`: `failing` when any check failed, errored, was cancelled, timed out or needs action; else `pending` when any hasn't finished; else `passing`; `null` with no checks |
| `failing` | The names of the checks that failed, errored, were cancelled or timed out |

## What `host = "gitlab"` fills in

```toml
{{#include ../../../presets/hosts/gitlab.toml}}
```

- `request` runs `glab mr create --fill --yes`.
- `state` lists the branch's merge requests in every state, through `glab`'s own `--jq` filter.
- `retarget` runs `glab mr update --target-branch`.
- `login` runs `glab auth status`.

How `state` maps GitLab's fields:

| git-paw field | From GitLab |
|---|---|
| `state` | `state`: `opened` and `locked` are `open`, `merged` is `merged`, anything else `closed` |
| `id` | `iid` |
| `url` | `web_url` |
| `head` | `sha` |
| `target` | `target_branch` |
| `author` | `author.username` |
| `fork` | `true` when `source_project_id` and `target_project_id` differ |
| `conflicting` | `has_conflicts` |
| `checks` | `head_pipeline.status`: `success` is `passing`, `failed` and `canceled` are `failing`, anything else `pending`; `null` with no pipeline |

GitLab's list output has no review decision and no names of failed jobs, so the preset prints no
`review` and no `failing`. `status` shows a failing pipeline without naming the jobs, and an
approved merge request isn't marked.

## Overriding one command

Set the one command you want different, and keep `host` for the rest. For draft pull requests:

```toml
[land]
mode    = "host"
host    = "github"
request = ["gh", "pr", "create", "--fill", "--draft", "--head", "{branch}", "--base", "{target}"]
```

## What `state` prints

`state`'s output is the contract between git-paw and a host. Every preset, and every command you
write, prints the same form.

It prints a JSON array on stdout, one object per request whose source branch is `{branch}`, in
every state: open, merged and closed. It prints `[]` when there is none.

```json
[
  {
    "state": "open",
    "id": "412",
    "head": "9f2c1e7a0b3d4c5e6f708192a3b4c5d6e7f80912",
    "target": "main",
    "checks": "failing",
    "failing": ["test"],
    "conflicting": false,
    "review": "approved",
    "author": "octo",
    "fork": false,
    "url": "https://github.com/acme/app/pull/412"
  }
]
```

Only `state` is required. Every other field may be left out or `null`, and fields git-paw doesn't
know are ignored.

| Field | Type | Values | What git-paw does with it |
|---|---|---|---|
| `state` | string | `open`, `merged`, `closed` | `merged` marks the branch landed and restacks what was stacked on it; `closed` holds the branch; `open` is followed |
| `id` | string or number | the host's id | Recorded the first time, then used to find the same request again |
| `head` | string | a commit id | Matched against the commits git-paw pushed, and used to adopt a request you opened by hand |
| `target` | string | a branch | Compared with where the branch lands now; when they differ, `retarget` runs, unless it is a branch this one is built on: git-paw then takes that as its parent |
| `checks` | string | `pending`, `failing`, `passing` | Shown by `status` and `land`; `failing` makes the next step "fix the failing checks" |
| `failing` | list of strings | check names | Named with a `failing` result |
| `conflicting` | boolean | | `true` makes the next `land` rebase the branch again and push it |
| `review` | string | `approved`, `changes` | `changes` makes the next step "address the review"; a force-push over an `approved` request is noted as such |
| `author` | string | a login | A bare `land` leaves out a branch whose request someone else opened, once git-paw has opened a request itself and so knows its own login |
| `fork` | boolean | | `true`: the request comes from a fork, whose branch only shares the name. git-paw ignores it, unless it is the one git-paw recorded, or your own login opened it from a commit git-paw pushed |
| `url` | string | a link | Printed as the request's link |

Without `target`, git-paw can't tell that a request targets the wrong branch, and never runs
`retarget`. `git paw doctor` names what is lost when `state` prints no `id`, `head`, `review`, `author`,
`fork` or `target`.

### When `state` goes wrong

| `state` | `git paw land` |
|---|---|
| Prints nothing | Reads it as no requests |
| Prints one object, not an array | Reads it as an array of one |
| Exits with an error | Holds the branch: `` `[land] state` failed: `` and its stderr, or its stdout when stderr is empty, or that the command said nothing |
| Takes longer than two minutes | Holds the branch: `` `[land] state` failed: no answer in 120 s `` |
| Prints something that isn't JSON, or JSON that is neither an array nor an object | Holds the branch, saying so |
| Prints a request with no `state`, or a value other than the three | Holds the branch: the request "is not in the documented form" |

`git paw status` shows the same problem on the branch's line, `its request is unclear: …`, and
as `request_error` in `--json`. `clean` keeps everything of a branch whose request it can't read
and exits 3, unless git-paw recorded it as landed or its commits are in the target. One that landed
on another branch than the default one also stays when the remote can't be asked whether it still
has that branch.

### Where `state` runs

- `git paw land`, in host mode, for each branch it takes, and with `--dry-run` too: the plan says
  what each request needs.
- `git paw status` and `git paw` alone, to show each branch's request and next step.
- `git paw clean`, to tell that a branch landed when its request was squash-merged, so its tip
  isn't in the target.
- `git paw provision --remove`, to tell whether the branch landed.

## How git-paw picks the branch's request

A branch name can have several requests: an old merged one, one you opened by hand, one git-paw
opened. git-paw first drops the ones that can't be this branch's new work:

- a request it already recorded as merged (for a host that prints no `id`, any merged request, once
  git-paw has recorded the branch as landed);
- a request from a fork, as [above](#what-state-prints).

It then picks the one it follows in this order:

1. **The request it recorded**, by its id, or by its link when there is no id yet. If it is
   listed, that is the one, even when merged. Only when it was closed does git-paw follow another:
   an open or merged one from the same commit, or one git-paw pushed, that goes into the same branch
   or the one it lands on now.
   If it isn't listed, the branch is held, naming the id: check the request on the host, or stop
   following the branch with `git paw clean <branch>`.
2. **A request whose `head` is a commit git-paw pushed for this branch.** Open ones come first,
   and among them the one whose head git-paw pushed last.
3. **An open request whose `head` is in the local branch's history,
   or is its remote copy's tip when the local branch is only behind it.** This is one you opened after
   pushing the branch yourself. git-paw adopts it and records its id. If several match, the
   branch is held and they are listed.
4. **For a host that prints no `id` and no `head`:** the only open request, or else the only
   request.
5. **Otherwise:** if open requests are left, the branch is held and they are listed; close the
   extra ones on the host, or take in the remote copy's commits first if one is this branch's, then
   land again. If none is open, git-paw picks none, and `request`
   opens a new one.

So once `git paw clean` has dropped an old branch's record, a merged request left on the host
under a reused branch name isn't taken for new work: its head isn't a commit git-paw pushed this
time, and it isn't open, so git-paw opens a new one.

After `request` opens a request, git-paw runs `state` again to record it. If `state` doesn't list
it yet, git-paw takes the link from the last line of `request`'s output that starts with `http`.

## Writing commands for another host

Set all four commands and leave `host` unset. A small script in the repository is often easiest:
a relative program path with a `/` is resolved from the main checkout.

```toml
[land]
mode     = "host"
request  = ["./scripts/host", "open", "{branch}", "{target}"]
state    = ["./scripts/host", "state", "{branch}"]
retarget = ["./scripts/host", "retarget", "{branch}", "{target}"]
login    = ["./scripts/host", "whoami"]
```

What each command must do:

| Command | Must |
|---|---|
| `request` | Open a request from `{branch}` into `{target}` and exit 0. Printing the request's link on a line that starts with `http` helps when `state` is slow to list it |
| `state` | Print the JSON above on stdout and exit 0. List merged and closed requests too, or git-paw never sees a branch merge |
| `retarget` | Change the target of `{branch}`'s open request to `{target}` and exit 0 |
| `login` | Exit 0 when you are logged in, and change nothing |

A sketch of `scripts/host`, where `your-host-cli` stands for your host's own CLI or API client:

```sh
#!/bin/sh
# git-paw's host commands for a host with no preset.
set -eu
cmd=$1; shift
case "$cmd" in
  open)     your-host-cli request create --source "$1" --target "$2" ;;
  # state must print git-paw's form: convert the host's JSON if it differs.
  state)    your-host-cli request list --source "$1" --all --json ;;
  retarget) your-host-cli request edit --source "$1" --target "$2" ;;
  whoami)   your-host-cli auth status ;;
  *)        echo "unknown command: $cmd" >&2; exit 2 ;;
esac
```

Branch names reach the script as arguments, never as shell code. If you write a command inline
with `sh -c`, pass placeholders the same way:

```toml
state = ["sh", "-c", "./scripts/host state \"$1\"", "sh", "{branch}"]
```

To test `state`, run it by hand for a branch with a request, and check that the output is an
array of objects with the fields above:

```sh
./scripts/host state feat/login
```

Then run `git paw doctor`: it checks each program is found and runs `login`.

## What runs before a push: `checks`

`[land] checks` sets what host mode runs on the rebased commit before it pushes.

| Value | Runs |
|---|---|
| `"gate"` (default) | The branch type's `gate`, else `[verify] gate` |
| `"quick"` | The `[verify] quick` checks |
| `"none"` | Nothing: the request's CI is the gate of record |

With `"quick"` or `"none"`, the request's CI should run on the commit that lands: turn on your host's
rule that a branch must be up to date with its target before it merges.

Local mode ignores `checks` and always runs the gate.

With `"gate"` and no gate configured, a branch that needed a rebase is put back and held:

```text
no gate configured, so a rebased commit can't be pushed: set `[verify] gate` (`gate = []` for none), or `[land] checks = "none"` when the request's CI is the gate
```

`git paw land --dry-run` shows the choice in each branch's line of the plan: `gate: lint, test`,
`quick checks: lint`, or `no checks (the request's CI is the gate)`.

## Deleting pushed branches: `delete_remote`

`[land] delete_remote` (default `true`) lets `git paw clean` delete a landed branch's copy on the
remote, in host mode. It deletes it only when the remote copy is still at a commit git-paw
pushed, through a push with a lease on that commit, so commits someone else pushed are never
lost.

Set it to `false` when the host deletes merged branches itself, or your team keeps them.

What becomes of a request when the branch it targets is deleted depends on the host:

- **GitHub** [moves it](https://github.blog/changelog/2020-05-19-pull-request-retargeting/) to the
  merged request's own target when that branch was merged and then deleted. Its docs don't say what
  happens to one whose target was deleted without a merge.
- **GitLab** [moves up to four](https://docs.gitlab.com/user/project/merge_requests/#update-merge-requests-when-target-branch-merges)
  when the branch is deleted as part of the merge. One deleted after the merge moves none, and its docs
  don't say what becomes of them.

So before you delete a landed parent by hand, run `git paw land`: it moves the requests stacked on it
to their new target. `git paw clean` keeps the parent's remote copy until that is done.

```toml
[land]
delete_remote = false
```

## Checking the login: `login`

`git paw doctor` runs `login` in host mode, for at most 30 seconds. It passes when the command exits
0, and warns when it doesn't:

```text
warning  host login: `gh auth status` failed: log in to the host CLI
```

`login` takes no placeholders and must change nothing. With no `login` set, `doctor` skips the
check. `doctor` also warns when host mode has no `request`, `state` or `retarget`, and reports an
error when a command's program isn't on `PATH`.

See the [landing guide](landing.md) for host mode from start to finish, the
[configuration reference](../configuration/README.md#land) for every `[land]` key, and the
[CLI reference](../cli-reference.md) for `land`, `status`, `clean` and `doctor`.
