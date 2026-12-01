# Design

## Context

See proposal.md (Why) and `specs/recording-start/spec.md` for the required behaviour. The current code paths are:

- **Frontend start paths.** `useRecordingStart` has three start paths: `handleRecordingStart` (button), the `autoStartRecording` effect (navigation), and `handleDirectStart` (the `start-recording-from-sidebar` window event, which the sidebar and the tray forwarding in `app/layout.tsx` both dispatch). Each path first awaits `checkActiveTranscriptionModelReady()` and only then calls `setStatus(STARTING)`. Only the event path has a guard (`isAutoStarting` React state), and that guard is stale within a single tick.
- **`RecordingControls` button state.** `isStarting` and `isValidatingModel` are `useState(false)` with no setter, so the button's `disabled` state and spinner never turn on. No component reads `RecordingStatus.STARTING`.
- **Backend start.** `start_recording_with_devices_and_meeting` and `start_recording_with_meeting_name` (`audio/recording/lifecycle.rs`) take `ENGINE_LIFECYCLE_LOCK`, check `IS_RECORDING`, then call `validate_transcription_model_ready`. That call loads the model (whisper: `WhisperContext::new_with_params`, ~8 s for large-v3 on CUDA). Only after it returns do they open devices and set `IS_RECORDING = true`. A second start waits on the lock and then returns `Err("Recording already in progress")`.
- **Transcription task.** `start_transcription_task` (`audio/transcription/worker.rs`) first awaits `get_or_init_transcription_engine` (it loads whisper if needed; for parakeet it errors when nothing is loaded), then spawns workers. It drains `transcription_receiver` into an unbounded work queue only after that. The receiver is a 32-slot channel. The pipeline `try_send`s into it and drops on full.
- **Stop.** `stop` waits for the transcription task (up to a 10-minute timeout) and only then unloads the model.
- **No-load readiness check.** `check_active_transcription_model_ready` (`audio/transcription/commands.rs`) already answers "is a usable model downloaded / is one downloading" without loading anything.

## Goals / Non-Goals

**Goals:**
- One start command per user intent, visible in-progress state from the click onward.
- Start latency bounded by device and diarization setup, not by model load.
- Zero speech segments lost to the load.

**Non-Goals:**
- Keeping the model resident between recordings or preloading it on the home screen (option C2). Revisit separately if ~1 s start is still too slow.
- Backend start-progress events or a "loading model" label (option D). During the load, the existing status block already shows queued blocks and a red "sent, not processing" recognition indicator.
- Making `WhisperContext` creation non-blocking. It already blocks one tokio worker today, inside the start command.

## Decisions

### D1. A synchronous ref guard shared by all start paths, plus STARTING set first

`useRecordingStart` gets one `startingRef = useRef(false)`. Every path (button, auto-start, window event) checks it and returns if it is set. Otherwise it sets the ref and immediately calls `setStatus(STARTING, …)`, both **before** the first `await`. The ref is cleared in `finally`. `RecordingControls` derives "starting" from `recordingState.status === RecordingStatus.STARTING` and drops the dead `isStarting`/`isValidatingModel` constants. The existing spinner markup is shown for this state.

- The ref closes the gap where two clicks land before React re-renders. Status alone (async state) cannot close that gap.
- The status drives the visuals and is already shared through context, so the sidebar and tray paths get the same disabled button.
- Rejected alternative: a local `isStarting` state in `RecordingControls`. It does not cover the sidebar or tray paths, and it is stale within a tick.
- The "model not ready" branches already set `IDLE`, and errors set `ERROR`. On success, `RECORDING` comes from the existing event listener. So STARTING never sticks.

### D2. "Recording already in progress" is matched by message and swallowed

In the `catch` of each start path, an error whose message contains `Recording already in progress` is logged and returned early. It does not set `ERROR`, does not call `setIsRecording(false)`, does not raise an alert, and is not rethrown (so `RecordingControls` shows no device-error dialog). The existing 1 s `is_recording` poll keeps `isRecording` true. This follows the existing substring handling of `No recording in progress` in `stopRecordingAction`.

- Rejected alternative: a typed error code from the backend. That means changing the command's error type for one string, which is not worth it.
- With D1 in place, this path is reached only by races outside one window's guard (for example, a tray start while a button start is still inside the backend). It is a safety net.

### D3. Backend start keeps only the no-load availability check

Both start functions replace `validate_transcription_model_ready(&app)` with a call to the readiness logic behind `check_active_transcription_model_ready`. That logic is factored into a plain function the command also calls. Not ready + downloading → the existing "still downloading" error and `transcription-error` event. Not ready otherwise → the existing "no model" error. The checks stay under `ENGINE_LIFECYCLE_LOCK` and before `IS_RECORDING` is set, as today.

- The loading path's tolerance is unchanged: it already falls back to the first available model when the configured one is missing, so "any usable model downloaded" is exactly the condition under which the later load can succeed.
- Rejected alternative: keep validation but run it in a spawned task inside start. It duplicates the load the transcription task already does and races it.

### D4. The transcription task drains first, then loads, then spawns workers

The new order inside `start_transcription_task`:

1. Create the work queue and spawn the forwarder (`transcription_receiver` → work queue) first, so the 32-slot channel is drained from recording time 0.
2. Publish ASR telemetry with the queue counters and `loaded = None`, so the status block counts queued blocks during the load.
3. Run `validate_transcription_model_ready` (the existing loading function) and then `get_or_init_transcription_engine`. On success, mark the model loaded in telemetry.
4. Spawn workers. They consume the backlog in order, with original chunk timestamps.

```
t=0   start cmd: precheck -> open devices -> IS_RECORDING=true -> return OK  (~1 s)
      transcription task: forwarder up | telemetry(loaded=None) | loading model ...
      pipeline --try_send--> [32 chan] --forwarder--> [work queue: backlog grows]
t~8s  model loaded -> telemetry(loaded) -> workers start draining backlog in order
```

- Rejected alternative: leave the order as is and rely on the 32-slot channel. A slower or CPU-only load (tens of seconds) or busy two-channel speech can fill it and drop segments.
- The work queue is unbounded today. It already absorbs the backlog whenever ASR runs slower than real time. The load adds at most "load time" worth of segments to it, so its memory profile does not change in kind.

### D5. A load failure ends the transcription task, not the recording

If step 3 fails, the task emits the existing actionable `transcription-error` and returns. The forwarder is stopped, which closes the receiver. After that, the pipeline's `try_send` hits `Closed` and logs a warning; this is the same as today when the engine fails. The recording saver uses its own channel, so audio keeps being saved. Stop finds the task finished and proceeds as usual.

### D6. No new locking

`IS_RECORDING` becomes true under `ENGINE_LIFECYCLE_LOCK` before the load begins. So `unload_engine_after_batch` (which takes the lock and skips while recording) cannot unload under the load. Stop waits for the task, including the load, before it unloads, so no load/unload race is introduced.

## Risks / Trade-offs

- [The first live transcript lines arrive up to one load time late] → This is accepted. The status block shows queued blocks and a red recognition indicator during the wait, and nothing is lost.
- [A start that would previously fail at load (corrupt model file passing the availability check) now "succeeds" and then reports a transcription error] → This is covered by the spec requirement that the recording continues. The audio is kept and can be re-transcribed.
- [A stop pressed during the load now waits for the load plus the backlog] → This is bounded by the existing stop timeout and matches today's "preserve every chunk" stop rule.
- [The whisper load blocks one tokio worker thread for its duration] → This already happens inside the start command today. The runtime is multi-threaded, so other tasks continue.
- [The message-substring match in D2 breaks if the backend wording changes] → A frontend unit test pins the string. The backend message is used in three places in `lib.rs`/`lifecycle.rs`.

## Migration Plan

There is no data or API migration. The frontend part (D1, D2) and the backend part (D3–D6) are independent and can land as separate commits. To roll back, revert either part.
