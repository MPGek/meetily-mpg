# Spec Delta

## MODIFIED Requirements

### Requirement: Per-meeting cluster-to-person mapping
The system SHALL record the link between a meeting's speaker cluster label and a registry speaker in a `meeting_speakers` table (meeting_id, cluster_label, speaker_id, centroid, `matched_by` ('auto', 'teams' or 'user'), match score). This table SHALL be the source of truth for speaker identity within a meeting; legacy `speaker_names` JSON and `transcripts.speaker_label` SHALL be retained only as display fallback and SHALL NOT be written by new flows. Voiceprint recognition SHALL NOT overwrite a `'teams'` or `'user'` binding, and Teams attribution SHALL NOT overwrite a `'user'` binding.

#### Scenario: User binding wins over auto-match
- **WHEN** a cluster has `matched_by='user'` binding and recognition re-runs (e.g., after the expected-speaker list changes)
- **THEN** the system SHALL NOT overwrite the user's binding

#### Scenario: Teams binding wins over voiceprint recognition
- **WHEN** a cluster has `matched_by='teams'` binding and voiceprint recognition re-runs
- **THEN** the system SHALL NOT overwrite the Teams binding

### Requirement: Speaker display name resolution
Transcript queries SHALL resolve each transcript's display name in this order: the per-block speaker override; a cluster binding the user made (`matched_by='user'`); the row's Teams row-level match; a Teams cluster binding (`matched_by='teams'`); the row's voiceprint row-level match; a voiceprint cluster binding (`matched_by='auto'`); legacy `transcripts.speaker_label`; the formatted cluster label. The cluster label SHALL stay stored on the row unchanged. Queries SHALL also return the provenance of the resolved name (user-assigned, Teams-attributed, auto-matched, or fallback) and, for Teams-attributed and auto-matched names, the score of the level that resolved it.

#### Scenario: Joined name displayed
- **WHEN** a transcript's cluster is linked to registry speaker Alice via `meeting_speakers`
- **THEN** transcript queries SHALL return "Alice" as the display label for that transcript

#### Scenario: Block override takes precedence
- **WHEN** a transcript has a per-block speaker override to registry speaker Bob even though its cluster is linked to Alice via `meeting_speakers`
- **THEN** transcript queries SHALL return "Bob" as the display label for that transcript

#### Scenario: Row-level match takes precedence over the cluster binding
- **WHEN** a transcript has a row-level automatic match to Alex with score 0.74 and its cluster is auto-linked to Greg
- **THEN** transcript queries SHALL return "Alex" with auto provenance and the 0.74 score

#### Scenario: A user-bound cluster outranks a row-level match
- **WHEN** a transcript's cluster is linked to Alice with `matched_by='user'` and the transcript also carries a row-level automatic match to Alex
- **THEN** transcript queries SHALL return "Alice" with user provenance

#### Scenario: Row without a match resolves through its cluster
- **WHEN** a transcript carries no row-level automatic match and its cluster is auto-linked to Greg with score 0.86
- **THEN** transcript queries SHALL return "Greg" with auto provenance and the 0.86 score

#### Scenario: Legacy fallback
- **WHEN** a transcript has a legacy `speaker_label` but no `meeting_speakers` mapping, no row-level match and no per-block override
- **THEN** transcript queries SHALL return the legacy label

#### Scenario: Auto-matched name carries score
- **WHEN** a transcript's display name resolves through a `meeting_speakers` row with `matched_by='auto'` and `match_score=0.78`
- **THEN** transcript queries SHALL return the name together with 'auto' provenance and a 0.78 score

#### Scenario: User-assigned name carries user provenance
- **WHEN** a transcript's display name resolves through a `meeting_speakers` row with `matched_by='user'`
- **THEN** transcript queries SHALL return the name together with 'user' provenance and no score

#### Scenario: Teams row match outranks voiceprint evidence
- **WHEN** a transcript has a Teams row-level match to Ivan, a voiceprint row-level match to Alex, and its cluster is auto-linked to Greg
- **THEN** transcript queries SHALL return "Ivan" with Teams provenance

#### Scenario: Teams cluster binding outranks a voiceprint row match
- **WHEN** a transcript has no Teams row-level match, a voiceprint row-level match to Alex, and its cluster is bound to Ivan with `matched_by='teams'` and score 0.94
- **THEN** transcript queries SHALL return "Ivan" with Teams provenance and the 0.94 score

#### Scenario: User decisions outrank Teams
- **WHEN** a transcript has a Teams row-level match to Ivan and either a per-block override to Bob or a user-bound cluster to Bob
- **THEN** transcript queries SHALL return "Bob" with user provenance
