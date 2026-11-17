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
- **WHEN** Teams shows its interface in a language other than English and Russian and the call has a single remote participant
- **THEN** no participant SHALL be observed, and naming SHALL behave as without Teams activity

#### Scenario: Accessibility interface fails to start
- **WHEN** the first attempt to start the accessibility interface fails at recording start and a later attempt succeeds
- **THEN** observation SHALL begin with that later attempt, and the activity from then on SHALL be recorded as usual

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
