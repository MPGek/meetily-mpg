# Tasks

## 1. Call mute watcher (backend)

- [x] 1.1 Add `audio/meeting_ui/call_mute.rs` with the shared state (`AtomicU8` unknown/unmuted/muted plus the app name), `state()`, `app()` and reset. Add a pure `parse_tray_name(&str) -> Option<(bool, String)>` for the first line `Microphone (Muted|Unmuted): <app>`. Verify with unit tests: muted, unmuted, the multi-line name from the spike, a Network/Power name, and an empty name (`cargo test --lib call_mute`).
- [x] 1.2 Implement the Windows `CallMuteWatcher` (design D2): own thread with COM and UIA; read the cached button's name every 100 ms; re-find at most once per second while none is cached, selecting by the `Microphone` name prefix inside `Shell_TrayWnd`; `stop()` joins the thread and resets the state to unknown. Off Windows, `start` is a no-op. Verify that `cargo check` passes on Windows.
- [x] 1.3 Session-log each transition with recording time, an unparsed name once per recording, and a stop summary (transitions, muted seconds, re-finds), as in design D7. Verify the lines appear in the ignored live test of 1.4.
- [x] 1.4 Add an `#[ignore]` live test `call_mute_live` that runs the watcher for `MEETILY_CALL_MUTE_SECS` (default 30) and prints the transitions. During a Teams call, run `cargo test --lib call_mute_live -- --ignored --nocapture` and toggle mute. Verify each toggle is printed within 200 ms of the tray change, and record the re-find cost while no call is active in design.md Risks.

## 2. Setting and lifecycle

- [ ] 2.1 Add `respect_call_mute: bool` (serde default true) to `RecordingPreferences` and its TS type, and a toggle "Do not record my microphone while I am muted in a call" to `RecordingSettings.tsx`. Verify that a preferences file without the field loads as true (Rust unit test) and that the toggle persists across an app restart.
- [ ] 2.2 Start the watcher in `recording/lifecycle.rs` once recording time 0 exists, with the recording clock for logging, when on Windows and the preference is on, independent of the diarization mode and the Teams speaker-names opt-in. Stop it in `recording/stop.rs`, including stop paths that end in an error. Verify that the session log of a recording without a call shows the watcher starting and stopping with zero transitions.

## 3. Gate and telemetry

- [x] 3.1 In `AudioPipeline::run`, move the level measurement (STEP 1.5) above VAD (STEP 1). Then zero `chunk.data` in place for microphone chunks while `call_mute::state()` is muted, through a small pure helper. Verify with a unit test that the helper zeros mic data only when muted, never touches system chunks, and keeps the length. Verify that the existing pipeline tests (`cargo test --lib pipeline`) still pass.
- [x] 3.2 Add `mic_mute { state, app }` to the pipeline status snapshot in `audio/telemetry.rs` and to `PipelineStatus` in `frontend/src/lib/ipc/recording.ts`. Verify with a telemetry unit test that the snapshot carries muted with the app after the state is set, and unknown after reset.
- [x] 3.3 In `DiarizationStatusLines.tsx`, the MIC `ChannelRow` shows a red `MUTED` badge (tooltip `Muted in <app> - Win+Alt+K`) and a greyed level fill while muted. Nothing changes for unmuted or unknown, and SYS is unchanged. Verify that `pnpm run build` (or the project's type check) passes, and check the badge visually in 4.1.

## 4. Live verification

- [x] 4.1 Record during a real Teams call with the setting on. Mute for about 10 s and talk, then unmute and talk. Verify that the MIC badge and the greyed bar follow the toggles; the saved file's left (mic) channel is silent during the muted stretch; no mic transcript row comes from it; and the file length and later transcript times match the audio (as in the recording-timeline-drift recipe).
- [ ] 4.2 Repeat with the setting off, and with no call at all. Verify that the mic is recorded normally, no badge appears, and the session log shows no watcher (setting off) or zero transitions (no call).
- [ ] 4.3 During a call, start a screen share and switch to the compact call view while muted. Verify that the state stays muted. Record the result in the design's Risks section.

## Workflow follow-up

- Run `graphify update .` after the code changes.
- Archive the change once 4.1-4.3 are done or explicitly deferred.
