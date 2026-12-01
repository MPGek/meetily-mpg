# Design

## Context

See proposal.md (Why). Facts from the 2026-11-16 live-call spike that shape this design:

- The Windows 11 taskbar shows a call microphone button while an integrated call app (Teams) is in a call: `Shell_TrayWnd` > `SystemTray.AccentButton`. The first line of its UIA name is `Microphone Muted: Microsoft Teams` or `Microphone Unmuted: Microsoft Teams`. The following lines hold the Win+Alt+K hint and "Apps using your microphone".
- The button exists only during a call. The Network and Power buttons share its class and AutomationId (`SystemTrayIcon`), and "Show Hidden Icons" shares the AutomationId. The name prefix is the only reliable selector.
- Over 8 toggles the tray agreed with the Teams self tile every time. It was never later than the tile, and up to 190 ms earlier. `Current.Name` costs ~0.5 ms.
- Teams mute does not mute the capture device, so endpoint mute cannot see it. No public Windows API for reading the state was found.
- All microphone audio reaches `AudioPipeline::run` (`audio/pipeline.rs`) through `send_audio_chunk`, which is its only path. In `run` the order is ring alignment / mic gap fill, then VAD (STEP 1), then the level (STEP 1.5, `telemetry.set_level`), then the ring buffer for the recording (STEP 2).
- The Teams speaker observer (`audio/meeting_ui/teams/observer.rs`) runs only for live-diarized sessions with a system device and only when its opt-in is on. The gate must not depend on that.

## Goals / Non-Goals

**Goals:**
- One gate point that covers the recording file, VAD/ASR and diarization at once.
- Fail-open: any doubt means record as today.
- Mute state visible in the existing status block. No new event, and the existing 150 ms sampling is reused.

**Non-Goals:**
- Zero leakage: no delay line and no retroactive silencing of audio captured before the state was read.
- Changing the call's mute state, or acting on Win+Alt+K.
- macOS/Linux, browser-joined calls and apps that do not integrate with the taskbar control. They stay unknown and fail-open.
- Storing muted intervals in the meeting (`teams-activity.json`, DB) or showing them in the transcript.
- Reading the Teams self tile as a second source.

## Decisions

### D1. Source: the taskbar tray button, not the Teams tile or toolbar
It is a shell element: it does not change with the Teams layout (gallery, screen share, compact view, minimised), it names the app, and any call app that integrates with the taskbar is covered without extra code. It was never slower than the tile.
*Alternatives:* the Teams self tile, which depends on the call layout and lags 0-190 ms; the Teams toolbar Mic button, which also depends on layout and is unverified; the Teams third-party WebSocket API, which needs the user to enable and pair it and can be blocked by admins; endpoint mute, which cannot see call mute.

### D2. Separate watcher thread for the recording's lifetime
A new `audio/meeting_ui/call_mute.rs` owns a `CallMuteWatcher`. It is started at recording start (when on Windows and the setting is on) and stopped at recording stop. Its thread initialises COM, creates its own `IUIAutomation`, and loops:
- Read `CurrentName` of the cached button every 100 ms.
- On a read error, or a name that no longer starts with `Microphone`, drop the element. While no button is cached, re-find it at most once per second: find `Shell_TrayWnd` among the root's children, then search its descendants for the first `SystemTray.AccentButton` whose name starts with `Microphone`.
- Parse the first line with `^Microphone (Muted|Unmuted): (.+)$` into the shared state.

The state is a process-wide `AtomicU8` (unknown/unmuted/muted) plus a `Mutex<Option<String>>` for the app name. It is reset to unknown on stop. The pipeline and the telemetry read it lock-free; the app name is read only by telemetry.
*Why not inside the Teams observer:* that observer is gated by the speaker-names opt-in and by live diarization with a system device, and runs at 2 Hz. Two cheap UIA threads are simpler than coupling them; they can be merged later.

### D3. Gate in `AudioPipeline::run`, after the level measurement
Move STEP 1.5 (`set_level`) above STEP 1 (VAD). Then, for a microphone chunk while the state is muted, overwrite `chunk.data` with zeros in place. Everything after it (VAD, pending merge, ring buffer / mixer, the embedding sender) sees silence. The level telemetry sees the captured signal (user decision: the bar shows the signal before the gate).
- **Zeros, never dropping samples:** mic/sys alignment, the mic gap fill and the drift fix all count samples. Silence keeps every count unchanged.
- The state is read per chunk when the chunk is processed. Pipeline queueing is milliseconds, so this equals capture time for this purpose.
- Speech already merged into a pending VAD segment before the mute is dispatched as usual. This is the accepted leak of D5.
*Alternative:* gating in `AudioCapture::process_audio_data`. It is equally complete, but the level would then measure zeros, and the status bar requirement needs the signal from before the gate.

### D4. Telemetry: `mic_mute` on the pipeline status
Add `mic_mute: { state: "unknown" | "unmuted" | "muted", app: string | null }` to the serialised pipeline status next to `mic`/`sys`, rather than a field on each channel, because the system channel never has one. The frontend `ChannelRow` for MIC gets the value. It shows a red `MUTED` badge after the prefix (tooltip `Muted in <app> - Win+Alt+K`), and the level bar uses its grey fill (`bg-gray-300`) instead of `bg-gray-500`/`bg-red-500` while muted.

### D5. No delay line; poll at 10 Hz
The leak after muting is at most ~100 ms of polling plus the Teams-to-shell update, which the spike could not measure separately (D1: it was ≤ the tile). A delay line would add its full length to the live mic transcript lag, which was cut to p50 0.8 s in live-asr-dispatch-latency. The same bound applies to clipping after unmute.

### D6. Setting in `RecordingPreferences`, default on
Add `respect_call_mute: bool` with `#[serde(default = "default_true")]`, so existing preference files read as on. Add a toggle in `RecordingSettings.tsx`. The value is read once at recording start, and a change applies from the next recording. When it is off, the watcher is not started and the state stays unknown.

### D7. Logging
Log each state transition with recording-relative time through the existing session log (`observer::session_log`). At stop, log a summary: transitions, total muted seconds, and the number of re-finds. Log an unparsed button name once per recording. A non-English Windows produces a name in another language, so this log line is the signal for adding its wording.

## Risks / Trade-offs

- [Creating UI Automation fails transiently (E_FAIL seen 2026-11-16 on a second computer, at the same second the Teams observer started)] → the watcher retries every second for the whole recording and logs the first failure and the attempt that succeeded; the state stays unknown meanwhile. Verified on that computer on 2026-11-16 22:33 and 2026-11-18 19:31: the first attempt failed, the second, one second later, succeeded, and 4 and 36 transitions followed.
- [Non-English Windows: the button name is localised] → the state stays unknown (fail-open) and the name is logged once (D7). Patterns for other languages can be added when seen.
- [A Windows update renames the class or the wording] → same fail-open path. Re-run the UIA dump from the spike (tray descendants whose name mentions "Microphone").
- [Up to ~100 ms of speech recorded right after muting, and up to ~100 ms clipped after unmuting] → accepted (D5). The status bar shows the state, so the user sees when it took effect.
- [The user mutes only in Meetily's mind: a browser call or an app without taskbar integration] → unknown, recorded as today. The missing badge shows that the gate is not active.
- [Silenced audio is unrecoverable] → this is the intent. The setting turns the gate off.
- [A second UIA thread adds CPU] → ~0.5 ms every 100 ms during a call. While no call is active, the once-a-second tray search costs ~200-225 ms of cross-process UIA time (measured 2026-11-16 in task 1.4), most of it waiting on Explorer. If that shows up as Explorer or Meetily CPU, a slower search interval or a cached tray container are the knobs. Live check on 2026-11-16: the button's appearance, 18 toggles and its disappearance after the call all matched a .NET reference reader.

## Migration Plan

No data migration. The new preference field defaults to on, so the feature is live after updating. Rollback: turn the setting off, or revert the change. Recordings made meanwhile keep their silent stretches.
