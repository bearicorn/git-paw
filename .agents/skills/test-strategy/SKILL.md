---
name: test-strategy
description: Decide the right test type for a git-paw behavior and write it so it survives refactors. Use when adding, reviewing, or consolidating tests — it maps each OpenSpec scenario or behavior to the lowest layer that sees it (a core table, an in-process use case with real git and fakes, an adapter test, the built binary), enforces behavioral-only assertions, lists the anti-patterns to avoid, and — when consolidating a suite — guards each behavior before cutting.
license: MIT
compatibility: git-paw (Rust, cargo-nextest, OpenSpec)
---

# Test Strategy

Use this when you **add**, **review**, or **consolidate** a git-paw test. It answers two questions:
*which layer does this behavior need?* and *how do I write the test so a later refactor can't falsely
break it?*

## Prime directive: behavioral only

Every test asserts **observable behavior**: inputs and outputs, errors, exit codes, `--json`, files, and
what git shows afterwards. Never private fields, source layout, call counts or mock interactions. Every
OpenSpec scenario maps to at least one test.

## Step 1: pick the layer

Ask: **what is the lowest layer that sees this behavior?** Test there.

| The behavior is… | Layer | Where |
|---|---|---|
| A decision from facts: order, targets, which request, reuse of a result, a slug | **core table** | `#[cfg(test)] mod tests` in the `src/core/` or `src/config/` module |
| What a command does: lands, holds, restores, refuses, prints | **use case, in-process** | The tests in `src/app/`, with `crate::testing::Repo` (real git in a temporary folder), `Repo::env(&fakes)` and `Output::capture` |
| How an adapter meets the real system: process groups, locks, links, git's output | **adapter** | The tests in `src/adapters/` |
| What needs the real process: argument parsing, exit codes, signals, time limits, who works in a folder | **built binary** | `tests/*.rs`, with `tests/common/` |
| The dependency rule | **architecture** | `tests/architecture.rs` |

Most behavior belongs in the second row: real git, because git's own behavior is the point, and fakes for
processes, the clock and the person. Fake git only when it isn't. Keep `tests/` small; it is the slowest
layer.

## Step 2: write it robustly

**Table.** One test, many rows, never one test per variant, field or flag. A new rule adds a row.

**Use case.** Build the repository, script the fakes, run, then look at the exit code, the JSON and the
repository:

```rust
#[test]
fn a_failed_check_leaves_main_where_it_was() {
    let r = Repo::new();
    r.config(crate::testing::GATED);
    r.branch("feat/x", "x.txt", "x\n");
    // script the check to fail through Fakes, land, then:
    // the exit code, the outcome's JSON, r.tip("main") and r.tip("feat/x")
}
```

- Script what happens *during* a check (a commit, an edit, a signal, a push by someone else) through the
  fake process. That is how the races are tested without racing.
- Move the clock by hand. Never sleep to wait for time to pass.
- Assert a message by the words a person needs (the file, the command, the reason), not the whole line.

**Built binary.** The home folder and the XDG folders are sealed per test. Poll for the state you wait
for, with a limit; never a fixed sleep. `cargo nextest run` runs each test in its own process, many at
once, so nothing may be shared.

**Prove it.** Break the code the test guards and see it fail, once, before you trust it.

## Step 3: consolidating a suite

The suite can't be its own safety net: deleting the only guard of a behavior fails silently. For each
area, **find or write the test that guards its behavior first**, then cut beneath it.

Then every test gets one outcome:

- **delete**: it asserts the language or a `derive`.
- **make it a table row**: one test per variant, field or flag.
- **collapse**: a lower or higher layer already guards the same behavior.
- **keep**: a fast table of real rules.
- **protect**: the only test of a scenario. Rewrite it if brittle; never delete it.

Coverage at or above the level before is a **floor, not a target**: it shows a line ran, not that a test
would catch a bug in it. On a risky cut, break the code by hand and see that a kept test fails. A removal
that drops coverage of a real branch cut a sole guard: put it back.

## Anti-patterns

- **Reading the source** to assert structure. The architecture test is the one exception.
- **One test per field or variant.** Use a table.
- **Tautologies.**
- **Whole-line text pins.** Assert the words that matter.
- **A fixed `sleep`** to wait for something.
- **Call counts**, unless the count is the behavior ("the gate ran once", "no second request").

## Checklist

- [ ] Asserts observable behavior, at the lowest layer that sees it.
- [ ] Maps to an OpenSpec scenario, or its name says the behavior it pins.
- [ ] A table when it is one per variant, field or flag.
- [ ] Shares nothing with another test; no fixed sleep.
- [ ] Failed once with the code broken.
- [ ] Checked by the real exit code, not piped output.
