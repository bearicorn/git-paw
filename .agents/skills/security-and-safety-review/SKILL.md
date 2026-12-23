---
name: security-and-safety-review
description: Review a change for harm from two angles — SECURITY (someone attacking through a branch name, a request, a config or a path) and SAFETY (git-paw itself losing or publishing work it shouldn't, unattended). Use when a change touches running commands, paths, untrusted input, state files, secrets, dependencies, hooks, or anything that rebases, pushes, resets, deletes or restores.
license: MIT
compatibility: git-paw
---

# Security & Safety Review

Two lenses on **how much harm a change could do**. Use whichever the change touches, often both:

- **Security**: someone else's input makes git-paw do what the person didn't ask for.
- **Safety**: git-paw, working as written, loses work or publishes something it shouldn't.

git-paw rewrites branches, moves the base branch and pushes, often off a terminal. It starts no agents,
but agents call it.

## Security

**Untrusted input**: branch names, commit text, file names, everything a host prints about a request,
and the config of a repository the person cloned.

- **No shell.** Every command is an argument list; placeholders fill inside one argument. A name from
  outside can't be read as an option: put `--` or a full `refs/heads/…` before it.
- **Which config counts.** Commands come from the user file, the clone's local file and the
  repository's file **as committed on the base branch**, never from the branch being landed or an
  uncommitted file. A plan that changes `.git-paw/config.toml` says so.
- **Someone else's branch or request** is landed only when named, and a fork's request never counts as
  this branch's own.
- **Printed text** has control characters stripped, and a printed command quotes its names, so copying
  it is safe.
- **Paths** stay in the worktree: refuse one a symbolic link leads out of, and never write state
  through a link.
- **Private state**: folders `0700`, files `0600`. Check output can hold secrets; it stays there.
- **No secrets** in config, flags, logs or errors. git-paw uses git's and the host CLI's own login.
- **Dependencies** are in AGENTS.md's approved set and pass `just deny` and `just audit`. Every
  `unsafe` has a comment that says why it is sound.

## Safety: nothing is lost

Ask: **if this ran at night on a repository somebody is working in, what is the worst it could do?**

- **A journal before the first move.** Every rewrite can be put back after a failure, a signal or a
  kill, and the old tip is printed.
- **Never reset what moved.** A branch that gained commits or changes meanwhile stays as it is.
- **The target moves by fast-forward only**, and not over uncommitted changes it would overwrite.
- **A force-push carries a lease** on the tip last fetched. Commits the local branch lacks are never
  overwritten, with any flag.
- **Delete only git-paw's own**: worktrees it made, branches it created that landed, remote copies
  still at the tip it pushed. A process or uncommitted changes in a worktree keep it.
- **What passed is what lands.** No result is kept when files or `HEAD` changed while a check ran.
- **An agent can't land its own branch**: `land` refuses to run in a provisioned worktree. The guard
  hooks stop mistakes; they are not a sandbox, and the docs must not call them one.
- **Failures are said.** A command that couldn't do its work never exits 0.

## Review checklist

**Security**
- [ ] Could a branch name, file name or request field become an option, a path outside, or a command?
- [ ] Does it read config or run a command from a place the list above doesn't name?
- [ ] Is every new file private, and is no secret printed or saved?
- [ ] Is a new dependency or `unsafe` justified?

**Safety**
- [ ] What happens on Ctrl-C, a kill or a full disk after each step? Is there a test for it?
- [ ] Can it drop a commit, an uncommitted change or an untracked file?
- [ ] Can it push, delete or retarget something the person didn't name or git-paw didn't make?
- [ ] Two at once: does a second git-paw command see a half-written state?
- [ ] Does a new way to override a refusal need a flag or a yes at a terminal?
