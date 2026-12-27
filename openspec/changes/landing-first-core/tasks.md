## 1. Clear the ground

- [x] 1.1 Remove v0.23.0's `src/`, `tests/`, `assets/` and its tmux test wrapper; keep the
      carried-over modules readable from `main` (`git show main:src/git.rs`) as reference only.
- [x] 1.2 `Cargo.toml`: dependencies clap (derive), clap_complete, serde, serde_json, toml,
      signal-hook, libc; dev-dependency tempfile (integration tests run the binary through
      `std::process::Command`, so assert_cmd and predicates are not needed). Keep the
      clippy pedantic lints and the `dist` profile; drop `tmux` from keywords.
- [x] 1.3 Remove every capability spec under `openspec/specs/` (they describe v0.23.0) and point
      the docs' Specifications page at this change's specs.

## 2. Skeleton

- [x] 2.1 `error.rs`: `PawError` with an exit code per kind (1 error, 2 nothing
      attempted, 3 stopped short, 129/130/143 signals); `main.rs` maps it.
- [x] 2.2 `cli/`: clap tree for `land`, `verify`, `provision`, `status`, `clean`, `doctor`, `init`,
      `config check`, `help agents`, `completions`, bare `git paw`; hidden stubs for every removed
      v0.23.0 command and flag that print their replacement and exit 2.
- [x] 2.3 `output.rs`: text or `--json` (one versioned object, `null` not missing keys),
      `NO_COLOR` and terminal detection, escape and control sequences stripped from echoed text.
- [x] 2.4 `ports.rs` (`Git`, `Files`, `Procs`, `Store`, `Clock`, `Ask`) and `adapters/` (system git,
      the files put in worktrees, Unix processes with process groups and timeouts, JSON files with
      atomic writes and `flock`, the system clock with awake time, the terminal).
- [x] 2.5 Architecture test: `core/` uses no `std::process`, `std::fs` or `adapters`, and `app/`
      reaches the outside only through its ports.

## 3. Config version 3

- [x] 3.1 Types for `version`, `[branches.*]`, `[worktree]`, `[verify]`, `[land]`, `[guards]`;
      later-release sections (`[agents]`, `[roles]`, `[tasks]`, `[review]`, `[limits]`,
      `[notify]`, `[display]`, `[mcp]`) accepted and reported as read from that release.
- [x] 3.2 Three layers (user file honouring `XDG_CONFIG_HOME`, the base branch's
      `.git-paw/config.toml` via `git show`, the local file `~/.config/git-paw/repos/<repo>.toml`),
      merged field by field with provenance; base resolution (remote default, else `main`; local
      vs remote-tracking, whichever is ahead).
- [x] 3.3 Version handling: unknown version refused with the fix; version 2 or no version
      refused with the move steps, except a version 2 base with a version 3 local file (skipped
      with a once-a-day warning); an uncommitted working-tree file noted, and refused by a real
      `land`.
- [x] 3.4 Templates: placeholders expanded to argument lists; unknown placeholders and
      one-string commands reported; relative program paths with `/` resolved from the main
      checkout.
- [x] 3.5 Host presets `github` and `gitlab` as compiled-in TOML (request, state with `--jq`,
      retarget, login).
- [x] 3.6 `git paw config check [--strict] [--file] [--json]`.
- [x] 3.7 `git paw init [--local]`: the terminal question, the file written, `.gitignore` or
      `.git/info/exclude` for the worktree folder, the `AGENTS.md` line; version 2 moved to
      `config.v2.toml` with the carry-over list; a version 3 file refused.

## 4. State store

- [x] 4.1 `<repo>` = folder name + FNV-1a hash of the canonical path; folders 0700, files 0600,
      never through a symlink; `"version": 1` on every file, newer refused.
- [x] 4.2 Records: `repo.json`, `worktrees.json`, `branches/<id>.json`,
      `land/<target>.journal.json`, `verify/<commit>.json` and logs, `landed.json`,
      `usage.jsonl`, `notices.json`, `v023-sessions.json`; locks `state.lock` and
      `target-<id>.lock`.

## 5. Provisioning

- [x] 5.1 Core: location template (`{repo}`, `{id}`), id slugs, lowest free port slot, the
      `.env.local` managed block (hook `KEY=value` lines, copied keys commented out).
- [x] 5.2 `git paw provision [<branch or path>] [--name --type] [--remove <path> [--delete]]`:
      create or adopt, env copy, shared links, ports, `on_create`; path printed last; `--json`.
- [x] 5.3 `[guards] provisioned`: per-worktree hooks path refusing push and foreign-branch
      commits, then chaining the project's own hook.

## 6. Verification

- [x] 6.1 Core: which checks run, placeholders per branch (`{target}`, `{base}`, `{name}`), the
      cache key (commit, check, argv, setup argv), base-broken classification.
- [x] 6.2 Runner: setup and `setup_on`, timeouts in awake time, process-group kill, output saved
      per check, every gate check run even after a failure.
- [x] 6.3 `git paw verify [<branch>...] [--check] [--json]`: where `land` would run (clean
      worktree, refusal when dirty, scratch worktree otherwise).

## 7. Landing

- [x] 7.1 Core: branch set (named, bare, `--all`, no-config dry run), targets (`[branches.*]`,
      `--into`), stacking and parents, forecast from merge-tree results with tick-only overlaps,
      the order, the plan text and JSON.
- [x] 7.2 Tick merge: a conflict over checkbox ticks alone in a `[land] ticks` file keeps every
      tick.
- [x] 7.3 Local mode: journal, rebase where the branch is (clean worktree, scratch worktree),
      gate, fast-forward the target (refusing when a checked-out target has dirty files it would
      change), restore on conflict, failed gate and signal, `refs/paw/held/<branch>`, holds.
- [x] 7.4 Activity: process working directories (`/proc` on Linux, one `lsof` call on macOS),
      recent changes (index, `HEAD` log, changed files) not counting git-paw's own writes, index
      lock; skip, warn or exit codes as specified.
- [x] 7.5 Host mode: fetch, the `state` contract and request picking, push with upstream, push
      with lease, request opening, merged requests recorded (`landed.json`, `usage.jsonl`),
      retarget, restack with `--onto <recorded tip>`, approved rewrites marked, remote copies
      (`--rewrite-remote`, fast-forward first, refuse when behind).
- [x] 7.6 `git paw land [<branch>...] [--all] [--dry-run] [--into] [--force] [--rewrite-remote]
      [--json]` and its prompts; `--strategy` reserved for v0.25.x.

## 8. Status, clean, doctor, help

- [x] 8.1 `git paw status [<branch>] [--json]` and bare `git paw`.
- [x] 8.2 `git paw clean [<branch>...] [--all] [--force] [--json]`, including remote deletes in
      host mode.
- [x] 8.3 `git paw doctor [--fix] [--json]`: git version, config, commands found, host login,
      worktree folder ignored, moved clone, recorded worktrees vs git and disk, journals left by a
      killed `land`, usage counts per week and project, v0.23.0 leftovers and `--fix`.
- [x] 8.4 `git paw help agents` and `git paw completions <shell>`.

## 9. Docs and release

- [x] 9.1 README: what changed and why, who should stay on v0.23.0, how to move.
- [x] 9.2 Docs: first-hour page, config reference, CLI reference, landing guide, host presets,
      harness hook snippets, migration page; remove pages for removed features.
- [x] 9.3 CHANGELOG BREAKING entry; CI without tmux; `AGENTS.md` for contributors.

## 10. Done

- [x] 10.0 Gaps against the plan, found by reading the finished code (2026-12-23). Each with a test:
  - [x] a. A restore never resets a branch that gained commits or has uncommitted changes: it is
        left and reported with both tips; a killed `land`'s scratch worktrees are removed.
  - [x] b. `clean` and `status` count a branch as landed only while its tip is the one that landed;
        a merged request with newer local commits starts a new request.
  - [x] c. A remote copy with commits the local branch lacks is never overwritten, not even with
        `--rewrite-remote`; a branch with none of its own is fast-forwarded first; a merge of the
        target the host added is dropped when restacking.
  - [x] d. A bare `land` leaves out a branch stacked on a held one that it left out.
  - [x] e. Parallel `provision`s never share a port slot or lose a record.
  - [x] f. Untracked files hold a landing and refuse a `verify`: the gate would see them, the commit
        wouldn't.
  - [x] g. A named branch lands with a warning while a process works in its worktree; a bare
        host-mode `land` takes only branches git-paw pushed or follows.
  - [x] h. A failed host command or a refused push is tried again by the next bare `land`; only a
        failed gate or a conflict keeps a branch out.
  - [x] i. An error midway still reports and logs what already landed; Ctrl-C at a prompt stops.
  - [x] j. A check whose background child keeps its output open can't hang `land`.
  - [x] k. Host mode's plan lists each push, force-push and retarget, and marks approved requests.
  - [x] l. `doctor --fix` clears the rest of v0.23.0's leftovers, adopts its worktrees, keeps a gone
        worktree's record for `clean` to run `on_remove`, and leaves a running `land` alone.
  - [x] m. The usage log has one line per `land` that counts, and `doctor` prints them per week and
        project.
- [ ] 10.1 `just verify` passes; production lines under 12k: now 16,518, over by the fixes under 10.2 ah to
      gx and by 11, against v0.23.0's 87,025. Trim it or raise the limit before the release.
      Both are counted the same way: the lines in `src/` that aren't blank, comments included, without
      `#[cfg(test)]` modules, `tests.rs`, `tests/` folders and `testing.rs`.
- [x] 10.2 Fork reviews and `definition-of-done`; fixes applied. From the first round, each with a test
      unless it says otherwise:
  - [x] a. A bare `land` leaves out branches and requests that aren't ours, and a fork's request never
        counts as the branch's own.
  - [x] b. A missing target leaves out that branch only, with the command that makes it; `--into` moves
        only what would land on the default branch.
  - [x] c. The plan names each branch's tip and a change to git-paw's own config.
  - [x] d. A merge commit with changes of its own, files the checks leave, and a rebase git refuses hold
        the branch with the reason; a rebase stopped halfway is left alone by every command.
  - [x] e. A killed `land` is undone also when the worktree was deleted since.
  - [x] f. A `land` refused after it landed or tried a branch exits 1, and still says what it did.
  - [x] g. A failed push that arrived counts as pushed; host commands have a time limit, and say what
        failed.
  - [x] h. `clean` and `status` agree on what landed; `clean` keeps a parent's record while a child
        needs it, and a remote copy with someone else's commits or a child's request; old check output
        goes.
  - [x] i. `provision` makes a deleted worktree again, never overwrites a copied file that was edited,
        and waits its turn when many run at once.
  - [x] j. A config file that can't be read stops the command; `init` moves v0.23.0's user-level files
        aside; each v0.23.0 key says what became of it.
  - [x] k. `status <branch>` shows a hold in full; `doctor` names a moved clone, a host `state` that
        prints too little and a failing login.
  - [x] l. git's own variables from a hook don't lead git-paw to another repository.
  - [x] m. Docs and specs in line with all of this.

      From the second round, each with a test:
  - [x] n. A push nobody saw arrive, or a merge whose head is unknown, never lets `clean` or `land` take
        unlanded commits for landed.
  - [x] o. A stack of any depth lands one branch at a time with a `clean` after each, also when a parent
        was removed by its harness, or merged and deleted by hand.
  - [x] p. `doctor --fix` and `init` change nothing behind a `.git-paw` that links out of the repository.
  - [x] q. `clean` keeps everything of a branch whose request can't be read, tries a refused remote
        delete again, and forgets a branch deleted by hand.
  - [x] r. Every git command that can wait on a remote, a hook or a signing key stops on a signal and
        after a limit; a signal between two checks starts no other.
  - [x] s. `land` with no config lands only named branches; a named branch left out makes the run exit 3;
        `stopped_by` says what ended one early.
  - [x] t. `status` takes its next step from the rule `land` uses, names a missing target, and compares
        only branches that share a file.
  - [x] u. A fork's request counts only when followed or opened by the person's own login, which is
        remembered; `doctor` names every field a host's `state` leaves out.
  - [x] v. A worktree made again keeps its port slot; one beside the repository is one record.

      From the third round, each with a test unless it is only wording:
  - [x] w. A request updated on the host, squash-merged and deleted there counts as landed, with no
        second request.
  - [x] x. A request sent to a branch with `--into` stays there; a retarget with no push is recorded.
  - [x] y. A host that prints no links doesn't hold every branch, and one that can't answer for a
        deleted parent holds the child instead of moving its request back.
  - [x] z. `clean` gives up a named parent that hasn't landed, never calls new work under an old name
        landed, goes on after a branch that fails, and always says what it did.
  - [x] aa. The plan names children that will be force-pushed, and the forecast sees a renamed folder.
  - [x] ab. A file name can't print a line of its own; `init` copies nothing in through a linked config.
  - [x] ac. `status` shows a merge it can't match to a commit as unclear, not as one to record.
  - [x] ad. A fix pushed after the host merged and deleted the branch is refused, not taken as landed.
  - [x] ae. A request whose recorded target was deleted goes where its type lands.
  - [x] af. The forecast asks git about a shared folder only when one side deleted files in it.
  - [x] ag. Fourteen gaps the test review found have a test, each seen to fail on broken code.

      From two fresh reviewers with real repositories, each with a test:
  - [x] ah. A commit that differs only in spacing, or was reverted on the target, is never left out.
  - [x] ai. `clean` and `provision --remove --delete` keep a commit on no branch, a worktree switched to
        another branch, and submodule commits on no remote.
  - [x] aj. Files git ignores are never written over; a branch built on two waits for both; names match
        exactly, and a tag of the same name hides nothing.
  - [x] ak. A landing someone undid hasn't landed; a target that is being rebased isn't moved; the
        default branch isn't rebased.
  - [x] al. One odd branch (no common history, a stopped `git am`, a stale held ref) is held, and the rest
        land.
  - [x] am. Worktrees of a bare repository share their records; a config git ignores isn't passed over;
        `init --local` leaves a committed file; `config check` reads the worktree it runs in.
  - [x] an. A landed branch that stays after `clean` is never landed again empty.

      From the fourth round, each with a test:
  - [x] ao. A rebase the person did, while a gate ran or after a kill, is never undone.
  - [x] ap. `clean` keeps edits, stashes and commits in any submodule, also ignored or dropped ones, and
        lets a shallow one go.
  - [x] aq. A child merged into a parent that had landed gets a new request; one landed in a
        later run than its parent leaves the parent's commits out.
  - [x] ar. A bare repository works from the worktree with its default branch, with no `.git` file.
  - [x] as. Two alike commits count as two; a branch a type starts from is never rebased.
  - [x] at. A branch landed on a release branch that is gone since is judged by the default branch.
  - [x] au. `provision --name` refuses a name the remote has, and a plain name says where it starts from.

      From the fifth round, each with a test:
  - [x] av. `clean` never deletes a branch others land on, such as `develop`, and features keep landing on
        it after a release.
  - [x] aw. Whether a child's work went on with its parent is looked up in what the parent merged, so
        `clean`, `status` and the plan agree, also before `land` recorded anything.
  - [x] ax. A base that only the remote has no longer puts the agent on the base itself.
  - [x] ay. A bare repository stored as `proj/.git` works too; its worktrees go beside the main one.
  - [x] az. A child's request that closed with its parent's branch gets a new one by name.
  - [x] ba. A rebase killed along with its git is put back; a target's outdated submodule names its way out.

      From the sixth round, each with a test:
  - [x] bb. One answer to whether merged work went on, also for a child named alone, one never retargeted,
        a parent that was closed or given up, and a grandchild; commits only the host had hold the branch.
  - [x] bc. A request someone replaced is followed; a branch landed on staging still lands on `main`.
  - [x] bd. `land develop` brings what was merged on the host since; `status` never says to delete it.
  - [x] be. Bare repositories side by side share neither records nor worktree folders.

      From the seventh round, each with a test:
  - [x] bf. A merge counts as landed only on a branch's own target; every branch it was ever stacked on
        is remembered, and has to have taken the work on. Random weeks on a stack of three found no loss.
  - [x] bg. One branch with very many files, or a merge at a commit never fetched, stops no command.
  - [x] bh. A worktree behind a link is recorded where git has it, so `clean` sees what it holds.
  - [x] bi. A hold goes once the host is put right; two branches merged into each other are named.
  - [x] bj. A clone that didn't push a stack leaves the child's request on its parent, and follows it.
  - [x] bk. A host's merge of the target that was pulled is neither dropped nor in the way of a release.
  - [x] bl. A child of an older commit of its parent lands without that commit; `land` no longer offers
        branches that landed, and `status` says when `--rewrite-remote` is needed.

      From the eighth round, each with a test:
  - [x] bm. A branch git-paw knows nothing of counts as a target only when it is there and the host lists
        no request of its own; else it is a parent, followed down as far as the stack goes.
  - [x] bn. A rebase leaves out all the target has, so what was undone there stays undone.
  - [x] bo. Advice given in a second clone works there; a branch landed on staging is still offered for main.
  - [x] bp. A parent that got commits since its child was made stays its parent, also in the middle of a
        stack; one already pushed is the child's target when only the child is named.
  - [x] bq. A child with another target than its parent leaves the parent's commits out in local mode.
  - [x] br. The advice to pull a branch checked out nowhere starts by switching to it.

      From the ninth round, each with a test:
  - [x] bs. A parent rebased with `git pull --rebase` counts as one too; reading git's log wording is the
        adapter's work.
  - [x] bt. A request sent past the parent with `--into` stays there when the child is landed by name again.
  - [x] bu. What `develop` has makes no two features a stack, and `develop` itself is nobody's parent.
  - [x] bv. A child goes into a parent that isn't named only when all else it is built on is under that
        parent, and never into its own child; a branch moved onto another parent by hand stays there.
  - [x] bw. Looking for parents asks git only about branches that share commits with the named ones.
  - [x] bx. A fix for `release` cut from `main` or `develop` says in the plan what it brings along.
  - [x] by. `status` says that a child waits for its held parent, and when a request still has to move;
        `clean` names the worktree of a branch renamed since.
  - [x] bz. A branch published by hand is still followed once git-paw pushed it.
  - [x] ca. A name used before isn't taken as merged while its remote copy is there; in host mode too, a
        child first landed after its parent leaves the parent's commits out.

      From the tenth round, each with a test:
  - [x] cb. A child stays on its parent though another branch, such as `release`, has the parent's first
        commits, and though `land` or the person rebased the parent; a held one holds it.
  - [x] cc. What a fix for `release` brings from `main` is told of when the local `main` is behind; a
        branch's own commits, landed there before, are not.
  - [x] cd. Someone else's merge in the target holds no new branch.
  - [x] ce. In host mode `clean` keeps a branch whose target is gone without its work reaching `main`.
  - [x] cf. The plan says when commits stay out because they landed before and were undone.
  - [x] cg. `status` finds held parents and requests to move the way `land` does, names what a branch is
        built on, and drops a hold once the target has the work.
  - [x] ch. A request found on the host stays where `--into` left it.
  - [x] ci. The number of landings on record no longer slows a landing down.

      From the eleventh round, each with a test:
  - [x] cj. The word "reset" in a commit's subject or a branch's name hides no parent.
  - [x] ck. A branch that landed and got commits since is a parent again.
  - [x] cl. A commit moved to a branch of its own makes no stack; squashing a fix in place still tells
        what it brings.
  - [x] cm. `clean` keeps work whose gone target landed only before it, takes work that reached the
        type's own target, and gives up a named branch whose target is gone.
  - [x] cn. The plan says commits stay out only when they do.
  - [x] co. `status` keeps a hold when the target is gone, and calls neither a backup nor a landed
        feature something a branch is built on.
  - [x] cp. A branch held on its way with `--into` goes there when landed again without it.
  - [x] cq. The parent is never a branch under another candidate, however far that one went on.
  - [x] cr. Host mode pushes no unreviewed commits to a branch others land on.
  - [x] cs. A parent that went on and was rebased gives its children no false conflict.
  - [x] ct. A clone that never landed the parent restacks over its merge, and one behind the remote copy
        catches up with its request.

      From the twelfth round, each with a test:
  - [x] cu. A branch that `--into` was used on still pushes to its own open request.
  - [x] cv. A second target gets all of a branch's commits, whatever landed elsewhere before.
  - [x] cw. A branch amended after its landing was reverted lands whole again.
  - [x] cx. A rebased parent stays one when its commit is amended, also to drop a file; so does one its
        host updated before it merged.
  - [x] cy. The target `--into` chose is fetched, named in the plan as the reason, kept for branches a
        stopped run never reached, and let go by another `--into`; `clean` waits for it.
  - [x] cz. A clone that never landed two merged parents restacks over both, and a child waits while the
        host can't tell of its parent.
  - [x] da. `clean` gives nothing up because the host couldn't be asked.
  - [x] db. `status` names the target `land` takes for a landed branch that went on.
  - [x] dc. A child new to a clone keeps its parent's request when the parent was rewritten meanwhile,
        and leaves out the commits as they were before it.
  - [x] dd. A new branch under a landed parent's name takes none of that one's children.
  - [x] de. A child the person rebased off its parent goes to its own target.
  - [x] df. A parent whose commits all landed with its child has landed.

      From the thirteenth round, each with a test:
  - [x] dg. A child rebased onto `main` with its parent's commits stays stacked, in local mode too.
  - [x] dh. A parent's commit that git deleted since stops neither `status` nor `land`.
  - [x] di. Work amended after a squash merge goes alone; so does what a branch got after it landed on two
        branches, and the plan names one whose commits it takes along.
  - [x] dj. A request opened by hand into a branch it isn't built on is moved. (Undone by dq.)
  - [x] dk. `clean` of a named branch goes by where it landed, not by where `--into` sent it, and that is
        settled once the request goes there.
  - [x] dl. A child of a parent that landed and went on is told to land.
  - [x] dm. A branch given up in local mode is landed by name only.
  - [x] dn. The plan tells of work that was reverted under its own id.
  - [x] do. A restacked branch pulled into another clone is pushed without a rewrite.
  - [x] dp. A child waits while what its parent merged into can't be fetched.

      From the fourteenth round, each with a test:
  - [x] dq. A request this clone didn't place stays where it goes, into a parent that was squashed since
        or a branch such as `release`, until `--into` moves it.
  - [x] dr. A child squashed together with its parent's commits stays stacked.
  - [x] ds. A child moved onto another branch, or with one put under it, goes into that one when named
        alone, or the plan names it; `status` says the same.
  - [x] dt. The plan tells of a reverted merge, and only the branch whose work was reverted.
  - [x] du. `log.showSignature` and `grep.patternType` in git's settings change nothing.
  - [x] dv. `status` says which branch was given up; the steps for a moved clone keep that too.
  - [x] dw. A target that moved during the gate says to land again, and a child another clone sent on says
        to pull.

      From the fifteenth round, each with a test:
  - [x] dx. A request into a branch released before stays there; one found to go into a branch that gets
        a request of its own later has that one as its parent.
  - [x] dy. What an amend took out of a parent doesn't land with its child.
  - [x] dz. The command for a conflict leaves out the commits that aren't the branch's own.
  - [x] ea. A child squashed with its parent's work and changes to it stays stacked; one moved down its
        stack, or onto its own target, is off the parent it left.
  - [x] eb. A branch another clone restacked is up to date once pulled, and a target rebased after a
        landing doesn't make the next one conflict.
  - [x] ec. The plan and `status` don't call landed work unlanded, and a branch built on reverted work is
        told of it.
  - [x] ed. `status` gives a deleted target no advice to push it, goes on when a branch is deleted
        meanwhile, and says when `given-up.json` can't be read.

      From the sixteenth round, each with a test:
  - [x] ee. A branch whose amended copy landed first lands with all of its commits.
  - [x] ef. The plan names the commit whose work an amend took out of a parent, which stays out of the
        child.
  - [x] eg. A landing is recorded whole, also of a branch whose very first commit was amended or one that
        is stopped just after.
  - [x] eh. A child squashed after it undid a part of its parent's change to a file stays stacked.
  - [x] ei. A branch `provision` made isn't told of work reverted since, and that check, like a child's
        search for its landed parent, stays quick and right after many landings.
  - [x] ej. A named branch tells of one under it whose local landing was undone.
  - [x] ek. Commits someone took out of a request's branch aren't pushed back without
        `--rewrite-remote`.
  - [x] el. A child leaves out a parent rebased by hand and again by its landing.
  - [x] em. A child of an amended parent is told when that was reverted, in local mode too.

      From the seventeenth round, each with a test:
  - [x] en. What an amend took out of a parent stays out of its child also when the amended commit was
        pulled, or its branch renamed, or `main` got the parent without its own landing.
  - [x] eo. A branch keeps its work when a copy of it was rebased, copied with its log or moved onto it
        before an amend.
  - [x] ep. `git paw clean` without names keeps a branch that landed only elsewhere, such as on `staging`,
        until its own target has it; `[land] keep_until_target` turns that off.
  - [x] eq. After `staging`, the plan and `status` name the command that lands a branch on its own target.
  - [x] er. Commits taken out of a request's branch stay out after a rebase or an amend, too.
  - [x] es. A child `provision` made is told when its parent's landed work was reverted.
  - [x] et. The plan names an earlier version that stays out, without blaming a branch, and not one the
        parent's remote copy still has.
  - [x] eu. A landing doesn't crash when git has deleted the commit a parent landed as.
  - [x] ev. A check that edits tracked files, and a name used again after its branch merged, are told as
        what they are.

      From the eighteenth round, each with a test:
  - [x] ew. What an amend took out of a parent stays out of its child also when the parent reached
        `main` by way of `staging`.
  - [x] ex. And when the child was fetched at its parent's tip, or its name is the end of its parent's.
  - [x] ey. A parent reset to a colleague's amend stays the parent, and the old version stays out.
  - [x] ez. A commit taken out of a request stays out after the host merged the target in.
  - [x] fa. Only the logs of the remote copies of branches here are read.
  - [x] fb. A branch that was on its own target before it went to another is done.
  - [x] fc. `git paw clean` undoes the setup of a worktree deleted by hand, though its branch stays.
  - [x] fd. The plan names a branch that only the remote has and that goes along.
  - [x] fe. A child another clone restacked and merged has no commits left to land.
  - [x] ff. In host mode the plan names the earlier version a child leaves out also when the child has no
        request yet.
  - [x] fg. An `--into` that moves none of several branches is told.
  - [x] fh. A child landed alone keeps the work of its amended parent.
  - [x] fi. A landing whose commit git threw away since stops neither `clean` nor `status`.
  - [x] fj. A branch never loses a commit to one that was only started from it, amended and merged by hand.
  - [x] fk. An amended commit counts as replaced only while its branch still has what it became, and what
        was given up by a reset to a colleague's push, or never pushed, lands with the branch that has it.
  - [x] fl. A branch moved forward onto `staging` still has to reach its own target.
  - [x] fm. The host is asked only about branches that are here.
  - [x] fn. The plan names no branch merged into one others land on, and looks at ten others at most.
  - [x] fo. The plan warns of an old version of another branch's commits that goes along, with the command
        that leaves it out.
  - [x] fp. `clean` keeps a merged branch's remote copy while a request, as last seen, goes into it.
  - [x] fq. A shared branch that got its target on the host is fast-forwarded to its remote copy.
  - [x] fr. `status` gives no steps onto a branch that is gone, and `clean` says why it keeps a branch whose
        worktree folder is gone.
  - [x] fs. What an amend took out stays out as long as the branch has some of the rest, also after a rebase
        in between, a squash under another message, or a later edit of the same work.
  - [x] ft. What a fixup took out of a parent that got more commits stays out of a child landed later.
  - [x] fu. The plan warns of an amend it can't follow, says where to run its command, and doesn't give one
        that would empty a branch the commit was moved to.
  - [x] fv. The plan says so when it looked at none of the remote's branches that matter, newest first.
  - [x] fw. `status` keeps the steps of a conflict that don't name the branch that is gone.
  - [x] fx. `develop`, behind a colleague's commit and a merge made on the host, gets both at once.
  - [x] fy. Landing a branch amended many times asks git once for each version.
  - [x] fz. The steps to keep what a merge commit holds don't fold in the parent's old commits, and name the
        branches built on the folded one.
  - [x] ga. A branch that landed by way of its parent stays landed when the parent's record is cleaned away.
  - [x] gb. In local mode `land` asks before a branch takes along what nobody named, such as `staging`'s
        commits or one its parent gave up; off a terminal `--all` leaves it out.
  - [x] gc. It asks only about commits that would land and aren't the branch's own: not about an amended
        parent's below the next one, a backup, or what the remote's copy of the target has.
  - [x] gd. It also asks when `staging` was reset or deleted since, when a fix was landed on the branch, and
        when the remote has more branches than the plan looks at.
  - [x] ge. A branch that changed after the plan was made is skipped.
  - [x] gf. The steps to keep what a merge commit holds don't bring back what the target undid since.
  - [x] gg. A landing notes the commits a branch gave up, so the plan warns of them once that branch is
        cleaned; it also warns of the copies a child's own rebase made of a commit amended since.
  - [x] gh. Landing a long branch compares a few of its old tips, not each one.
  - [x] gi. A branch that landed by way of its parent stays landed when `clean` hears of both merges first.
  - [x] gj. A parent rewritten by `git rebase --update-refs`, `git update-ref`, a forced fetch or another tool
        keeps its old commits out of the other children, and the plan warns of any commit a rebase dropped.
  - [x] gk. A landed branch isn't landed again when a `git pull --rebase` gave its commits other ids, and its
        undone work stays out of its children then too.
  - [x] gl. The hold for taking the default branch into another one says to merge it there.
  - [x] gm. A branch whose request the person opened is theirs, also once `clean` dropped its record.
  - [x] gn. What the target dropped of a parent folded by hand stays out of its child.
  - [x] go. A name used again after its worktree was deleted by hand is cleaned at once.
  - [x] gp. `clean` and `provision --remove --delete` note a merge they are the first to see, so the plan still
        warns of what that branch gave up.
  - [x] gq. Work of `staging`, a parent or a colleague is asked about also after a plain `git rebase main`,
        and so is what only the remote's `develop` has or only a merge commit holds.
  - [x] gr. A fast-forward with `git merge -m` and a `git am --abort` make nothing the branch's own.
  - [x] gs. A named `develop` lands after what the same landing put on it.
  - [x] gt. A question to the person shows no characters that turn the direction of its text.
  - [x] gu. A git that fails, or a Ctrl-C, between two branches still tells what landed before it.
  - [x] gv. A commit made while `clean` or `provision --remove --delete` runs keeps the branch.
  - [x] gw. What the default branch took back of a parent stays out of its child, also when that parent
        was on `staging` first and `clean` was the first to see the merge.
  - [x] gx. The plan tells of a colleague's work under the name of a branch that landed.
- [x] 10.3 History curated into one commit per logical change; ready for review and a PR.
- [ ] 10.4 Before the release: time once, without a preset, how long it takes from installing git-paw to
      a first landed branch.

## 11. Ask instead of guessing whose commits a branch holds

Replaces what 10.2 lists about old versions of commits, copies and warnings (among them cx, dy, ef, em, en,
ew, fk, fo, fs, ft, fu, fy, gb to gd, gg, gh, gj, gp and gq): where git's log and git-paw's notes don't show that
a commit was made on the branch, the person says.

- [x] 11.1 `core/own.rs`: what a branch would land, and why it asks, from the branch's log and git-paw's note.
- [x] 11.2 The plan lists the commits that land and those that stay out; local mode asks once, `--base` answers
      ahead, and `starts.json` remembers it. Off a terminal the branch waits, with both commands.
- [x] 11.3 `provision` notes where a new branch starts; `--from` starts it from another one.
- [x] 11.4 The old guessing is gone, with `landed.json`'s fields for it.
- [x] 11.5 `clean` looks again after a yes and after `on_remove`; a deleted branch's last commit stays for
      `[land] keep_deleted_days`.
- [x] 11.6 The 333 histories run against the finished program; a random test where every line has an owner;
      new cases by somebody who hasn't seen the code.
