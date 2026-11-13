## MODIFIED Requirements

### Requirement: Confirm an auto-assigned binding as correct
The system SHALL let the user confirm that an automatically assigned speaker name — recognized from a voiceprint or taken from the Teams call window — is correct without changing the name. Confirming SHALL confirm the speaker the block displays, resolved in the same order as the transcript display. Confirming SHALL flip the binding to user provenance: when the block's cluster is bound to the displayed speaker, `meeting_speakers.matched_by` SHALL become `'user'` and `match_score` SHALL be cleared; for a single-block confirmation, or when the cluster is bound to a different speaker, the block SHALL be overridden to the displayed speaker so it reads as user provenance. Confirming SHALL NOT re-enroll or duplicate the already-present voiceprint.

#### Scenario: Confirm a recognized cluster binding
- **WHEN** a cluster is auto-bound to "Alice" with a match score and the user confirms it is correct
- **THEN** the cluster's `matched_by` SHALL become `'user'` and its match score SHALL be cleared, so the `(auto)` decoration no longer renders

#### Scenario: Confirm a recognized single block
- **WHEN** a single transcript block is auto-bound to "Alice" with user confirmation
- **THEN** the block SHALL be marked as user-confirmed and SHALL render with plain "Alice", losing the `(auto)` decoration

#### Scenario: Confirm a Teams-named block
- **WHEN** a block shows "Ivan (Teams)" from a Teams row match while its cluster is auto-bound to "Alex", and the user confirms it
- **THEN** the block SHALL render plain "Ivan" as user provenance, and the cluster binding to "Alex" SHALL remain an automatic binding

#### Scenario: Cluster-wide confirm of a row-level name confirms only the block
- **WHEN** the displayed name of a block comes from its row match and differs from its cluster's binding, and the user confirms it for all blocks
- **THEN** only that block SHALL be overridden to the displayed speaker and the cluster binding SHALL NOT change

#### Scenario: Confirmation does not duplicate prototypes
- **WHEN** the user confirms an auto-assigned binding whose speaker already has enrolled prototypes
- **THEN** no new `speaker_embeddings` rows SHALL be created for that confirmation
