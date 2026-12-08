## ADDED Requirements

### Requirement: Coordination skill sections agree on the done signal

Every section of the embedded coordination skill that describes what the agent publishes SHALL agree with the stand-by protocol: after the final commit the agent publishes `agent.artifact { status: "done" }` once, code changes included. No section SHALL call that publish optional, needed only for exports or code-less work, or replaced by the hook's `committed` events.

#### Scenario: The automatic-publishing section names the done signal

- **WHEN** the coordination skill's section on automatic status publishing is inspected
- **THEN** its list of cases where the agent publishes manually SHALL include `agent.artifact { status: "done" }` once after the final commit

Test: `skills::tests::coordination_skill_automatic_publishing_names_done_signal`

#### Scenario: No section calls the done artifact optional

- **WHEN** the whole coordination skill is inspected
- **THEN** no section SHALL describe publishing `agent.artifact` with `status: "done"` as optional or as needed only for exports
- **AND** the exports option SHALL be described as an addition to the done publish, not a reason for it

Test: `skills::tests::coordination_skill_never_calls_done_optional`

#### Scenario: Boot block and skill give the same done instruction

- **WHEN** the rendered boot block's DONE section and the coordination skill's stand-by protocol are compared
- **THEN** both SHALL tell the agent to publish `done` once after its final commit, code changes included

Test: `skills::tests::boot_block_and_coordination_skill_agree_on_done`
