## MODIFIED Requirements

### Requirement: A [P] worker's prompt names its parallel siblings

The prompt of a `[P]` entry SHALL list every other `[P]` entry of the same phase and wave, by task id, description and branch. It SHALL state that those siblings are on unmerged branches whose exports this worker cannot import, and that it must ask the orchestrator rather than re-declare a sibling's type or function. A phase with a single `[P]` entry SHALL carry no sibling list.

When the same phase also produces a consolidated entry, the prompt of each `[P]` entry SHALL name that entry's branch and list its tasks by task id and description. It SHALL state that those tasks run beside this one on an unmerged branch, and that this worker must not build them. A phase with no consolidated entry SHALL carry no such section.

#### Scenario: Siblings are listed with the no-import rule

- **GIVEN** a current phase with parallel-ready `T009 [P] Add store` and `T010 [P] Add form`
- **WHEN** the `T009` prompt is assembled
- **THEN** it SHALL list `T010`, its description and its branch
- **AND** it SHALL state that `T010`'s exports are not available and that the worker asks the orchestrator instead of re-declaring them

#### Scenario: A lone [P] task has no sibling list

- **GIVEN** a current phase with exactly one parallel-ready `[P]` task
- **WHEN** its prompt is assembled
- **THEN** the prompt SHALL contain no sibling list

#### Scenario: A [P] prompt names the phase's consolidated entry

- **GIVEN** a current phase with parallel-ready `T019 [P] Create PokerCard component` and non-`[P]` `T021 Implement card selection logic` and `T027 Add mobile touch optimization for cards`
- **WHEN** the `T019` prompt is assembled
- **THEN** it SHALL name the consolidated entry's `phase/` branch
- **AND** it SHALL list `T021` and `T027` with their descriptions
- **AND** it SHALL state that this worker must not build those tasks

#### Scenario: A phase without a consolidated entry names none

- **GIVEN** a current phase whose open worker tasks are all parallel-ready `[P]` tasks
- **WHEN** any of their prompts is assembled
- **THEN** the prompt SHALL contain no consolidated-entry section

## ADDED Requirements

### Requirement: A consolidated worker's prompt names the phase's [P] entries

When a phase produces a consolidated entry and `[P]` entries, the consolidated prompt SHALL list every `[P]` entry of that phase by task id, description and branch. It SHALL state that other workers own those tasks on unmerged branches, that this worker must not implement, re-declare or extend them, and that it asks the orchestrator instead. A phase with no `[P]` entry SHALL carry no such list.

#### Scenario: The phase worker sees the [P] tasks beside it

- **GIVEN** a current phase with parallel-ready `T019 [P] Create PokerCard component` and `T020 [P] Create CardDeck component`, followed by non-`[P]` `T021` to `T027`
- **WHEN** the consolidated entry's prompt is assembled
- **THEN** it SHALL list `T019` and `T020` with their descriptions and `task/` branches
- **AND** it SHALL state that this worker must not implement or re-declare what they build, and asks the orchestrator instead
- **AND** it SHALL still list `T021` to `T027` in `tasks.md` order with the sequential-execution instruction

#### Scenario: A phase with no [P] entry carries no list

- **GIVEN** a current phase whose open worker tasks are all non-`[P]`
- **WHEN** the consolidated entry's prompt is assembled
- **THEN** it SHALL contain no `[P]` entry list

#### Scenario: A [P] task that is not parallel-ready is not listed as a sibling

- **GIVEN** a current phase where `T012 [P]` follows an open non-`[P]` task and so joins the consolidated entry
- **WHEN** the consolidated entry's prompt is assembled
- **THEN** `T012` SHALL appear in its own task list and SHALL NOT appear in the `[P]` entry list
