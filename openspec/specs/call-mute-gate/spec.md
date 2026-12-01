# call-mute-gate Specification

## Purpose

Keeps Meetily from recording the user's microphone while the user is muted in a call, so speech the user chose not to share stays out of the recording, the transcript, speaker matching and the summary.

## Requirements

### Requirement: Follow the call mute state
While a recording runs on Windows with the gate enabled, the system SHALL follow the mute state that the operating system's taskbar call control shows for the active call, together with the name of the calling app. The state SHALL be one of muted, unmuted or unknown, and a change SHALL be picked up within 200 ms of the control showing it.

#### Scenario: Muting in the call
- **WHEN** the user mutes themself in a Teams call during a recording and the taskbar control shows "Microphone Muted: Microsoft Teams"
- **THEN** within 200 ms the system's mute state is muted with the app "Microsoft Teams"

#### Scenario: Unmuting in the call
- **WHEN** the user unmutes in the call, by the call's own button, the taskbar control or Win+Alt+K
- **THEN** within 200 ms the system's mute state is unmuted

#### Scenario: Call starts or ends during the recording
- **WHEN** the taskbar call control appears or disappears while a recording runs
- **THEN** the system starts or stops following it without restarting the recording, and the state is unknown while no control is shown

### Requirement: Silence the microphone while muted
While the mute state is muted, the system SHALL replace the microphone channel's samples with silence before speech detection, recognition, diarization and the recording file see them. The silenced audio SHALL keep its duration, so the microphone timeline stays aligned with the system channel. The system channel SHALL NOT be affected.

#### Scenario: Talking while muted
- **WHEN** the user speaks into the microphone while muted in the call
- **THEN** the recording file's microphone channel is silent for that time, and no transcript row, speaker turn or voiceprint is produced from it

#### Scenario: Timeline kept
- **WHEN** a recording includes a muted stretch
- **THEN** the microphone and system channels have the same length as without the gate, and transcript times after the stretch match the audio

#### Scenario: Other participants unaffected
- **WHEN** other participants speak while the user is muted
- **THEN** their speech on the system channel is recorded and transcribed as before

### Requirement: Record normally when the state is unknown
When the mute state is unknown (no active call control, the control cannot be read, the platform is not Windows, or the gate is disabled), the system SHALL record the microphone exactly as it does without this capability.

#### Scenario: No call
- **WHEN** a recording runs with no call in progress
- **THEN** the microphone is recorded and transcribed normally

#### Scenario: Read failure
- **WHEN** reading the taskbar call control fails
- **THEN** the state becomes unknown, the microphone is recorded normally, and the failure is logged without stopping the recording

### Requirement: Gate setting
The system SHALL provide a recording setting that turns the gate on or off, on by default. A change to the setting SHALL apply from the next recording.

#### Scenario: Default
- **WHEN** a user who never changed the setting starts a recording during a call and mutes
- **THEN** the microphone is silenced while muted

#### Scenario: Turned off
- **WHEN** the setting is off and the user mutes in the call
- **THEN** the microphone is recorded as if no call mute existed, and the mute state is unknown
