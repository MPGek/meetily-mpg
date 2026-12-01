# Spec Delta

## ADDED Requirements

### Requirement: One owner per recording stop
A recording SHALL be shut down by exactly one stop request: the first stop request for an active recording owns the shutdown, and any stop request that arrives while it runs SHALL return without doing any of it. Each stop request SHALL report `stopped`, `already_stopping` or `not_active`, and only a caller that received `stopped` SHALL run post-stop work (meeting save, navigation, the stopped notification, `recording-stop-complete`).

#### Scenario: Tray stop during a UI stop
- **WHEN** the user clicks Stop in the app and, while the recording is still saving, clicks Stop Recording in the tray
- **THEN** the tray request SHALL return `already_stopping`, SHALL NOT emit a second `recording-stopped` or `recording-stop-complete`, and the meeting SHALL be saved once with the speaker assignments of the first shutdown

#### Scenario: Stop with no active recording
- **WHEN** a stop request arrives and no recording is active
- **THEN** it SHALL return `not_active`, SHALL NOT emit `recording-stopped`, and the tray SHALL refresh its menu to the idle state

#### Scenario: A failed shutdown can be retried
- **WHEN** the owning stop request fails or its task is cancelled
- **THEN** the ownership SHALL be released, so a later stop request can own a new shutdown
