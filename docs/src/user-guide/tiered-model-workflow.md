# Tiered-Model Workflow

One capable model plans and lands. Several cheaper ones build, each in its own worktree. This page is
about the process: how to set up a batch so the cheaper models succeed.

git-paw starts no agents in this release. Your harness starts them and picks their models; git-paw
sets up their worktrees, runs your checks and lands the branches. Roles and agents configured in
git-paw come in v0.25.0.

## The two roles

- **The orchestrator** is the session you talk to, in the main checkout, on your most capable model.
  Its work is judgment: writing the plan, choosing what runs side by side, reading `git paw land`'s
  plan, and passing each hold on to the right agent.
- **A worker** is a session in one worktree, on a cheaper model. Its work is execution: one task from
  a concrete task list, committed on its own branch.

You bring two things before the workers start: a plan, and a definition of "verified".

## Step 1: plan first

git-paw doesn't write your plan. Write it before any worker starts, in whatever form your project
uses: a spec tool's change folder, a plan document or a markdown file. Commit it on the base branch, so
every worktree has it.

Planning rewards a capable model more than any other step. Do it with your best one, and hand only the
result to the cheaper ones.

Split the plan so tasks touch different files where they can. git-paw forecasts which branches
collide and restacks them in order, but two agents that rewrite the same function still end in a
conflict somebody has to resolve.

## Step 2: make each task concrete

This step decides whether the batch works. **A cheaper model does well when the task is concrete, and
guesses when it is vague.** A vague task costs more in rounds of fixing than a better model would have
cost in the first place.

Concrete means each task names the files to touch, the command that verifies it, and what counts as
done:

```text
# Too vague: every run guesses something else
- [ ] Add validation for the config

# Concrete: there is one way to read it
- [ ] In src/config/limits.rs, reject max_retries = 0 at load with an error that names
      the key and the smallest allowed value. Add a unit test: 0 fails, 1 is accepted.
      Verify: cargo test config::limits
```

When a worker needs a third round of corrections, look at its task before you change its model.

Workers can tick their boxes in one shared `tasks.md`. When two branches change nothing in it but
checkbox ticks, git-paw keeps every tick; `[land] ticks` names the files this holds for.

## Step 3: define "verified"

What "verified" means belongs to your project, in two places:

- **The checks**, in `.git-paw/config.toml`. `quick` is what a worker runs before it stops; `gate` is
  what must pass on the exact commit that lands:

  ```toml
  [verify]
  quick = ["lint", "unit"]
  gate  = ["lint", "unit", "integration"]

  [verify.checks]
  lint        = ["npm", "run", "lint"]
  unit        = ["npm", "test"]
  integration = ["npm", "run", "test:integration"]
  ```

- **Everything a command can't check**, in `AGENTS.md` or the file your agents read: conventions, what
  needs a test, which docs to update, when to stop and ask.

The gate matters more with cheaper models. It is what stands between a plausible commit and your base
branch, so put in it what you would otherwise check by hand.

## Step 4: start the workers

Set up a worktree per task, and start one worker in each. The model is an argument or a setting of
your harness. With Claude Code, for example:

```sh
wt=$(git paw provision --name "config limits" --type feature --json | jq -r '.path')
cd "$wt" && claude --model sonnet
```

Many harnesses can make the worktree themselves; run `git paw provision` inside it, and git-paw adopts
it. [Harness Hooks](harness-hooks.md) shows both ways, and how to run the quick checks before a worker
stops.

Give each worker its task and the plan's path, not a summary of the plan. Start with two or three
workers, and add more once those land cleanly.

## Step 5: land, and pass holds back

The orchestrator lands from the main checkout:

```sh
git paw status                 # where each branch stands
git paw land --dry-run         # order, collisions, parents
git paw land feat/config-limits feat/retry
```

When a check fails or a branch conflicts, git-paw holds that branch, puts it back on its old tip and
lands the rest. The hold has a prompt written for the branch's agent. Show it again with
`git paw status <branch>`, give it to the worker that built the branch, and land the branch by name
once the worker has committed.

Only when the worker fails twice on the same hold is it worth moving that one branch to the capable
model.

`git paw help agents` tells an orchestrating session the same, with the exit codes and the JSON it
should read instead of the text.

## Where you still come in

- You approve the plan before the workers start, and say when to land.
- In host mode, you or your team review and merge the requests.
- You decide what the plan doesn't say. Tell workers to stop and ask rather than guess.
- You watch what it costs, and whether your plan allows this many sessions at once: git-paw doesn't see
  your agents' usage. See [your agents' terms of use](../configuration/README.md).
