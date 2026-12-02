# Installation

## Prerequisites

Before installing git-paw, ensure you have:

- **Git** 2.5 or later (worktree support)
- **tmux** 1.8 or later

`git paw doctor` checks both versions for you.

### Installing tmux

**macOS:**
```bash
brew install tmux
```

**Ubuntu / Debian:**
```bash
sudo apt install tmux
```

**Fedora:**
```bash
sudo dnf install tmux
```

**Arch Linux:**
```bash
sudo pacman -S tmux
```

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
git-paw 0.16.0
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

### Terminal support

git-paw assumes a UTF-8 terminal (status symbols and box-drawing borders). Its
own output degrades cleanly elsewhere:

- **Piped or redirected output** (CI logs, `| less`, `> file`) carries no
  terminal escape sequences. Only `git paw replay <agent> --raw` passes a
  recording's escape sequences through, because you asked for the raw bytes.
- **`NO_COLOR`** set to a non-empty value turns off every colour git-paw
  renders: help text, the dashboard and the tmux pane borders. State stays
  visible through bold and reverse video.
- **Limited palettes**: the dashboard uses only the 16 named ANSI colours, never
  256-colour or truecolor values.
- **Small panes**: below its minimum size the dashboard shows a "terminal too
  small" notice instead of a clipped layout. See
  [Dashboard](user-guide/dashboard.md#small-terminals).

### Windows (WSL)

git-paw requires tmux, which is not natively available on Windows. Use [Windows Subsystem for Linux (WSL)](https://learn.microsoft.com/en-us/windows/wsl/install):

```powershell
# Install WSL (PowerShell as admin)
wsl --install

# Then inside WSL:
sudo apt install tmux
cargo install git-paw
```

All git-paw features work inside WSL. Your AI CLIs must also be installed within the WSL environment.

## Install an AI CLI

git-paw needs at least one AI coding CLI installed. See [Supported AI CLIs](supported-clis.md) for the full list. Some popular options:

```bash
# Claude Code
npm install -g @anthropic-ai/claude-code

# OpenAI Codex
npm install -g @openai/codex

# Aider
pip install aider-chat
```

## Next Steps

- [Quick Start: Same CLI Mode](quick-start-same-cli.md)
- [Quick Start: Per-Branch CLI Mode](quick-start-per-branch.md)
