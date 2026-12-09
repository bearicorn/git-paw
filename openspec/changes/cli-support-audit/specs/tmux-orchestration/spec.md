## ADDED Requirements

### Requirement: The launch gate dismisses a provider's start-up notice

The launch gate SHALL recognise a *notice* (for example a post-update "what's new" screen) from the
provider of the CLI being launched. It SHALL send the notice's dismiss key at most once per launch
attempt, as a named terminal key and only after a read that recognised the notice, then poll for
readiness in the same budget. It SHALL send no text while the notice shows. A notice still showing
when the budget ends SHALL be an unresolved dialog.

#### Scenario: A notice is dismissed and the boot block follows

- **GIVEN** a pane whose CLI's provider declares a notice and its dismiss key, showing that notice
- **WHEN** the launch gate polls the pane and the CLI then shows its ready screen
- **THEN** the gate SHALL send the dismiss key exactly once
- **AND** no text SHALL be sent while the notice shows
- **AND** the boot block SHALL be injected once, after the ready screen is read

Test: `tmux::tests::startup_dialogs::a_notice_is_dismissed_then_ready`

#### Scenario: A notice that does not clear fails the launch

- **GIVEN** a pane still showing a provider-declared notice after its key was sent
- **WHEN** the readiness budget elapses
- **THEN** the launch SHALL fail with an error naming the pane and the attach command
- **AND** the key SHALL have been sent exactly once and no boot block typed

Test: `tmux::tests::startup_dialogs::a_notice_that_does_not_clear_fails`

#### Scenario: A notice drawn over the ready screen still comes first

- **GIVEN** a pane showing both a provider-declared notice and one of the CLI's readiness markers
- **WHEN** the launch gate polls the pane
- **THEN** the gate SHALL dismiss the notice before it injects anything

Test: `tmux::tests::startup_dialogs::a_notice_over_the_ready_screen_comes_first`

#### Scenario: Another CLI's notice text is not acted on

- **GIVEN** a pane whose CLI's provider declares no notice, showing text identical to another
  provider's notice
- **WHEN** the launch gate polls the pane
- **THEN** no dismiss key SHALL be sent

Test: `tmux::tests::startup_dialogs::notice_text_without_provider_data_is_not_acted_on`

### Requirement: The launch gate stops at a provider's blocking dialog

The launch gate SHALL recognise a *blocking* dialog (for example a usage-limit notice) from the
provider of the CLI being launched. It SHALL send it no key and no text, and SHALL fail the launch
as an unresolved dialog with an error that says the CLI reports it is unavailable and quotes the
recognised line. Notices and blocking dialogs SHALL be checked before readiness markers, and SHALL
be compiled provider data that no profile or config file can read or override.

#### Scenario: A blocking dialog is never answered

- **GIVEN** a pane showing a provider-declared blocking dialog
- **WHEN** the launch gate polls the pane
- **THEN** no key and no text SHALL be sent to the pane
- **AND** the launch SHALL fail with an error that says the CLI reports it is unavailable and quotes
  the recognised line

Test: `tmux::tests::startup_dialogs::a_blocking_dialog_is_never_answered`

#### Scenario: A profile cannot declare a notice

- **GIVEN** a `[clis.<name>].prompt_profile` override with text shaped like a notice
- **WHEN** the launch gate polls that CLI's pane showing that text
- **THEN** no notice or blocking dialog SHALL be recognised and no key sent

Test: `tmux::tests::startup_dialogs::notice_text_without_provider_data_is_not_acted_on`, `tests/escape_key_only_from_gate.rs::only_the_gate_sends_escape`
