## ADDED Requirements

### Requirement: Orchestrator skill merges a Spec Kit [P] provider first

The orchestrator skill's merge sequencing SHALL say that a Spec Kit `[P]` task whose component another task of the same phase uses, as the task descriptions or `plan.md` show, is verified and merged first, followed by `agent.advanced-main`. It SHALL say that `[P]` tasks with no such dependency keep the existing order. Wording SHALL stay project-agnostic.

#### Scenario: The merge sequencing names the provider-first rule

- **WHEN** the rendered orchestrator skill's merge sequencing guidance is inspected
- **THEN** it names Spec Kit `[P]` tasks and says a provider that another task of the phase uses, as `plan.md` or the task descriptions show, merges first
- **AND** it says `agent.advanced-main` follows that merge so the consumer can use the provider
- **AND** it contains no project-specific task id, component name or branch name

#### Scenario: Independent [P] tasks keep the existing order

- **WHEN** the same guidance is inspected
- **THEN** it says `[P]` tasks with no dependency shown in the tasks or the plan stay independent and follow the existing merge order
