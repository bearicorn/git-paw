## MODIFIED Requirements

### Requirement: sweep.sh verified and advanced-main send the tips they mean

`sweep.sh verified <agent> <message>` SHALL include `sha`, the agent worktree's `HEAD`, unless `--sha <sha>` is given. `sweep.sh advanced-main <branch> <summary>` SHALL include `merged_sha`, the merged branch's tip resolved in the main checkout, unless `--sha <sha>` is given. Without `--sha`, an unresolvable tip SHALL exit non-zero without publishing.

#### Scenario: verified carries the worktree tip

- **GIVEN** agent `feat-x` whose worktree `HEAD` is `aaa111`
- **WHEN** the orchestrator runs `sweep.sh verified feat-x "all gates pass"`
- **THEN** the published `agent.verified` SHALL carry `sha = "aaa111"`

#### Scenario: advanced-main carries the merged tip

- **GIVEN** branch `feat/x` at `bbb222` just merged
- **WHEN** the orchestrator runs `sweep.sh advanced-main feat/x "landed x"`
- **THEN** the published `agent.advanced-main` SHALL carry `merged_sha = "bbb222"`

#### Scenario: advanced-main after finish deleted the branch

- **GIVEN** `git paw finish` merged `feat/x`, reported its `target_tip` `ccc333` and deleted the branch
- **WHEN** the orchestrator runs `sweep.sh advanced-main --sha ccc333 feat/x "archived x"`
- **THEN** the published `agent.advanced-main` SHALL carry `merged_sha = "ccc333"`
