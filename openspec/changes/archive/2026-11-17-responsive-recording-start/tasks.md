# Tasks

## 1. Frontend: single-flight start with immediate feedback (A, design D1)

- [x] 1.1 In `frontend/src/hooks/useRecordingStart.ts`, add one `startingRef` shared by `handleRecordingStart`, the auto-start effect and `handleDirectStart`. Each path returns at once when the ref is set. Otherwise it sets the ref and calls `setStatus(RecordingStatus.STARTING, 'Initializing recording...')` before its first `await`, and clears the ref in `finally`. The existing `isAutoStarting` guard is kept only if something else still reads it. Verify: a new `frontend/tests/hooks/recording-start.test.tsx` (bun test, mocking `recordingService.startRecordingWithDevices` with a pending promise and the model-status IPC) calls `handleRecordingStart` twice in the same tick and fires one `start-recording-from-sidebar` event, and asserts exactly one backend start call
- [x] 1.2 In `frontend/src/components/RecordingControls.tsx`, remove the dead `isStarting`/`isValidatingModel` constants. Derive "starting" from `recordingState.status === RecordingStatus.STARTING`, use it for the button's `disabled` state, its grey style and the existing spinner, and keep `handleStartRecording`'s early return on it. Verify: `bun test tests/` passes, and in the running app the button turns grey with a spinner on click and stays so until the recording controls appear
- [x] 1.3 Check that every failure branch leaves STARTING: "model not ready / downloading" → IDLE, thrown error → ERROR, success → RECORDING via the existing event. Verify: extend the 1.1 test so a rejected start and a not-ready model status each end with status ≠ STARTING and the ref cleared (a following start call reaches the backend)

## 2. Frontend: duplicate start is a no-op (B, design D2)

- [x] 2.1 In all three start paths in `useRecordingStart.ts`, treat an error whose message contains `Recording already in progress` as a no-op: log it, no `setStatus(ERROR)`, no `setIsRecording(false)`, no `alert`, no rethrow (so `RecordingControls` shows no device-error dialog). Verify: a test in `recording-start.test.tsx` rejects the backend call with that message and asserts no ERROR status, `setIsRecording(false)` not called and no rethrow; a second case with a different error still sets ERROR and rethrows

## 3. Backend: start without loading the model (C1, design D3)

- [x] 3.1 Factor the body of `check_active_transcription_model_ready` (`frontend/src-tauri/src/audio/transcription/commands.rs`) into a plain `pub(crate)` function the command calls. Verify: `cargo check` in `frontend/src-tauri` passes and the frontend model-status check behaves as before (the start flow still shows the "not ready" toast or modal with no model downloaded)
- [x] 3.2 In `audio/recording/lifecycle.rs`, replace `validate_transcription_model_ready` in both `start_recording_with_meeting_name` and `start_recording_with_devices_and_meeting` with the 3.1 check, still under `ENGINE_LIFECYCLE_LOCK` and before `IS_RECORDING`. Map "downloading" to the existing download error and `transcription-error` event, and "not ready" to the existing no-model error. Verify: `cargo check` passes; with a cold model the log shows `CALLED start_recording…` → `Setting IS_RECORDING to true` within about 2 s, and no `whisper_model_load` lines in between

## 4. Backend: transcription task drains before it loads (C1, design D4–D6)

- [x] 4.1 In `audio/transcription/worker.rs` `start_transcription_task`, create the work queue and spawn the `transcription_receiver` → work-queue forwarder before engine initialisation. Then call `validate_transcription_model_ready` (load) and `get_or_init_transcription_engine`, then spawn workers. Input-finished and completion accounting stays as is. Verify: `cargo test` for the `audio::transcription` module passes, and a cold-start recording where you speak during the load logs no `transcription_sender channel full` warning
- [x] 4.2 Publish ASR telemetry (queue counters, `loaded = None`) before the load and mark the model loaded once the engine is ready, so the status block shows queued blocks and a red recognition indicator during the load and a healthy one after it. Verify: in the app, the recognition indicator is not healthy during the first seconds of a cold start, the pending-block count rises, and then it drains
- [x] 4.3 On load failure, emit the existing actionable `transcription-error`, stop the forwarder and return; the recording keeps saving audio. Verify: temporarily point the config at a model whose file is unreadable (or force the load to error in a debug build), start, check that the error notice appears, then stop and check that the meeting's audio file is saved and playable

## 5. Integration check

- [x] 5.1 Cold start in the release app with the user's configured model: click Start once, talk during the first ~10 s, stop after ~30 s. Verify: the controls switch to recording within about 2 s; the speech from the first seconds is in the live transcript (late) and in the saved transcript, with timestamps that match the audio; `app.log` has no `channel full` lines
- [x] 5.2 Repeated-click check: click Start 3 times quickly, and also click Start then the sidebar/tray start. Verify: one `CALLED start_recording_with_devices_and_meeting` in the log, no "Recording Failed" dialog or alert, and the UI shows recording
- [x] 5.3 Stop during the load: start with a cold model and stop after ~2 s. Verify: the stop completes, the saved transcript includes the speech from those 2 s, and the log shows the model unloaded after the transcription task finished

## Workflow follow-up

- Archive the change once 5.1–5.3 are done in the live app.
