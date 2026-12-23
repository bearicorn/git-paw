# Installation

## Prerequisites

- **git** 2.38 or later, for `git merge-tree --write-tree`, which the forecast uses. Every
  command refuses an older git and names the version it found; `git paw doctor` checks it too.
- In host mode, your host's CLI, logged in: `gh` for GitHub, `glab` for GitLab, or the commands
  you configure.

## Install git-paw

### From crates.io (recommended)

```bash
cargo install git-paw
```

### Via Homebrew

```bash
brew install bearicorn/tap/git-paw
```

### Shell installer

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/bearicorn/git-paw/releases/latest/download/git-paw-installer.sh | sh
```

### From source

```bash
git clone https://github.com/bearicorn/git-paw.git
cd git-paw
cargo install --path .
```

## Verify installation

```bash
git-paw --version
```

You should see output like:

```
git-paw 0.24.0
```

Since git-paw is named with the `git-` prefix, git recognizes it as a subcommand. Both of these work:

```bash
git-paw --help
git paw --help
```

## Shell Completions

`git paw completions <shell>` prints a completion script to stdout, generated
from the CLI definition. Install it through your shell's standard mechanism:

**bash:**
```bash
git paw completions bash > /etc/bash_completion.d/git-paw
# or, for a user-local install:
git paw completions bash > ~/.local/share/bash-completion/completions/git-paw
```

**zsh:**
```bash
git paw completions zsh > "${fpath[1]}/_git-paw"
```

**fish:**
```bash
git paw completions fish > ~/.config/fish/completions/git-paw.fish
```

Open a new shell (or re-source your shell config) to pick up the completions.

## Platform Support

| Platform | Support |
|----------|---------|
| macOS (ARM / Apple Silicon) | Full support |
| macOS (x86_64 / Intel) | Full support |
| Linux (x86_64) | Full support |
| Linux (ARM64 / aarch64) | Full support |
| Windows | WSL only |

### Terminal output

Output written to a pipe or a file carries no escape sequences, and `NO_COLOR` set to any value
turns colour off. Text git-paw echoes from git, checks or hosts has escape and control sequences
removed. For scripts, `land`, `verify`, `provision`, `status`, `clean`, `doctor` and `config check` take
`--json`.

### Windows (WSL)

git-paw relies on Unix process groups and signals, so on Windows it runs inside the
[Windows Subsystem for Linux](https://learn.microsoft.com/en-us/windows/wsl/install). Install
git-paw, git and your host's CLI inside WSL.

## Next steps

- [The First Hour](first-hour.md)
- [Moving from v0.23.0](user-guide/migration.md), if you used an earlier version
