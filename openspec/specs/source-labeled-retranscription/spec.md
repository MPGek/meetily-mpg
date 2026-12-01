# source-labeled-retranscription Specification

## Purpose
Source-labeled transcription for retranscribed audio with per-channel processing.

## Requirements
### Requirement: Source-labeled transcription
The system SHALL transcribe each channel's speech segments separately and label results with source_device metadata.

#### Scenario: Transcribe microphone segments
- **WHEN** VAD has identified speech segments on the left (microphone) channel
- **THEN** the system SHALL transcribe each segment using the configured transcription engine
- **AND** each resulting TranscriptSegment SHALL have `source_device` set to `"Microphone"`

#### Scenario: Transcribe system segments
- **WHEN** VAD has identified speech segments on the right (system) channel
- **THEN** the system SHALL transcribe each segment using the configured transcription engine
- **AND** each resulting TranscriptSegment SHALL have `source_device` set to `"System"`

#### Scenario: Transcribe mono segments
- **WHEN** VAD has identified speech segments on a mono audio stream
- **THEN** the system SHALL transcribe each segment
- **AND** each resulting TranscriptSegment SHALL have `source_device` set to `None`

### Requirement: Result merging and sorting
The system SHALL merge transcription results from both channels into a single chronologically sorted list.

#### Scenario: Merge stereo results
- **WHEN** both microphone and system channels have been transcribed
- **THEN** the system SHALL merge all TranscriptSegments into a single list
- **AND** the list SHALL be sorted by `audio_start_time` in ascending order

### Requirement: Cancellation support
The system SHALL support cancellation during stereo retranscription, including during per-channel VAD and transcription.

#### Scenario: Cancel during stereo retranscription
- **WHEN** a cancellation is requested during stereo retranscription
- **THEN** the system SHALL stop processing both channels
- **AND** the system SHALL return an error indicating cancellation

### Requirement: Speaker attribution survives retranscription
Retranscription SHALL NOT leave a meeting with silently discarded speaker attribution or with cluster bindings that no longer correspond to any transcript. After a successful retranscription the meeting SHALL re-establish speaker attribution and provenance for the new transcript rows: user-confirmed identities SHALL be carried forward where their time ranges overlap and/or channel-correct diarization SHALL be re-run, so that the transcript presents the same speaker names, `matched_by` provenance, and match scores as a meeting that was diarized correctly. A user-confirmed (`matched_by='user'`) identity SHALL NOT be lost by retranscription.

#### Scenario: Retranscription of a meeting with confirmed speakers
- **WHEN** retranscription completes for a meeting whose transcripts had user-confirmed speaker identities
- **THEN** the new transcript rows SHALL display those identities for the overlapping time ranges with user provenance, without the user re-assigning them

#### Scenario: Retranscription leaves no stale bindings
- **WHEN** retranscription completes and re-analysis has not yet run
- **THEN** the meeting SHALL NOT present cluster bindings whose labels no longer map to any transcript as if they applied to the new rows, and the user-visible labels, confidence values, and confirmation affordances SHALL be consistent with the attribution actually recorded

### Requirement: Retranscription records the decoded duration
When retranscription completes, the meeting's metadata SHALL record the audio duration decoded during that retranscription, replacing any previously stored duration. All other existing metadata fields SHALL be preserved, apart from those that retranscription already resets.

#### Scenario: Stale duration is corrected
- **WHEN** a meeting's existing metadata stores a duration that differs from the duration decoded during retranscription (for example, half the real length from an earlier HE-AAC import)
- **THEN** after retranscription completes, the stored duration SHALL equal the newly decoded duration

#### Scenario: Unrelated metadata survives
- **WHEN** retranscription updates an existing metadata file that contains fields such as the meeting id, audio file name, or summary language
- **THEN** those fields SHALL keep their previous values

#### Scenario: No existing metadata
- **WHEN** retranscription completes for a meeting folder without a metadata file
- **THEN** the newly written metadata SHALL contain the decoded duration

### Requirement: Retranscribed rows carry word-level tokens
Retranscription SHALL store with each new transcript row the word-level tokens (text, start, end on the recording clock) that the transcription engine emits for that segment, for both Whisper and Parakeet, so that the speaker analysis after retranscription can split rows at word boundaries. A segment for which the engine returns no tokens SHALL be stored without tokens.

#### Scenario: Tokens on the recording clock
- **WHEN** a system segment from 300.0 s to 312.0 s is retranscribed and the engine reports a word at 1.2-1.6 s within the segment
- **THEN** the stored row's tokens SHALL hold that word at about 301.2-301.6 s

#### Scenario: Speaker analysis after Enhance splits rows
- **WHEN** Enhance finishes and the automatic speaker analysis finds a row whose words span two speakers
- **THEN** the row SHALL be split at a word boundary, as for a recorded meeting

#### Scenario: Engine without tokens
- **WHEN** the engine returns text but no tokens for a segment
- **THEN** the row SHALL be stored with its text and without tokens, and SHALL be named by segment-level matching only
