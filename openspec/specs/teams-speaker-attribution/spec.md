# teams-speaker-attribution Specification

## Purpose
Names the remote speakers on a recording's system channel from what the Microsoft Teams desktop client shows during the call: which participant tile carries the "speaking" indicator and who is unmuted. This covers people who have no voiceprint yet.

## Requirements
### Requirement: Opt-in Teams observation setting
The system SHALL provide a user setting, off by default and offered only on Windows, that enables observing the Microsoft Teams desktop call window during recordings. The setting SHALL take effect at the next recording start. With the setting off, the system SHALL NOT read the Teams window in any way.

#### Scenario: Default is off
- **WHEN** a user who never changed the setting starts a recording while in a Teams call
- **THEN** the system SHALL NOT read the Teams window, and speaker naming SHALL behave exactly as it does without this capability

#### Scenario: Not offered off Windows
- **WHEN** the app runs on macOS or Linux
- **THEN** the setting SHALL NOT be shown, and no Teams observation SHALL run

#### Scenario: Change applies at next start
- **WHEN** the user turns the setting on during a recording
- **THEN** the running recording SHALL NOT start observing Teams, and the next recording SHALL

### Requirement: Teams call activity is observed during a recording
With the setting on, for the duration of a recording the system SHALL locate the Teams desktop call window and record, on the recording's own clock, when each participant's tile shows the speaking indicator and when each participant is muted or unmuted. Observation SHALL find participant tiles and names in any interface language of the new Teams when the call has two or more remote participants, and in English and Russian also with one; mute states and the local user's tile SHALL be recognised in English and Russian. Observation SHALL work while the call window is covered by other windows or minimised, and SHALL pause only while no Teams call window exists. A failure to start the accessibility interface SHALL NOT end observation for the recording; the system SHALL keep trying while the recording runs.

#### Scenario: Speaking tile recorded
- **WHEN** participant Ivan's tile shows the speaking indicator from recording time 120.0 s to 135.0 s
- **THEN** the recording's activity timeline SHALL hold a speaking interval for "Ivan" covering approximately 120-135 s

#### Scenario: Covered window still observed
- **WHEN** another application's window fully covers the Teams call window while Ivan speaks
- **THEN** Ivan's speaking interval SHALL still be recorded

#### Scenario: Minimised windows still observed
- **WHEN** every Teams window, including the compact meeting view, is minimised while Ivan speaks
- **THEN** Ivan's speaking interval SHALL still be recorded

#### Scenario: No call window yields no activity
- **WHEN** the Teams call ends or Teams is closed part way through the recording
- **THEN** that part SHALL have no speaking intervals for any participant, and the recording SHALL continue normally

#### Scenario: Mute changes recorded
- **WHEN** participant Marina unmutes at 300 s and mutes again at 310 s
- **THEN** the timeline SHALL hold an unmuted interval for "Marina" covering approximately 300-310 s

#### Scenario: Russian Teams interface
- **WHEN** Teams shows its interface in Russian and participant Иван Иванов is muted while the local user is unmuted
- **THEN** Иван Иванов SHALL be observed as a muted remote participant, and the local user's tile SHALL be recognised as the local user's and excluded from naming system speech

#### Scenario: Interface in another language
- **WHEN** Teams shows its interface in German and the call has three remote participants, one listed as "Müller, Hans"
- **THEN** all three SHALL be observed as participants, the speaking indicator SHALL be recorded for each, and the one listed as "Müller, Hans" SHALL be named "Hans Müller"

#### Scenario: Lone participant in an unknown language
- **WHEN** Teams shows its interface in a language other than English and Russian, the call is a meeting with a single remote participant, and that participant's camera is on
- **THEN** no participant SHALL be observed, and naming SHALL behave as without Teams activity

#### Scenario: Accessibility interface fails to start
- **WHEN** the first attempt to start the accessibility interface fails at recording start and a later attempt succeeds
- **THEN** observation SHALL begin with that later attempt, and the activity from then on SHALL be recorded as usual

### Requirement: Speaking state is read from the accessibility tree
The system SHALL read which participant tiles show the speaking indicator from the Teams window's UI Automation tree, not from its pixels, so the result does not depend on the window being visible, on the theme or on the accent colour. When Teams stops exposing the indicator there, the system SHALL record no speaking intervals and SHALL report that in its session log. A 1:1 call, which exposes no speaking indicator, is observed as its own requirement states instead.

#### Scenario: Theme does not matter
- **WHEN** Teams uses a dark theme or a different accent colour
- **THEN** speaking intervals SHALL be recorded the same way

#### Scenario: Indicator no longer exposed
- **WHEN** a Teams update stops exposing the speaking indicator in a meeting while tiles and mute states are still found
- **THEN** the recording SHALL have unmuted intervals but no speaking intervals, names SHALL come from voiceprints as without this capability, and the session log SHALL show zero speaking intervals

### Requirement: The local user's own tile never names system speech
The system SHALL exclude the local user's own Teams tile from the activity used for naming system-channel speech, because the local user is captured on the microphone channel.

#### Scenario: Own tile ignored
- **WHEN** the local user's tile shows an unmuted state while a remote participant speaks
- **THEN** no system-channel turn, row or cluster SHALL be named after the local user from Teams activity

### Requirement: Teams activity is reduced to names and time intervals
Observation SHALL NOT capture the Teams window's pixels. The system SHALL persist, per meeting, only participant display names and time information (speaking, unmuted) so the activity can be used again after the recording. It SHALL keep it both in the database and in an activity file in the meeting folder. The file SHALL hold every observed change of a participant's speaking and mute state and every period without a call window, so the intervals can be derived again exactly.

#### Scenario: No images on disk
- **WHEN** a recording with Teams observation enabled finishes
- **THEN** the meeting folder and database SHALL contain no image or pixel data from the Teams window, and SHALL contain the activity intervals

#### Scenario: Activity file written at stop
- **WHEN** a recording with Teams activity is persisted
- **THEN** the meeting folder SHALL hold an activity file listing, on the recording clock, each participant's speaking and mute changes and the periods without a call window, and the intervals derived from it SHALL equal those stored in the database

### Requirement: Teams display names map to registry speakers
The system SHALL map a Teams participant to a registry speaker by the full display name, case-insensitively, after removing Teams decorations that are not part of the name (such as an "External" or "External unfamiliar" suffix). A "Lastname, Firstname" name SHALL be shown as "Firstname Lastname", and SHALL match a registry speaker stored in either order. When none matches, the system SHALL create one. Teams names SHALL NOT be restricted by the expected-speaker allowlist.

#### Scenario: Lastname-first name shown first-name first
- **WHEN** Teams shows a participant as "Piskun, Gregory" and no registry speaker has either "Gregory Piskun" or "Piskun, Gregory"
- **THEN** a registry speaker "Gregory Piskun" SHALL be created, and the participant's rows SHALL display "Gregory Piskun"

#### Scenario: Lastname-first name reuses an existing speaker
- **WHEN** Teams shows "Piskun, Gregory" and the registry holds "piskun, gregory"
- **THEN** the participant SHALL map to that existing registry speaker and no new speaker SHALL be created

#### Scenario: Decoration stripped
- **WHEN** Teams shows a participant as "Pavel Krylatov External unfamiliar" and the registry holds "Pavel Krylatov"
- **THEN** the participant SHALL map to the registry speaker "Pavel Krylatov"

#### Scenario: Unknown participant created
- **WHEN** Teams shows "Ivan Auchynnikau" and no registry speaker has that name
- **THEN** a registry speaker "Ivan Auchynnikau" SHALL be created and used for that participant

#### Scenario: Allowlist does not hide Teams names
- **WHEN** the meeting's expected speakers do not include "Ivan Auchynnikau" and Teams shows Ivan speaking
- **THEN** Ivan SHALL still be eligible to name system-channel speech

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

### Requirement: System rows are split at Teams speaker changes
When a meeting with Teams activity is persisted, re-matched or re-diarized, a system-channel row whose words span a change of speaker SHALL be split there, one row per speaker, whole words only. Stretches under 1.0 s SHALL join a neighbour. Rows without word timings, user-overridden rows and microphone rows SHALL NOT be split.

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

### Requirement: Split points follow Teams' late indicator
Words under several lit tiles SHALL go to whoever speaks alone right after them, else to whoever spoke alone right before. Because Teams lights a new speaker late and never early, each cut SHALL move back to the longest pause of at least 0.2 s within 2 s before the new indicator. The row start SHALL count as such a pause only when the row's first speaker was already lit before the row began.

#### Scenario: Indicator held over a handover
- **WHEN** Teams shows Ivan alone over 100-106 s, both Ivan and Marina over 106-107.5 s while Ivan's indicator fades, and Marina alone over 107.5-112 s
- **THEN** the row SHALL become two rows, Ivan's up to 106 s and Marina's from 106 s, with no separate row for the overlap

#### Scenario: Late indicator after a pause
- **WHEN** Alexander's row ends at 639.0 s, the next row starts at 639.5 s, Alexander's indicator stays lit until 642.1 s and Krystsina's comes on only at 640.5 s
- **THEN** the second row SHALL NOT be split and SHALL be named Krystsina

#### Scenario: A speaker lit within the row keeps the start
- **WHEN** a row starts at 900.5 s with Artsiom lit only from 900.5 s and Alexander lit from 901.9 s
- **THEN** the words before about 901.9 s SHALL stay Artsiom's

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

### Requirement: Teams activity is restored from the meeting folder
When a meeting's Teams names are derived (at stop, re-match, offline diarization or the speaker analysis after Enhance) and the database holds no Teams activity for it, the system SHALL load the activity from the meeting folder's activity file, store it in the database and name the meeting from it. A meeting whose database activity has no file yet SHALL get the file written from the stored intervals.

#### Scenario: Database lost, folder kept
- **WHEN** a meeting folder recorded with Teams activity is opened in an app whose database has no activity for that meeting, and the user runs Enhance
- **THEN** after the speaker analysis the system rows SHALL carry the same Teams names as before

#### Scenario: Enhance keeps Teams names
- **WHEN** the user runs Enhance on a meeting recorded with Teams activity
- **THEN** the new rows SHALL be split and named from Teams by the same rules as at stop time

#### Scenario: Older meeting gets its file
- **WHEN** a meeting recorded before this change has Teams activity in the database but no activity file, and the user runs re-match
- **THEN** the meeting folder SHALL then hold an activity file with that meeting's intervals

#### Scenario: Unreadable file
- **WHEN** the activity file is corrupt or of an unknown version
- **THEN** the meeting SHALL be named as without Teams activity, and the session log SHALL say why

### Requirement: The session log explains missing Teams names
With the setting on, the Teams session log SHALL show for every recording whether observation ran, and if not, why. It SHALL name the step at which the accessibility interface failed to start and the attempt at which it started. While observation runs, the log SHALL record each change in what was found: no Teams call window, a window without recognised participant tiles (with samples of the unrecognised entries), or the participants found. It SHALL show how the first tiles of a recording were read, and SHALL record when the first speaking indicator is seen.

#### Scenario: Observation not started
- **WHEN** the setting is on and a recording starts without live diarization or without a system audio device
- **THEN** the log SHALL say the recording runs without Teams observation and name the reason

#### Scenario: No Teams call window
- **WHEN** observation runs and no Teams call window exists
- **THEN** the log SHALL show zero Teams call windows, and any other windows whose title mentions Teams

#### Scenario: Window without recognised tiles
- **WHEN** the Teams call window is found but none of its entries are read as participant tiles, for example in a Teams with a non-English interface
- **THEN** the log SHALL show the window, zero tiles and samples of the entries that were not read as tiles

#### Scenario: Participants and speaking seen
- **WHEN** observation finds participant tiles and later a speaking indicator
- **THEN** the log SHALL list the participants, each later change of that list, and the first speaker seen with the recording time

#### Scenario: Tile reading shown
- **WHEN** observation reads a participant tile it has not read before in this recording, among the first 20 such tiles
- **THEN** the log SHALL show the tile's full accessibility name and the name, local-user flag and mute state read from it

#### Scenario: Start failure explained
- **WHEN** the accessibility interface fails to start
- **THEN** the log SHALL name the failing step and the error, and later the attempt at which it started, or that it never did before the recording stopped

### Requirement: A 1:1 call names system speech after the other person
A Teams 1:1 call is a call whose window is titled with the other person's name and which shows exactly one remote participant, that person. The system SHALL observe that participant with their camera on or off. It SHALL record them as speaking for as long as the call window shows them, because all system-channel speech in a 1:1 call is theirs. Every naming rule SHALL treat this as that participant showing the speaking indicator.

#### Scenario: Camera off
- **WHEN** a 1:1 call with Ivan Auchynnikau is recorded while his camera is off
- **THEN** Ivan Auchynnikau SHALL be observed as the remote participant, and system rows SHALL be named "Ivan Auchynnikau" as from a speaking tile

#### Scenario: Camera on
- **WHEN** a 1:1 call with Alexander Shingel is recorded while his camera is on
- **THEN** Alexander Shingel SHALL be recorded as speaking throughout the call, although Teams shows no speaking indicator

#### Scenario: Lastname-first title
- **WHEN** the 1:1 call window is titled "Piskun, Gregory | ..." and the camera is off
- **THEN** the participant SHALL be observed and named "Gregory Piskun"

#### Scenario: Meeting with one remote participant
- **WHEN** a scheduled meeting whose title is not a participant's name has exactly one remote participant
- **THEN** that participant's speaking SHALL follow the speaking indicator as in any meeting

#### Scenario: Session log
- **WHEN** a 1:1 call is found
- **THEN** the session log's scan line SHALL say that all system audio is the other person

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
