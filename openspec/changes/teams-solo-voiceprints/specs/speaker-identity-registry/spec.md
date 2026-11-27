## ADDED Requirements

### Requirement: Voiceprints record whether Teams supplied them
Each enrolled voiceprint SHALL record whether it was enrolled from Teams activity. Voiceprints from user actions and those stored before this change SHALL carry no Teams mark. Verifying a voiceprint SHALL keep its mark. Reconfirming a voiceprint to a speaker SHALL clear it. When duplicate voiceprints of a speaker are reduced to one, the kept one SHALL carry no Teams mark if any copy had none.

#### Scenario: Existing voiceprints unmarked
- **WHEN** the app upgrades a database holding Alice's 8 prototypes
- **THEN** none of them SHALL carry the Teams mark

#### Scenario: Verified Teams voiceprint keeps its mark
- **WHEN** the user verifies one of Ivan's Teams voiceprints
- **THEN** it SHALL be verified and still marked as from Teams

#### Scenario: Reconfirm clears the mark
- **WHEN** the user reconfirms one of Ivan's rejected Teams voiceprints to Marina
- **THEN** it SHALL become Marina's prototype without the Teams mark

#### Scenario: User copy wins over a Teams copy
- **WHEN** Ivan holds a Teams voiceprint and the user's binding of the same cluster enrolls the same audio window and embedding for Ivan
- **THEN** Ivan SHALL hold one voiceprint for that window, without the Teams mark

### Requirement: Cap pruning removes Teams voiceprints first
When a speaker exceeds the per-person prototype cap, the system SHALL prune unverified Teams voiceprints first, then other unverified voiceprints, then verified ones; within each group the shortest first.

#### Scenario: Teams flood spares the user's voiceprints
- **WHEN** Ivan holds 64 prototypes, 10 of them verified and 20 unverified from user corrections, and a stop enrolls 8 more Teams voiceprints
- **THEN** 8 unverified Teams voiceprints SHALL be pruned, and all 30 user voiceprints SHALL remain

#### Scenario: Verified Teams voiceprints outlast unverified user ones
- **WHEN** a speaker over the cap has no unverified Teams voiceprints left but has unverified user voiceprints and verified Teams voiceprints
- **THEN** the unverified user voiceprints SHALL be pruned before the verified Teams ones

### Requirement: A user's cluster binding demotes Teams voiceprints from that cluster
When the user binds a cluster to a speaker, Teams voiceprints that another speaker holds from that meeting's same cluster and channel SHALL be demoted to unconfirmed caches, like any other speaker's prototypes from that cluster.

#### Scenario: Live rename overrides Teams
- **WHEN** Teams enrolled voiceprints for Ivan from cluster SPEAKER_03, and the user renamed SPEAKER_03 to Alex during the recording
- **THEN** after the stop Ivan SHALL hold no voiceprint from SPEAKER_03 of that meeting
