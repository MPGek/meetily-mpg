## MODIFIED Requirements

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

## ADDED Requirements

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
