# Spec Delta

## ADDED Requirements

### Requirement: Audio save survives an encoder failure
If the recording's encoder exits or stops accepting audio during a session, the system SHALL keep the audio already encoded, start a new encoder, and continue saving the audio that follows. It SHALL NOT stop saving audio for the rest of the session because of one encoder failure.

#### Scenario: Encoder process exits mid-recording
- **WHEN** the encoder process exits unexpectedly 10 minutes into a recording
- **THEN** the audio encoded before the exit SHALL be kept, a new encoder SHALL receive the audio that follows, and the failure SHALL be logged

#### Scenario: Recording completes after an encoder failure
- **WHEN** a recording that had at least one encoder failure is stopped
- **THEN** the final audio file SHALL contain the audio from before and after the failure, and the outcome SHALL be reported as completed-with-partial-audio rather than full success

## MODIFIED Requirements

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

## REMOVED Requirements

### Requirement: Audio save survives checkpoint encoding failures
**Reason**: New recordings have no per-checkpoint encodes; one encoder streams the session.
**Migration**: Replaced by "Audio save survives an encoder failure", which keeps the same guarantee (keep what was saved, continue, report partial audio) for the streaming encoder.
