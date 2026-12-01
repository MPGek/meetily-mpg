# Spec Delta

## ADDED Requirements

### Requirement: Delete a registry speaker
The system SHALL let the user delete a registry speaker. Deletion SHALL remove the speaker, its voiceprint prototypes and its expected-speaker entries, and SHALL leave no meeting, cluster or transcript row referring to it. Every place that named the deleted speaker SHALL fall back to the next display source as if that speaker had never been assigned. Deleting a speaker that does not exist SHALL change nothing and report that nothing was deleted.

#### Scenario: Speaker and prototypes removed
- **WHEN** the user deletes "mar", who has 3 prototypes and is in the expected-speaker list of meeting M1
- **THEN** "mar" SHALL no longer appear in the registry, the person picker or the meeting-room list, its 3 prototypes SHALL be gone, and M1's expected-speaker list SHALL no longer contain it

#### Scenario: Auto-matched clusters become anonymous and are re-matched
- **WHEN** cluster SPEAKER_01 of meeting M1 was auto-matched to the deleted speaker and its centroid is cached
- **THEN** SPEAKER_01 SHALL be unbound and M1 SHALL be re-matched against the remaining prototypes, so the cluster takes another speaker's name if one matches or the cluster label otherwise

#### Scenario: Manual and Teams bindings are cleared
- **WHEN** cluster SPEAKER_00 of meeting M1 was bound to the deleted speaker manually or from Teams
- **THEN** SPEAKER_00 SHALL become anonymous with no binding provenance, SHALL display its next display source (Teams row name, per-row auto match, or cluster label), and SHALL be eligible for automatic re-matching

#### Scenario: Block overrides and per-row matches are cleared
- **WHEN** a transcript row carried a block override, a Teams row attribution or a per-row auto match pointing at the deleted speaker
- **THEN** that reference SHALL be cleared, the row SHALL display its next display source, and its provenance SHALL NOT be reported as a manual or Teams assignment

#### Scenario: Deleting a missing speaker is a no-op
- **WHEN** the user deletes a speaker id that no longer exists
- **THEN** no data SHALL change and the operation SHALL report that nothing was deleted

#### Scenario: Name can be reused after deletion
- **WHEN** the user deletes "Alex Shingel" and later names a cluster "Alex Shingel"
- **THEN** the system SHALL create a new registry speaker with no prototypes from the old one
