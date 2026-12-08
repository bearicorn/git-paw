## ADDED Requirements

### Requirement: The orchestrator skill types feedback with feedback-gate --tell

The bundled orchestrator skill SHALL instruct the orchestrator to use `sweep.sh feedback-gate --tell` when it wants feedback typed into an agent's pane as well as published. It SHALL NOT instruct it to publish feedback with `feedback-gate` and then type the same text with a separate `sweep.sh tell`.

#### Scenario: The skill names feedback-gate --tell for typed feedback

- **WHEN** the orchestrator skill is rendered
- **THEN** its feedback guidance SHALL name `sweep.sh feedback-gate --tell`
- **AND** it SHALL NOT tell the orchestrator to follow `feedback-gate` with a separate `sweep.sh tell` carrying the same text

### Requirement: The orchestrator skill explains pane-delivered feedback

The bundled orchestrator skill SHALL explain that only feedback typed with `feedback-gate --tell` and reported `delivered` counts as pane-delivered, that a plain `sweep.sh tell` marks nothing, and that a `[delivery]` question names only instructions that were neither read nor pane-delivered.

#### Scenario: The skill explains what counts as pane-delivered

- **WHEN** the orchestrator skill is rendered
- **THEN** its `[delivery]` guidance SHALL say that feedback typed with `feedback-gate --tell` and reported `delivered` is not flagged
- **AND** it SHALL say that a plain `sweep.sh tell` marks nothing delivered
