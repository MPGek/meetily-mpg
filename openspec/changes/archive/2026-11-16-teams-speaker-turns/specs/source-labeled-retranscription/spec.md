## ADDED Requirements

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
