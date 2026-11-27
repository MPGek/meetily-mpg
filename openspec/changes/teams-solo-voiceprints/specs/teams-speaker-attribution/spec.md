## ADDED Requirements

### Requirement: Single-speaker Teams speech becomes voiceprints
When a live recording with Teams activity stops, the system SHALL enroll as a participant's voiceprints the system-channel audio that lies at least 80% inside a stretch where only that participant speaks and overlaps a system transcript row. It SHALL take at most 8 per participant and cluster, and SHALL mark them as from Teams and unverified. Enrollment-quality and duplicate rules SHALL apply. Meeting-room accounts SHALL NOT be enrolled.

#### Scenario: Solo speech enrolled
- **WHEN** a recording stops in which Teams showed only Ivan speaking over 120-180 s, and system rows with audio cover that stretch
- **THEN** up to 8 voiceprints from that stretch SHALL be added to Ivan as unverified Teams voiceprints, each with its meeting, cluster label and time range

#### Scenario: Overlap not enrolled
- **WHEN** Teams showed Ivan and Marina speaking at once over 200-204 s
- **THEN** no audio from 200-204 s SHALL be enrolled for either of them

#### Scenario: Meeting room not enrolled
- **WHEN** only the tile of "Room 5.12", marked as a meeting room, shows the speaking indicator over a stretch
- **THEN** no voiceprint SHALL be enrolled for "Room 5.12" or anyone else from that stretch

#### Scenario: Audio without a transcript row not enrolled
- **WHEN** Ivan's tile is lit over 300-306 s but no system transcript row overlaps that time
- **THEN** no audio from 300-306 s SHALL be enrolled

#### Scenario: Incoherent sample left out
- **WHEN** one of Ivan's candidate samples is far from the others, for example a cough or a voice from his room
- **THEN** that sample SHALL NOT be enrolled, as the enrollment-quality rules state

#### Scenario: One-to-one call
- **WHEN** a recorded 1:1 call with Alexander Shingel stops
- **THEN** his voiceprints SHALL be enrolled from the call as from any single-speaker stretch

### Requirement: Teams voiceprints are enrolled once, before row recognition
Teams voiceprints SHALL be enrolled only when a live recording stops, after rows are split at Teams speaker changes and before rows are named from their own audio, so rows of the same meeting can be recognized from them. Re-match, offline re-diarization and Enhance SHALL NOT enroll Teams voiceprints.

#### Scenario: Row without Teams evidence recognized from the same meeting
- **WHEN** Ivan had no voiceprint before the call, Teams showed him speaking alone for minutes, and a later system row of his has no Teams evidence because the call window was gone
- **THEN** that row SHALL be named Ivan by voice at stop, subject to the expected-speaker allowlist

#### Scenario: Re-match enrolls nothing
- **WHEN** the user re-matches a meeting recorded with Teams activity
- **THEN** no Teams voiceprint SHALL be added

#### Scenario: Rejected voiceprint does not return
- **WHEN** the user rejects one of Ivan's Teams voiceprints and later runs Enhance on that meeting
- **THEN** the rejected voiceprint SHALL NOT be enrolled again
