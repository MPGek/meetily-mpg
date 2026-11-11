# Spec Delta

## MODIFIED Requirements

### Requirement: Live labels reflect recognized speakers
During Fast-mode recording, the system SHALL match each chunk embedding against an in-memory prototype store (loaded at recording start from the meeting's expected speakers, or all registry speakers when no list was provided) and SHALL display the recognized registry speaker's name on matching live turns instead of the raw cluster label. When Teams call activity names a live system-channel turn, the Teams name SHALL be displayed in place of the voiceprint-recognized name, with Teams provenance. A user-assigned or pinned live label SHALL still take precedence over both.

#### Scenario: Known voice named live
- **WHEN** a Fast-mode recording has expected speaker Alice and an incoming chunk embedding matches Alice's prototypes above threshold
- **THEN** the live turn SHALL display "Alice"

#### Scenario: Unknown voice shows cluster label
- **WHEN** no prototype matches above threshold
- **THEN** the live turn SHALL display the formatted cluster label as today

#### Scenario: Teams name replaces a voiceprint guess
- **WHEN** a live system-channel turn's chunk matches Alex's prototypes and Teams activity names Ivan for that turn
- **THEN** the live turn SHALL display "Ivan" with Teams provenance

#### Scenario: Pinned label beats Teams
- **WHEN** the user pinned "Greg" on a live turn and a later turn event for the same span carries a Teams name "Ivan"
- **THEN** the turn SHALL keep displaying "Greg"
