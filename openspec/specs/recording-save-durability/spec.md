# recording-save-durability Specification

## Purpose

Guarantees that recorded meeting audio is not silently lost when an incremental checkpoint or finalization step fails, and that any partial loss is clearly surfaced to the user instead of being reported as a successful save.

## Requirements

### Requirement: Encoder and merge operations are time-bounded
The system SHALL bound ffmpeg process operations (spawn, stdin write, wait for exit) with a timeout so a hung encoder process cannot stall audio saving or finalization indefinitely. Finalizing the audio file at stop SHALL be bounded by a timeout that does not depend on encoder speed. Recovering a checkpoint folder from an earlier version SHALL keep a timeout that grows with the recording length.

#### Scenario: Encoder process hangs during checkpointing
- **WHEN** the recording's encoder does not accept audio for longer than its write timeout
- **THEN** the encoder process SHALL be terminated, saving SHALL continue with a new encoder, and the failure SHALL be logged

#### Scenario: Merge hangs during finalization
- **WHEN** closing the encoder or producing the final audio file exceeds its timeout
- **THEN** finalization SHALL abandon the operation, terminate the process, keep the partial audio on disk for recovery, and report the failure instead of hanging the stop flow

#### Scenario: Long recording finalizes
- **WHEN** a 3-hour recording is finalized
- **THEN** finalization SHALL complete and produce the audio file without any finalize or save timeout firing

### Requirement: Saver failures are surfaced to the user
The system SHALL surface recording-save failures to the user instead of discarding recorded audio silently.

#### Scenario: Recording chunk cannot be delivered to the saver
- **WHEN** the audio pipeline attempts to deliver a mixed recording chunk and the saver channel is closed or unavailable
- **THEN** the delivery failure SHALL be logged and reported through the recording error surface rather than silently ignored

#### Scenario: Saver finalization fails
- **WHEN** recording finalization fails to merge or write the audio file
- **THEN** the user SHALL be informed that the audio portion of the meeting could not be saved, even if the transcript succeeded

### Requirement: Saved audio duration is validated against the session
The system SHALL compare the duration of the finalized audio file against the recorded session duration and SHALL report a significant mismatch at completion instead of indicating full success.

#### Scenario: Saved audio is shorter than the session
- **WHEN** a meeting completes and the merged audio duration is significantly shorter than the recorded session duration
- **THEN** the completion result SHALL surface a partial-audio warning to the user

#### Scenario: Saved audio matches the session
- **WHEN** a meeting completes and the merged audio duration approximately equals the recorded session duration
- **THEN** the completion result SHALL indicate full success without a partial-audio warning

### Requirement: Audio save survives an encoder failure
If the recording's encoder exits or stops accepting audio during a session, the system SHALL keep the audio already encoded, start a new encoder, and continue saving the audio that follows. It SHALL NOT stop saving audio for the rest of the session because of one encoder failure.

#### Scenario: Encoder process exits mid-recording
- **WHEN** the encoder process exits unexpectedly 10 minutes into a recording
- **THEN** the audio encoded before the exit SHALL be kept, a new encoder SHALL receive the audio that follows, and the failure SHALL be logged

#### Scenario: Recording completes after an encoder failure
- **WHEN** a recording that had at least one encoder failure is stopped
- **THEN** the final audio file SHALL contain the audio from before and after the failure, and the outcome SHALL be reported as completed-with-partial-audio rather than full success
