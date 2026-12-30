# worktree-provisioning Specification

## Purpose

Setting up a worktree for a branch so it runs on its own: where it goes, the env files copied
into it, folders shared with the main checkout, its own ports and database, and the guards that
keep an agent in it from pushing or committing elsewhere.

## Requirements

### Requirement: Provision a branch

`git paw provision <branch>` SHALL create a worktree for the branch, or adopt the one it is checked
out in, creating the branch when it doesn't exist, from the remote's copy, saying so, which stays someone
else's branch, or else from its type's base; `--name <name> --type
<type>` SHALL build the branch name from the type's `name` template with the name made lower-case
and slugged, and SHALL refuse one the remote has a branch of. `--from <branch>` SHALL start a new branch
from that one, and SHALL refuse, exiting 2, when the new branch exists or that one doesn't. git-paw SHALL
note the commit and the branch a new branch starts from, for its landing. The worktree's path SHALL be the last line printed. When the branch's worktree is
recorded and its folder is gone, git-paw SHALL undo what is left of it, with its `on_remove`, and
make it again; it SHALL refuse when git keeps the missing worktree, because it is locked or its disk
isn't there, and when a rebase or bisect stopped halfway in the worktree.

#### Scenario: A new branch from a name

- **GIVEN** `[branches.feature] name = "feat/{name}"`
- **WHEN** `git paw provision --name "Login Page" --type feature` runs
- **THEN** branch `feat/login-page` exists, checked out in `.git-paw/worktrees/feat-login-page`, and that path is the last line on stdout

#### Scenario: A branch from another one

- **GIVEN** `feat/a` with a commit
- **WHEN** `git paw provision feat/b --from feat/a` runs, then the same again
- **THEN** `feat/b` starts at the tip of `feat/a`, and the second exits 2

#### Scenario: A base only the remote has

- **GIVEN** a type whose `base` is `release`, which only the remote has
- **WHEN** `git paw provision --name x` runs for that type
- **THEN** the new branch is checked out at the remote's `release`, and no local `release` is made

#### Scenario: A new name the remote has

- **GIVEN** `feat/login` only on the remote
- **WHEN** `git paw provision --name login --type feature` runs, then `git paw provision feat/login`
- **THEN** the first exits 2 naming it; the second starts from the remote's copy and says so

#### Scenario: The main checkout's branch

- **WHEN** the branch named is checked out in the main checkout
- **THEN** git-paw exits 2 and says to switch the main checkout to another branch first

#### Scenario: The folder was deleted

- **GIVEN** a provisioned branch with a commit, whose worktree folder was deleted
- **WHEN** `git paw provision <branch>` runs
- **THEN** `on_remove` has run for the old one, and the branch is checked out in a new worktree at the same commit, set up with the same port slot

#### Scenario: The folder is gone and git keeps the worktree

- **GIVEN** a locked worktree whose folder is gone
- **WHEN** `git paw provision <branch>` runs
- **THEN** it refuses, naming the missing folder

#### Scenario: A rebase stopped halfway

- **GIVEN** a branch whose worktree has a rebase stopped at a conflict
- **WHEN** `git paw provision <branch>` runs
- **THEN** it refuses, saying that the rebase is under way

### Requirement: Worktree location

Worktrees SHALL go under `[worktree] location` (default `.git-paw/worktrees`), where `{repo}`
is the repository's folder name and `{id}` the worktree's id; a location without `{id}` is a
folder that holds one sub-folder per id. A default location inside the repository SHALL be
ignored through `.git/info/exclude` so it never shows as untracked. For a bare repository the default
SHALL be in the folder its state is named after, not inside a worktree.

#### Scenario: The default folder stays out of git status

- **WHEN** a worktree is provisioned under the default location
- **THEN** `git status --porcelain` in the main checkout prints nothing

### Requirement: Env files and shared folders

Files in `[worktree] env.copy` SHALL be copied from the main checkout into the new worktree, never
linked; a file already there SHALL stay as it is, and a symbolic link in its place SHALL be replaced
by a copy. Paths in `[worktree] shared` SHALL be linked to the main checkout's copy. A path that a
symbolic link leads out of the worktree SHALL be refused.

#### Scenario: Copied env file

- **GIVEN** `env = { copy = [".env"] }` and a git-ignored `.env` in the main checkout
- **WHEN** a worktree is provisioned
- **THEN** the worktree has its own copy of `.env`

#### Scenario: Provisioned again after an edit

- **GIVEN** a worktree whose copied `.env` was edited
- **WHEN** `git paw provision` runs for it again
- **THEN** the edit is still there, and the main checkout's `.env` is unchanged

#### Scenario: A link where the copy goes

- **GIVEN** a worktree where `.env` is a symbolic link to a file elsewhere
- **WHEN** it is set up
- **THEN** `.env` is a copy, and the file the link pointed at is unchanged

#### Scenario: A folder that leads out of the worktree

- **GIVEN** `env.copy` naming `conf/.env`, and a worktree where `conf` is a symbolic link to a folder outside it
- **WHEN** it is set up
- **THEN** git-paw refuses, and nothing is written in that folder

### Requirement: Ports and hook values

Each worktree SHALL get the lowest free port slot, also when several are provisioned at once, and one
made again after its folder was deleted SHALL keep the slot it had; each
variable in `[worktree] ports.vars` SHALL be `base + slot * stride`. These and the `KEY=value` lines
`on_create` prints SHALL be written to a managed block in the worktree's `.env.local`, which git
ignores.

#### Scenario: Two worktrees get two slots

- **GIVEN** `ports = { vars = ["PORT"], base = 4100, stride = 10 }` and `on_create` printing `DB=db_{id}`
- **WHEN** two worktrees are provisioned
- **THEN** the first's `.env.local` holds `PORT=4100` and `DB=db_<its id>`, and the second gets slot 1

#### Scenario: Eight at once

- **WHEN** eight `git paw provision` commands run at the same time
- **THEN** each worktree has its own record and port slot

### Requirement: Removing a setup

`git paw provision --remove <path>` SHALL run `on_remove` and remove git-paw's setup; with
`--delete` it SHALL remove the worktree, refusing when it has uncommitted changes or work that is nowhere else, as `clean` does, and delete the
branch only when git-paw created it, it has landed, on its own target or the default branch too unless `[land] keep_until_target` is `false`, and no others land on it. For a path that is already gone it SHALL do
nothing and exit 0; a folder git-paw has no record of it SHALL refuse.

#### Scenario: Delete an unlanded worktree

- **GIVEN** a provisioned branch with no work landed
- **WHEN** `git paw provision --remove <path> --delete` runs
- **THEN** `on_remove` has run, the worktree folder is gone and the branch stays

#### Scenario: Deleting with uncommitted changes

- **GIVEN** a provisioned worktree with a file nobody committed
- **WHEN** `git paw provision --remove <path> --delete` runs
- **THEN** it refuses naming the file, and the worktree stays

### Requirement: Guards in provisioned worktrees

With `[guards] provisioned = true`, a worktree git-paw provisions SHALL refuse `git push` and
commits on a branch other than its own, through a per-worktree hooks path that then runs the
project's own hook of the same name.

#### Scenario: A push from a guarded worktree

- **GIVEN** `[guards] provisioned = true` and a provisioned worktree
- **WHEN** an agent runs `git push` in it
- **THEN** the push is refused, naming `git paw land` as the way branches are pushed
