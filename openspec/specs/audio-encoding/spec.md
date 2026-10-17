# audio-encoding Specification

## Purpose

Defines how recorded meeting audio is encoded to disk, balancing audible quality for voice content against storage footprint and stereo channel fidelity.

## Requirements

### Requirement: Recording file codec and container
The system SHALL save recorded meeting audio as AAC-LC audio in an MP4/M4A container at a 48 kHz sample rate.

#### Scenario: Encoded recording is AAC-LC MP4
- **WHEN** a recording completes and its audio file is written
- **THEN** the file SHALL be an MP4/M4A container holding AAC-LC audio at 48 kHz

### Requirement: Voice-appropriate encoding bitrate
The system SHALL encode saved recordings with variable bitrate (VBR) targeting approximately 96 kbps for stereo voice audio, instead of fixed 192 kbps constant bitrate, so storage per hour is reduced without audible quality loss for speech.

#### Scenario: Variable bitrate encoding
- **WHEN** a recording is saved
- **THEN** the AAC encoding SHALL use variable bitrate mode targeting approximately 96 kbps for stereo voice content

#### Scenario: Storage footprint of a one-hour meeting
- **WHEN** a one-hour voice meeting is recorded and saved
- **THEN** the resulting audio file SHALL consume no more than 50 MB (compared to ~86 MB at 192 kbps CBR)

### Requirement: Consistent stereo channel encoding
All saved-recording paths SHALL preserve the stereo channel layout (left = microphone, right = system audio) so no recording silently loses a channel.

#### Scenario: Legacy save path preserves stereo
- **WHEN** a recording is saved through the non-incremental save path
- **THEN** the audio file SHALL contain two channels, matching the streamed recording path

#### Scenario: Incremental checkpoint path preserves stereo
- **WHEN** a recording is encoded during the session and finalized to `audio.mp4`
- **THEN** the final file SHALL contain two channels with microphone on the left and system audio on the right

### Requirement: Encode input sample sanitization
The system SHALL replace non-finite sample values (NaN and ±Infinity) with silence (0.0) in audio data before encoding to disk, so the AAC encoder never fails a recording save because of malformed samples.

#### Scenario: Audio contains a NaN window
- **WHEN** the PCM data being encoded contains non-finite samples
- **THEN** the encoder SHALL receive the data with non-finite samples replaced by 0.0 and SHALL produce a valid output file (silence in the malformed region)

#### Scenario: Checkpoint encode never aborts on malformed input
- **WHEN** audio delivered during a recording contains NaN or infinite samples
- **THEN** the recording's encoder SHALL keep running and the malformed region SHALL be encoded as silence

### Requirement: Recording is encoded while it is recorded
The system SHALL encode the recording to its final codec continuously during the session, so that stopping a recording does not re-encode the meeting. Finalizing the audio file after stop SHALL take time that does not depend on encoder speed and stays within a few seconds for a one-hour recording.

#### Scenario: Stopping a one-hour recording
- **WHEN** a 60-minute recording with audio saving enabled is stopped
- **THEN** the audio file SHALL be finalized without encoding the recorded audio again, and the audio finalize step SHALL complete within 5 seconds on a machine with a local SSD

#### Scenario: Recording with audio saving disabled
- **WHEN** a recording is made with audio saving disabled
- **THEN** no encoder SHALL run and no audio file SHALL be written, as before

### Requirement: Recorded file keeps the recorded sample count
The final recording SHALL contain the audio delivered to the saver from its first sample, with no encoder delay at the start and no added silence inside. Over the whole recording, its length and timing SHALL differ from the delivered audio by at most one encoder frame (about 21 ms). Each encoder restart after a failure MAY add at most one more encoder frame.

#### Scenario: One-hour recording
- **WHEN** a 60-minute recording is finalized
- **THEN** the file's duration SHALL be within 25 ms of the audio delivered to the saver, and a sound delivered at 59:00 SHALL play at 59:00 within 25 ms

#### Scenario: Sound in the first second
- **WHEN** a short sound is delivered 10 ms after the recording starts
- **THEN** it SHALL play at 10 ms within one encoder frame, with no encoder priming delay before it

### Requirement: Crash recovery keeps the audio written before the crash
When the app or the encoder stops abruptly during a recording, the audio already encoded SHALL remain readable. Recovering it SHALL produce an audio file by the same timing rule as a normal finalize and SHALL lose at most the audio of the last ~2 seconds before the interruption. Folders written by earlier versions SHALL remain recoverable.

#### Scenario: App is killed during a recording
- **WHEN** the app process is terminated 40 seconds into a recording and the user recovers its audio
- **THEN** the recovered file SHALL contain at least the first 37 seconds of the recording, at the timing they were recorded

#### Scenario: Recovering a folder left by an earlier version
- **WHEN** the user recovers a recording whose audio was saved as FLAC or AAC checkpoints by an earlier version of the app
- **THEN** recovery SHALL still produce an audio file from those checkpoints, as before
