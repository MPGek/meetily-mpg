# Proposal

## Why

After the user presses Start, the button stays red and clickable for about 9 s with no sign that anything is happening. So the user presses it again, and the extra press ends in a false "Recording Failed" dialog while the backend is in fact recording. Most of the wait is the speech-recognition model loading into memory: the 2026-09-22 log shows 8 of 9 s spent loading whisper large-v3. The model is unloaded on every stop, so every start pays this cost.

## What Changes

- **Start feedback and single-flight (A).** From the moment the user activates Start, the start control is disabled and shows a "Starting…" spinner until the backend answers. A second activation while a start is in flight is ignored. This applies to every start entry point: the home-screen button, the sidebar, and the tray/hotkey path forwarded through the window event. The dead `isStarting` and `isValidatingModel` constants in `RecordingControls` are replaced by the real start state.
- **Duplicate start is not an error (B).** If the backend rejects a start with "Recording already in progress", the frontend treats it as a no-op. It does not set the ERROR status, does not reset `isRecording` to false, and shows no device-error dialog or alert.
- **Recording starts before the model is loaded (C1).** Start keeps only the fast check that a usable model is downloaded and not mid-download. Capture, the recording file, and live diarization begin at once. The transcription task then loads the model in the background. Speech segments captured during the load wait in the transcription queue and are transcribed once the model is ready, so none are dropped. If the load fails, the recording continues and the user gets the existing transcription-error notice.

## Capabilities

### New Capabilities
- `recording-start`: what the user sees and what the system guarantees between the Start activation and a running recording: in-progress feedback, single-flight starts, how a duplicate start is handled, and that capture does not wait for the speech-recognition model to load.

### Modified Capabilities
None. The live status block already requires that the recognition indicator is never shown as healthy while the model is not loaded, and that queued blocks are counted. Background loading falls under those existing requirements.

## Impact

- Frontend: `frontend/src/hooks/useRecordingStart.ts` (shared start guard across button, sidebar and window-event paths; STARTING set before the model-status IPC; handling of an "already in progress" reply), `frontend/src/components/RecordingControls.tsx` (disabled state and spinner driven by the start state; no device-error dialog for a duplicate start).
- Backend: `frontend/src-tauri/src/audio/recording/lifecycle.rs` (both start functions swap the loading validation for the fast availability check), `frontend/src-tauri/src/audio/transcription/worker.rs` (drain the incoming channel before the engine is ready; load the model in the task; publish ASR telemetry before the load), `frontend/src-tauri/src/audio/transcription/engine.rs` / `commands.rs` (reuse the existing no-load readiness check from `check_active_transcription_model_ready`).
- Behaviour: the start latency the user perceives drops from roughly model-load time (~8 s for whisper large-v3) to device and diarization setup time (~1 s). For that first stretch, live transcript lines arrive late but are not lost.
- No API, storage, or dependency changes.
