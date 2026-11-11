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
With the setting on, for the duration of a recording the system SHALL locate the Teams desktop call window and record, on the recording's own clock, when each participant's tile shows the speaking indicator and when each participant is muted or unmuted. Observation SHALL work while the call window is covered by other windows or minimised, and SHALL pause only while no Teams call window exists.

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

### Requirement: Speaking state is read from the accessibility tree
The system SHALL read which participant tiles show the speaking indicator from the Teams window's UI Automation tree, not from its pixels, so the result does not depend on the window being visible, on the theme or on the accent colour. When Teams stops exposing the indicator there, the system SHALL record no speaking intervals and SHALL report that in its session log.

#### Scenario: Theme does not matter
- **WHEN** Teams uses a dark theme or a different accent colour
- **THEN** speaking intervals SHALL be recorded the same way

#### Scenario: Indicator no longer exposed
- **WHEN** a Teams update stops exposing the speaking indicator while tiles and mute states are still found
- **THEN** the recording SHALL have unmuted intervals but no speaking intervals, names SHALL come from voiceprints as without this capability, and the session log SHALL show zero speaking intervals

### Requirement: The local user's own tile never names system speech
The system SHALL exclude the local user's own Teams tile from the activity used for naming system-channel speech, because the local user is captured on the microphone channel.

#### Scenario: Own tile ignored
- **WHEN** the local user's tile shows an unmuted state while a remote participant speaks
- **THEN** no system-channel turn, row or cluster SHALL be named after the local user from Teams activity

### Requirement: Teams activity is reduced to names and time intervals
Observation SHALL NOT capture the Teams window's pixels. The system SHALL persist, per meeting, only participant display names and time intervals (speaking, unmuted) so the activity can be used again after the recording.

#### Scenario: No images on disk
- **WHEN** a recording with Teams observation enabled finishes
- **THEN** the meeting folder and database SHALL contain no image or pixel data from the Teams window, and SHALL contain the activity intervals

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
During a recording with Teams activity, a live system-channel speaker turn SHALL display the mapped Teams participant's name, with Teams provenance, when exactly one participant other than the local user shows the speaking indicator for at least half of the turn after the display lag is compensated. Otherwise the turn SHALL be named as it would be without Teams activity.

#### Scenario: Single speaker named live
- **WHEN** a live system-channel turn spans 120-128 s and only Ivan's tile shows the speaking indicator over that span
- **THEN** the turn SHALL display "Ivan Auchynnikau" with Teams provenance, even if a voiceprint recognized "Alex Shingel"

#### Scenario: Two speakers leave the live name unchanged
- **WHEN** both Alexander's and Ivan's tiles show the speaking indicator for most of a live turn
- **THEN** the turn SHALL keep the name it would have without Teams activity

#### Scenario: Microphone turns unaffected
- **WHEN** a live microphone-channel turn overlaps a remote participant's speaking interval
- **THEN** the microphone turn's name SHALL NOT come from Teams activity

### Requirement: Teams names transcript rows at stop time
When a recording with Teams activity is persisted, each system-channel transcript row SHALL be given a Teams row-level match when one mapped participant other than the local user shows the speaking indicator for at least half of the row (after lag compensation) and no other participant does. If several participants qualify, only those unmuted during the row SHALL count. Other rows SHALL get no Teams row-level match.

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
When a recording with Teams activity is persisted, a system-channel cluster SHALL be bound to a participant with `matched_by='teams'` when that participant accounts for at least 60% of the cluster's Teams-attributed speech and at least 5 seconds of it. The binding's score SHALL be that share. A Teams binding SHALL replace a voiceprint `auto` binding and SHALL NOT replace a `user` binding.

#### Scenario: Cluster bound to the dominant participant
- **WHEN** cluster SPEAKER_30 has 18 s of Teams-attributed speech, 17 s of it Ivan's, and is auto-bound to "Alex Shingel" by voiceprint
- **THEN** SPEAKER_30 SHALL be bound to Ivan with `matched_by='teams'` and score about 0.94

#### Scenario: Mixed cluster stays as it was
- **WHEN** no participant reaches 60% of a cluster's Teams-attributed speech
- **THEN** the cluster's existing binding, if any, SHALL stay unchanged

#### Scenario: User binding preserved
- **WHEN** the user bound a cluster to "Greg" during the recording and Teams attributes the cluster to Ivan
- **THEN** the cluster SHALL stay bound to Greg with `matched_by='user'`

### Requirement: Teams results survive re-match and offline re-diarization
Re-match and offline diarization of a meeting with stored Teams activity SHALL recompute the meeting's Teams row-level matches and Teams cluster bindings from that stored activity for the current rows and clusters. A voiceprint re-match SHALL NOT overwrite a Teams binding. User bindings and per-block overrides SHALL be preserved.

#### Scenario: Offline re-diarization keeps Teams names
- **WHEN** a meeting recorded with Teams activity is diarized offline, producing new clusters
- **THEN** the new system clusters and rows SHALL be named from the stored Teams activity by the same rules as at stop time

#### Scenario: Voiceprint re-match leaves Teams binding
- **WHEN** the user changes the expected speakers and triggers re-match on a meeting whose cluster is bound with `matched_by='teams'`
- **THEN** that Teams binding SHALL remain

#### Scenario: Meeting without Teams activity
- **WHEN** a meeting has no stored Teams activity
- **THEN** re-match and offline diarization SHALL behave exactly as they do without this capability
