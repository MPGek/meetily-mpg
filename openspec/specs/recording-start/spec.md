# recording-start Specification

## Purpose

Defines what the user sees and what the system guarantees between activating Start and a running recording: immediate feedback, a single start per activation burst, harmless duplicate starts, and capture that does not wait for the speech-recognition model to load.

## Requirements

### Requirement: Start shows progress immediately
From the moment the user activates Start until the start attempt succeeds or fails, the start control SHALL appear in a distinct in-progress state (disabled and with a progress indicator) and SHALL NOT look like an idle, clickable Start control.

#### Scenario: Feedback before any backend reply
- **WHEN** the user clicks the Start button and the backend has not answered yet
- **THEN** the button SHALL be shown disabled with a progress indicator in the same render pass as the click, before any backend call returns

#### Scenario: Start succeeds
- **WHEN** the backend confirms the recording has started
- **THEN** the in-progress state SHALL end and the recording controls (pause/resume, stop) SHALL replace the start control

#### Scenario: Start fails
- **WHEN** the start attempt fails (for example, no microphone or no downloaded model)
- **THEN** the in-progress state SHALL end, the start control SHALL become clickable again, and the existing failure feedback SHALL be shown

### Requirement: One start attempt at a time
While a start attempt is in flight, the frontend SHALL ignore any further start request from any entry point (home-screen button, sidebar, tray or hotkey) and SHALL NOT send a second start command to the backend.

#### Scenario: Double click
- **WHEN** the user clicks Start twice within the same moment, before React has re-rendered
- **THEN** exactly one start command SHALL be sent to the backend

#### Scenario: Repeated clicks during a slow start
- **WHEN** a start attempt is in flight and the user clicks Start again
- **THEN** the click SHALL have no effect and no error SHALL be shown

#### Scenario: Different entry points
- **WHEN** a start from the home-screen button is in flight and a start is requested from the sidebar or tray
- **THEN** the second request SHALL be ignored

### Requirement: Duplicate start is not a failure
When the backend rejects a start request because a recording is already in progress, the frontend SHALL treat it as a no-op. It SHALL NOT show an error dialog, alert or error status, and SHALL NOT mark the recording as stopped.

#### Scenario: Backend reports a recording already in progress
- **WHEN** a start request returns "Recording already in progress" while the backend is recording
- **THEN** the UI SHALL keep showing the recording as in progress, with no "Recording Failed" dialog, no alert and no error status

### Requirement: Capture does not wait for the recognition model to load
Starting a recording SHALL fail only when no usable speech-recognition model is downloaded or the model is still downloading. Starting SHALL NOT wait for the model to be loaded into memory. Audio capture and the recording file SHALL begin once devices are open, while the model loads in the background.

#### Scenario: Model not resident at start
- **WHEN** the configured model is downloaded but not loaded in memory, and the user starts a recording
- **THEN** the recording SHALL be reported as started without waiting for the model load, and the recording file SHALL include audio from that moment on

#### Scenario: Model not downloaded
- **WHEN** no usable speech-recognition model is downloaded
- **THEN** the start SHALL fail with the existing "model not ready" feedback and no recording SHALL begin

#### Scenario: Model still downloading
- **WHEN** the model is still downloading
- **THEN** the start SHALL fail with the existing "download in progress" feedback and no recording SHALL begin

### Requirement: Speech captured during the model load is transcribed
Speech segments produced while the recognition model is loading SHALL be held and transcribed in order once the model is ready. None of them SHALL be dropped because the model was not yet loaded.

#### Scenario: Talking during the load
- **WHEN** the user speaks during the first seconds of a recording while the model is still loading
- **THEN** that speech SHALL appear in the live transcript after the model finishes loading, with its original recording timestamps, before speech captured later

#### Scenario: Stop during the load
- **WHEN** the user stops the recording before the model has finished loading
- **THEN** the stop SHALL wait for the load and for the held segments to be transcribed under the existing stop rules, and the saved transcript SHALL include that speech

### Requirement: Model load failure after start keeps the recording
If the background model load fails after the recording has started, the recording SHALL continue to capture and save audio, and the user SHALL get the existing transcription-error notice.

#### Scenario: Load fails mid-start
- **WHEN** the model files pass the start check but loading them fails
- **THEN** the recording SHALL keep running and save its audio on stop, and a transcription-error notice SHALL be shown
