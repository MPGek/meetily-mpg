## ADDED Requirements

### Requirement: System rows are split at Teams speaker changes
When a meeting with Teams activity is persisted, re-matched or re-diarized, a system-channel row whose words span a change in the set of speaking participants SHALL be split into one row per stretch. Each piece SHALL hold whole words only. A stretch shorter than 1.0 s SHALL stay with its neighbouring piece. Rows without word timings, rows with a user override and microphone rows SHALL NOT be split.

#### Scenario: Row cut between two speakers
- **WHEN** a system row spans 100-112 s with word timings, Teams shows only Ivan speaking over 100-106 s and only Marina over 106-112 s
- **THEN** the row SHALL become two rows, the first holding the words before about 106 s and the second the rest, together keeping all the original words in order

#### Scenario: Cut falls between words
- **WHEN** the Teams speaker change falls inside a word that runs from 105.8 s to 106.3 s
- **THEN** that word SHALL be kept whole in one of the two pieces

#### Scenario: Short flicker not split
- **WHEN** Teams shows Marina speaking for 0.6 s in the middle of Ivan's 10 s row
- **THEN** the row SHALL NOT be split

#### Scenario: User-owned row kept whole
- **WHEN** the user assigned a speaker to a single system row and that row spans a Teams speaker change
- **THEN** the row SHALL NOT be split

#### Scenario: Splitting is stable
- **WHEN** re-match runs on a meeting whose rows were already split at Teams speaker changes
- **THEN** no row SHALL be split again

### Requirement: Single-speaker stretches are named from Teams only
A system-channel row in which exactly one participant speaks SHALL be named from Teams without voiceprint matching deciding its name, unless that participant is a meeting-room account.

#### Scenario: Teams outranks a disagreeing voiceprint
- **WHEN** a split row lies entirely in Ivan's single-speaker stretch and its own audio best matches "Alex Shingel"
- **THEN** the row SHALL display "Ivan Auchynnikau" with Teams provenance

### Requirement: Overlap stretches are named among the speaking participants
For a system row in which two or more participants speak at once, the system SHALL choose the name by voiceprint only among those participants. It SHALL compare the row's own audio with each candidate's registry voiceprints and with that candidate's single-speaker audio from the same meeting. The best candidate SHALL name the row with Teams provenance only when it leads the next one by a clear margin; otherwise the row SHALL resolve as it does without Teams activity.

#### Scenario: Overlap resolved to one of the two
- **WHEN** Teams shows both Ivan and Marina speaking over a row, and the row's audio matches Marina's audio from earlier in the meeting much better than Ivan's
- **THEN** the row SHALL display "Marina" with Teams provenance

#### Scenario: Only in-meeting audio available
- **WHEN** neither Ivan nor Marina has a registry voiceprint but both spoke alone earlier in the meeting
- **THEN** the overlap row SHALL be decided from that earlier single-speaker audio

#### Scenario: No clear winner
- **WHEN** the row's audio scores Ivan and Marina within the margin of each other, or no audio of either is available
- **THEN** the row SHALL get no Teams name and SHALL resolve as it does without Teams activity

#### Scenario: Others are never chosen
- **WHEN** Teams shows Ivan and Marina speaking over a row whose audio best matches "Alex Shingel" in the registry
- **THEN** the row SHALL NOT be named "Alex Shingel" from this rule

### Requirement: Overlap rows show the number of speakers
A system row in which Teams showed two or more participants speaking at once SHALL store that count and SHALL show it next to the speaker name, so the user can see that several people spoke there.

#### Scenario: Count shown
- **WHEN** a row lies in a stretch where Teams showed two participants speaking
- **THEN** the row SHALL display an indicator that two people were speaking

#### Scenario: Single-speaker rows show nothing
- **WHEN** a row lies in a single-speaker stretch
- **THEN** no speaker-count indicator SHALL be shown

### Requirement: A registry speaker can be marked as a meeting room
The user SHALL be able to mark a registry speaker as a meeting room, and unmark it, before a meeting from the voiceprint browser and after a meeting from the speaker menu of a block that shows that speaker. The mark SHALL apply to every meeting. Marking or unmarking from a meeting SHALL re-derive that meeting's Teams names at once.

#### Scenario: Marked ahead of a meeting
- **WHEN** the user marks "Room 5.12" as a meeting room in the voiceprint browser and then records a call in which the room account speaks
- **THEN** the recording SHALL treat "Room 5.12" as a meeting room

#### Scenario: Marked after a meeting
- **WHEN** a finished meeting shows "Room 5.12 (Teams)" on several blocks and the user marks it as a meeting room from one block's speaker menu
- **THEN** the meeting's blocks from the room account SHALL be renamed by the room rules without a manual re-match

#### Scenario: Unmarked
- **WHEN** the user unmarks "Room 5.12"
- **THEN** that meeting's room speech SHALL be named from Teams again

### Requirement: Meeting-room speech is named by voiceprint
Speech that Teams attributes to a meeting-room account SHALL be named by voiceprint as if Teams were not observed. Only when no voiceprint matches a row SHALL the row show the room's name with Teams provenance. A room account SHALL NOT bind a cluster, SHALL NOT be a candidate for overlap stretches, and its audio SHALL NOT serve as any candidate's single-speaker audio.

#### Scenario: Person in the room recognized
- **WHEN** a row lies in the room account's speaking stretch and its audio matches the registry voiceprint of "Olga"
- **THEN** the row SHALL display "Olga" by voiceprint

#### Scenario: Unknown person in the room
- **WHEN** a row lies in the room account's speaking stretch and no voiceprint matches
- **THEN** the row SHALL display the room's name with Teams provenance

#### Scenario: Overlap with a room
- **WHEN** Teams shows the room account and Ivan speaking over a row
- **THEN** the row SHALL be named by voiceprint as if Teams were not observed

## MODIFIED Requirements

### Requirement: Live system-channel turns carry the Teams speaker
During a recording with Teams activity, a live system-channel speaker turn SHALL display the mapped Teams participant's name, with Teams provenance, when exactly one participant other than the local user shows the speaking indicator for at least half of the turn after the display lag is compensated and that participant is not marked as a meeting room. Otherwise the turn SHALL be named as it would be without Teams activity.

#### Scenario: Single speaker named live
- **WHEN** a live system-channel turn spans 120-128 s and only Ivan's tile shows the speaking indicator over that span
- **THEN** the turn SHALL display "Ivan Auchynnikau" with Teams provenance, even if a voiceprint recognized "Alex Shingel"

#### Scenario: Two speakers leave the live name unchanged
- **WHEN** both Alexander's and Ivan's tiles show the speaking indicator for most of a live turn
- **THEN** the turn SHALL keep the name it would have without Teams activity

#### Scenario: Microphone turns unaffected
- **WHEN** a live microphone-channel turn overlaps a remote participant's speaking interval
- **THEN** the microphone turn's name SHALL NOT come from Teams activity

#### Scenario: Meeting-room account keeps the voiceprint name live
- **WHEN** "Room 5.12" is marked as a meeting room and only its tile shows the speaking indicator over a live turn
- **THEN** the turn SHALL keep the name it would have without Teams activity

### Requirement: Teams names transcript rows at stop time
When a recording with Teams activity is persisted, after rows are split at Teams speaker changes, each system-channel transcript row SHALL be given a Teams row-level match when one mapped participant other than the local user shows the speaking indicator for at least half of the row (after lag compensation) and no other participant does. If several participants qualify, only those unmuted during the row SHALL count. A row where two or more participants still qualify SHALL be named by the overlap rule. A participant marked as a meeting room SHALL be handled by the meeting-room rule. Other rows SHALL get no Teams row-level match.

#### Scenario: Row named from the speaking tile
- **WHEN** a system row spans 132.0-147.3 s and Ivan's tile shows the speaking indicator for 94% of it
- **THEN** the row SHALL carry a Teams row-level match to Ivan

#### Scenario: Muted participant does not compete
- **WHEN** two tiles show the speaking indicator over a row but one of those participants is muted throughout the row
- **THEN** the row SHALL carry a Teams row-level match to the unmuted participant

#### Scenario: Row without Teams evidence
- **WHEN** no tile shows the speaking indicator for at least half of a system row
- **THEN** the row SHALL carry no Teams row-level match and SHALL resolve its name as it does today

### Requirement: Teams binds system-channel clusters at stop time
When a recording with Teams activity is persisted, a system-channel cluster SHALL be bound to a participant with `matched_by='teams'` when that participant accounts for at least 60% of the cluster's Teams-attributed speech and at least 5 seconds of it, and that participant is not marked as a meeting room. The binding's score SHALL be that share. A Teams binding SHALL replace a voiceprint `auto` binding and SHALL NOT replace a `user` binding.

#### Scenario: Cluster bound to the dominant participant
- **WHEN** cluster SPEAKER_30 has 18 s of Teams-attributed speech, 17 s of it Ivan's, and is auto-bound to "Alex Shingel" by voiceprint
- **THEN** SPEAKER_30 SHALL be bound to Ivan with `matched_by='teams'` and score about 0.94

#### Scenario: Mixed cluster stays as it was
- **WHEN** no participant reaches 60% of a cluster's Teams-attributed speech
- **THEN** the cluster's existing binding, if any, SHALL stay unchanged

#### Scenario: User binding preserved
- **WHEN** the user bound a cluster to "Greg" during the recording and Teams attributes the cluster to Ivan
- **THEN** the cluster SHALL stay bound to Greg with `matched_by='user'`

#### Scenario: Meeting room never binds a cluster
- **WHEN** all of a cluster's Teams-attributed speech belongs to "Room 5.12", which is marked as a meeting room
- **THEN** the cluster SHALL get no Teams binding and SHALL keep its voiceprint binding, if any

### Requirement: Teams results survive re-match and offline re-diarization
Re-match and offline diarization of a meeting with stored Teams activity SHALL split rows at Teams speaker changes and recompute the meeting's Teams row-level matches, overlap names, speaker counts and Teams cluster bindings from that stored activity for the current rows and clusters, under the current meeting-room marks. An overlap row whose stored audio no longer covers it SHALL keep its previous overlap name. A voiceprint re-match SHALL NOT overwrite a Teams binding. User bindings and per-block overrides SHALL be preserved.

#### Scenario: Offline re-diarization keeps Teams names
- **WHEN** a meeting recorded with Teams activity is diarized offline, producing new clusters
- **THEN** the new system clusters and rows SHALL be named from the stored Teams activity by the same rules as at stop time

#### Scenario: Voiceprint re-match leaves Teams binding
- **WHEN** the user changes the expected speakers and triggers re-match on a meeting whose cluster is bound with `matched_by='teams'`
- **THEN** that Teams binding SHALL remain

#### Scenario: Meeting without Teams activity
- **WHEN** a meeting has no stored Teams activity
- **THEN** re-match and offline diarization SHALL behave exactly as they do without this capability

#### Scenario: Overlap name kept without stored audio
- **WHEN** an overlap row was named "Marina" at stop time and re-match finds no stored embedding covering that row
- **THEN** the row SHALL keep "Marina"
