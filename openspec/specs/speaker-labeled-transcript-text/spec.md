# speaker-labeled-transcript-text Specification

## Purpose
Defines how stored or live transcript rows become plain text for people (clipboard copy) and for the summary LLM, so the text shows who said what and how sure the speaker attribution is.

## Requirements
### Requirement: One text format for copy and summary input
Copying a meeting's transcript, copying the live transcript during recording, and building the summary's transcript input SHALL all produce the transcript body in the same speaker-labeled format. Headers and other surrounding text SHALL stay specific to each call site.

#### Scenario: Copy and summary input share the body
- **WHEN** the user copies a saved meeting's transcript and then generates its summary
- **THEN** the transcript body in the clipboard and the transcript body sent to the summary are the same text

### Requirement: Rows are ordered by recording time
Transcript rows SHALL be ordered by their recording-relative start time, so that microphone and system rows interleave as they were spoken. Rows without a start time SHALL keep their original relative order.

#### Scenario: Channels interleave by time
- **WHEN** a system row starts at 12 s, a microphone row at 15 s, and another system row at 20 s
- **THEN** the text lists them in that order regardless of their sequence ids

### Requirement: Consecutive rows of one speaker form a single turn
Consecutive rows that carry the same label, with the same confirmation state, SHALL be merged into one turn: one line made of the first row's `[MM:SS]` start time, the label, a colon, and the rows' texts joined by spaces. A change of label or confirmation state SHALL start a new turn.

#### Scenario: Three short rows of one speaker
- **WHEN** three consecutive rows are all from the user-confirmed speaker "Anna", starting at 31 s, 34 s and 38 s
- **THEN** the text contains one line `[00:31] Anna: <text1> <text2> <text3>`

#### Scenario: Confirmed and unconfirmed rows do not merge
- **WHEN** a row user-confirmed as "Anna" is followed by a row auto-matched to "Anna"
- **THEN** they form two turns, `Anna:` and then `Anna (?):`

### Requirement: Speaker label precedence
Each row's label SHALL be chosen in this order:
1. A user-confirmed name, shown plain.
2. An automatically matched name, shown with the ` (?)` suffix.
3. For a microphone row with no name, `Me`.
4. For a system row with no name, its diarization cluster label as the transcript view shows it (e.g. `Speaker 2`), or `Others` without diarization.

#### Scenario: Auto-matched name is marked uncertain
- **WHEN** a system row's speaker name "Boris" came from automatic voice matching
- **THEN** its turn is labeled `Boris (?)`

#### Scenario: Unnamed microphone row
- **WHEN** a microphone row has no confirmed or matched name
- **THEN** its turn is labeled `Me`

#### Scenario: Unnamed system row with diarization
- **WHEN** a system row has no name and belongs to the second system cluster
- **THEN** its turn is labeled `Speaker 2`

#### Scenario: System row without diarization
- **WHEN** a system row has no name and no speaker cluster
- **THEN** its turn is labeled `Others`

### Requirement: Shared microphone is marked uncertain
When the transcript contains rows from more than one microphone speaker cluster, unnamed microphone rows SHALL be labeled `Me (?)` instead of `Me`, because the microphone may be shared by several people.

#### Scenario: Meeting room microphone
- **WHEN** microphone rows belong to two different microphone clusters and none is named
- **THEN** every unnamed microphone turn is labeled `Me (?)`

### Requirement: Named microphone turns carry the channel marker
A microphone row whose label is a confirmed or auto-matched name SHALL have ` [mic]` appended after any ` (?)` suffix, so a name does not hide that the speaker is on the recording owner's side. Unnamed microphone rows (`Me`, `Me (?)`) and system rows SHALL NOT get the marker.

#### Scenario: Confirmed name on the microphone
- **WHEN** a microphone row is user-confirmed as "Vasiliy"
- **THEN** its turn is labeled `Vasiliy [mic]`

#### Scenario: Auto-matched name on the microphone
- **WHEN** a microphone row's name "Anna" came from automatic voice matching
- **THEN** its turn is labeled `Anna (?) [mic]`

#### Scenario: Named system row has no marker
- **WHEN** a system row is user-confirmed as "Anna"
- **THEN** its turn is labeled `Anna`

#### Scenario: Same name on both channels does not merge
- **WHEN** a system row confirmed as "Anna" is followed by a microphone row confirmed as "Anna"
- **THEN** they form two turns, `Anna:` and then `Anna [mic]:`

### Requirement: Legacy rows stay unlabeled
A row with no source device and no confirmed or matched name SHALL have no label. Its line SHALL be `[MM:SS] text`, as before this change. A row with no recording-relative start time SHALL use its wall-clock timestamp, as the copy output does today.

#### Scenario: Meeting recorded before source labeling
- **WHEN** a meeting's rows have no source device and no speaker name
- **THEN** each line is `[MM:SS] text` with no label
