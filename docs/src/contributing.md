# Contributing

Contributions to git-paw are welcome. The full guide, with the development commands, code style,
testing conventions and the PR checklist, is
[CONTRIBUTING.md](https://github.com/bearicorn/git-paw/blob/main/CONTRIBUTING.md) in the
repository.

In short:

```bash
git clone https://github.com/bearicorn/git-paw.git
cd git-paw
just check        # cargo fmt --check, clippy (pedantic), then the tests
```

- `src/core/` decides and touches nothing outside itself; `src/app/` runs each command through
  the ports it is handed; `src/adapters/` implements them and `src/cli/wire.rs` builds them. See
  [Architecture](architecture.md).
- Use cases are tested in-process against a scratch repository with real git and fakes for
  processes, the clock and the terminal (`src/testing.rs`); a few tests run the built binary, with
  your own config and state sealed off.
- Every behaviour is written down as a [specification](specifications/README.md) scenario with a
  test that checks it.
- Commits follow [Conventional Commits](https://www.conventionalcommits.org/); a release's changelog
  section is generated from them, except 0.24.0's, which is written by hand.
