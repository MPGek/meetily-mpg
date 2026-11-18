# Proposal

## Why

Muting yourself in a Teams call does not stop Meetily from recording you. Teams keeps the microphone open, so Meetily writes the side conversations, remarks and room noise the user chose not to share. Those words also reach the transcript, the speaker matching and the summary. Windows 11 already shows the call's mute state in the taskbar tray (`Microphone Muted: Microsoft Teams`). On 2026-11-16 a live-call spike showed that this state can be read through UI Automation: it was correct on all 8 toggles, never later than the Teams own tile, and costs ~0.5 ms per read.

## What Changes

- While a recording runs on Windows, Meetily follows the call mute state from the taskbar tray microphone button.
- While the call reports muted, the microphone channel records silence (zeros in place of the samples) for the recording file, speech recognition and diarization. The system channel is not touched, and the mic timeline keeps its length.
- When the state is unknown (no call, no tray button, read failure), the microphone is recorded as today.
- The live status block shows the mute state on the MIC line: a MUTED badge naming the calling app. The MIC level bar keeps showing the captured signal before the gate, drawn greyed while muted, so "talking while muted" is visible.
- A recording setting "Do not record my microphone while I am muted in a call", on by default.

## Capabilities

### New Capabilities
- `call-mute-gate`: following a call app's mute state during a recording and silencing the microphone channel while the call is muted, including the state source, fail-open behaviour and the setting.

### Modified Capabilities
- `online-diarization-telemetry`: the MIC status line also shows the call mute state. The MIC level bar shows the captured signal before the mute gate rather than "the audio actually being processed".

## Impact

- Backend: a tray-button poller (`audio/meeting_ui/`, Windows UIA, its own thread for the recording's lifetime), a mute gate in `AudioPipeline::run` (`audio/pipeline.rs`), the mute state in the pipeline telemetry snapshot (`audio/telemetry.rs`), and the setting in `RecordingPreferences`.
- Frontend: `DiarizationStatusLines.tsx` (MIC badge, greyed level bar), `lib/ipc/recording.ts` types, `RecordingSettings.tsx` toggle.
- Recordings made while muted have silence on the mic channel. Audio dropped this way cannot be recovered.
- No new dependencies. Windows only: other platforms keep today's behaviour.
