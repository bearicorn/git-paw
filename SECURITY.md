# Security Policy

## Supported Versions

| Version | Supported |
|---------|-----------|
| latest  | Yes       |

## Reporting a Vulnerability

If you discover a security vulnerability in git-paw, please report it responsibly.

**Do NOT open a public GitHub issue for security vulnerabilities.**

Instead, please use [GitHub Security Advisories](https://github.com/bearicorn/git-paw/security/advisories/new) to report vulnerabilities privately.

### What to include

- Description of the vulnerability
- Steps to reproduce
- Impact assessment
- Suggested fix (if any)

### Response timeline

- **Acknowledgment**: within 48 hours
- **Initial assessment**: within 1 week
- **Fix or mitigation**: as soon as feasible, depending on severity

## Scope

git-paw is a CLI tool that sets up git worktrees, runs the commands a repository's config names, and rebases, pushes and lands branches. It starts no agents and keeps no credentials. Security concerns most likely involve:

- Command or option injection through a branch name, a request's fields, a config value or a CLI argument
- Unsafe file operations (following a symbolic link out of a worktree, path traversal, state files others can read)
- Landing or pushing something other than what was checked, or overwriting work on a branch or a remote
- Running commands from a config file other than the documented ones: your user file, your local file for the clone, and the repository's file as committed on its base branch

A repository's committed config names commands that git-paw runs, some of them in host mode even for `git paw status` and `git paw land --dry-run`. That is by design: read the config of a repository you don't trust before you run git-paw in it.

Thank you for helping keep git-paw safe.
