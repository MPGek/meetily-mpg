## ADDED Requirements

### Requirement: Teams voiceprints are marked in the browser
The voiceprint browser SHALL show a Teams badge on every prototype marked as from Teams, and each speaker group header SHALL show how many of its Teams prototypes are unverified when there are any. Rows without the mark SHALL look as they do today.

#### Scenario: Badge and count shown
- **WHEN** Ivan holds 6 user prototypes and 8 unverified Teams prototypes
- **THEN** the 8 Teams rows SHALL show the Teams badge and Ivan's header SHALL show 8 unverified Teams voiceprints

#### Scenario: Speaker without Teams voiceprints
- **WHEN** Alice holds only prototypes from user corrections
- **THEN** her group SHALL show no Teams badge and no Teams count

### Requirement: Teams voiceprints are verified separately
Each speaker group with unverified Teams prototypes SHALL offer "Verify all Teams", which SHALL verify only that speaker's unverified Teams prototypes and SHALL refresh counts without a page reload. The existing "Verify all" SHALL keep verifying every prototype of the speaker.

#### Scenario: Verify only Teams voiceprints
- **WHEN** Ivan has 3 unverified user prototypes and 8 unverified Teams prototypes, and the user activates "Verify all Teams"
- **THEN** the 8 Teams prototypes SHALL become verified, the 3 user prototypes SHALL stay unverified, and Ivan's unverified count SHALL become 3

#### Scenario: Control hidden when nothing to verify
- **WHEN** all of Ivan's Teams prototypes are verified
- **THEN** his group SHALL NOT offer "Verify all Teams" and SHALL show no unverified Teams count

#### Scenario: Rejecting a Teams voiceprint
- **WHEN** the user rejects one of Ivan's unverified Teams prototypes
- **THEN** it SHALL leave Ivan's recognition set as any rejected prototype does, and Ivan's unverified Teams count SHALL drop by one
