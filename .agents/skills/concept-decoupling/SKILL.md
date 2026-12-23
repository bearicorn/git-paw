---
name: concept-decoupling
description: Keep git-paw's architecture — a pure core, use cases behind ports, adapters at the edge, presets for per-host behavior, versioned types at serialized contracts — when writing new code or untangling a concern that has leaked across it (a git detail, a host's CLI, a terminal, an OS). Covers the layers and the inward dependency rule, finding the leaked model, domain-term ports, pulling decisions out of I/O, preset data over code branches, wire types, and seam-first refactor-then-delete.
license: MIT
compatibility: git-paw
---

# Concept Decoupling

`docs/src/architecture.md` describes git-paw's structure. This skill is how to apply it: to new code,
and to a concern that has leaked (a git detail in a decision, one host's words in the code, an OS call
in a use case). The rules for the code itself are in `code-standards`.

## The structure in one screen

```text
 cli        parse, build the adapters (wire.rs), call one use case, map the exit code
   ▼
 app        one use case per command: observe through ports, ask core, act, print via Output
   ▼
 core       decisions: plan, order, forecast, request picking, verify, provisioning values
              no processes, files, network, environment or clock

 ports      Git, Files, Procs, Store, Clock, Ask        (src/ports.rs)
 adapters   system git, the file system, Unix processes, JSON files with locks,
            the system clock, the terminal              (src/adapters/)
 contracts  config.toml, --json, state files, a host's `state` output
```

**The one rule: dependencies point inward**, `cli → app → core`. Adapters depend on the ports they
implement, and only `src/cli/wire.rs` names an adapter. `tests/architecture.rs` checks `core/` and
`app/`.

## 1. Find the leak: map the model, not the calls

A concept has leaked when its *vocabulary* is in the domain, not merely when many files call it.

- **Shallow:** callers use its API, already behind a port.
- **Deep:** its model is in unrelated modules or in saved state. This is what blocks a change.

Search for the words, not the calls: a host's name, a CLI's flag, a git porcelain string, an OS path.
List every place in the change's Impact section, so the work is scoped before it starts.

## 2. Ports speak git-paw's language

- ✗ `lsof(path)` → ✓ *"who works in this folder?"* (`Procs`, answering `Activity`): `lsof` on macOS,
  `/proc` on Linux.
- ✗ `force_with_lease(args)` → ✓ *"push this commit, if the remote is still at that one"* (`Lease`).

If a method makes sense for one implementation only, it still leaks: name the need behind it.

## 3. Pull decisions out of the I/O

Observe, decide, apply, with only the middle in `core/`:

- Inputs are facts passed in: tips, whether the target moved, the request's state, the clock's time.
  The decision never looks one up.
- Test it with data: rows of facts in, the answer out, no fakes.
- A step with several effects returns them as data. The plan `land --dry-run` prints is the same list
  the real run follows.

Precedents: `core/land.rs` (order, targets, what a followed branch needs), `core/requests.rs` (which
request is this branch's), `core/verify.rs` (reuse, setup, base broken).

## 4. Adapters: compiled in, no new dependency

- One real adapter and one fake per port. Use cases are tested with the fakes in `src/testing.rs`;
  each adapter has a few tests of its own.
- **Enum or trait?** A closed set where each case is handled → `enum`, so the compiler checks every
  match. An open set the caller shouldn't know → a trait.
- No plugins loaded at run time.

## 5. Per-host and per-vendor behavior is data

git-paw's core knows no host and no agent vendor. What differs between hosts is the commands in
`presets/hosts/*.toml`, and a person can write the same keys for another host. Before adding
`if host == "github"`, ask which command or field would say it; when only prose can, it is a caveat in
the docs.

## 6. Contracts get their own type

A format is a contract when another process, a script or a later release reads it: the config, `--json`,
the state files, what `[land] state` prints.

- Give it a type of its own, a version, and additive changes: `#[serde(default)]` on new fields.
- `--json` leaves no key out: a missing value is `null`.
- Structs that never leave the process need none of this.

## 7. Seam first, then delete

1. Add the port, type or function and send the existing code through it. Same behavior, suite green.
2. Let the compiler list every user; fix each.
3. Only then add the second implementation, change the default or delete the old path.

## Guardrails

- **Behavior-preserving, or it is not this skill.** A decoupling that changes behavior needs a spec.
- **No ceremony**: no layer, trait or type without a second user or a test that needs it.
- Keep `docs/src/architecture.md` in step when the structure itself changes.

## Checklist for a change

- [ ] Decisions are plain functions over facts; I/O stays in `app/` behind ports.
- [ ] A new way to the outside is a port in git-paw's terms, with a fake.
- [ ] No decision depends on a host's or vendor's name; only presets, messages and docs name one.
- [ ] Serialized contracts only grow; a new one has a type and a version.
- [ ] The ripple (state, matches, struct literals) is listed in Impact.
- [ ] Behavior is unchanged where the change claims to be a refactor.
