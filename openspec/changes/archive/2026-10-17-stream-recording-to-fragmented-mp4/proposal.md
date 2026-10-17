# Proposal

## Why

Stopping a recording waits for the whole meeting to be encoded. Since `fix-recording-timeline-drift` the saver writes 30-second FLAC checkpoints and, at stop, runs one AAC encode over all of them. That encode costs about 0.35 s per minute of audio on the dev machine (24.5 s for one hour), 2–3× more on slower hardware, and `recording-stopped` is only emitted after it.

The checkpoints existed for two reasons. Plain MP4 is unreadable until its `moov` is written at the end, so a crash would lose everything. And per-chunk AAC added ~37 ms of priming and padding per boundary. One encoder that runs for the whole session and writes fragmented MP4 removes both reasons: the file is readable after a crash up to the last fragment, and there are no chunk boundaries. Stop then only has to close the encoder and remux the file, which took 0.6 s for one hour in a spike.

## What Changes

- The saver starts one ffmpeg process per recording, on the first audio it receives. It streams the mixed stereo PCM to that process's stdin, and ffmpeg writes AAC-LC into a fragmented MP4 in the meeting's `.checkpoints/` folder (`stream_000.mp4`, ~2 s fragments, flushed as they are cut).
- Stop closes the encoder's input, waits for it to exit, and remuxes the stream file with `-c copy` into a regular `audio.mp4` with `+faststart`. The remux also drops the encoder's 1024-sample priming, so the file starts at sample 0.
- **BREAKING (on-disk layout):** new recordings no longer write `.checkpoints/audio_chunk_NNN.flac`. Folders written by earlier versions remain recoverable through the existing FLAC and AAC checkpoint paths.
- Crash recovery remuxes the stream files the same way and loses at most the fragment that was in progress (~2 s instead of up to 30 s).
- If the encoder process dies or stops accepting input during a recording, the saver kills it if needed, starts the next stream file (`stream_001.mp4`, ...) and continues. Stop concatenates them. The loss is reported through the existing partial-audio warning.
- `has_audio_checkpoints`, `recover_audio_from_checkpoints` and `cleanup_checkpoints` keep their names and IPC shapes, and also handle the stream files.
- The "Checkpoint interval accounting" and FLAC-merge requirements are removed. The timing guarantee (file position equals elapsed recording time) is kept and restated for a single continuous encode.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `audio-encoding`: the recording is encoded once while it is recorded, not merged from checkpoints. The timing and crash-recovery requirements are restated for the streamed file. The checkpoint interval requirement is removed. Stereo layout and sanitization scenarios are updated to the streamed path.
- `recording-save-durability`: checkpoint encode failures become encoder failures (restart and continue). Time bounds cover the streaming encoder and the stop-time remux, which no longer grows with recording length.

## Impact

- `frontend/src-tauri/src/audio/incremental_saver.rs`: rewritten internally around a streaming encoder. The public surface used by `recording_saver.rs` stays: `new`, `add_chunk` (becomes async), `finalize`, `audio_secs`, `finalize_budget`, failure counters. The recovery commands gain the stream-file path.
- `frontend/src-tauri/src/audio/encode.rs`: fragmented-MP4 output args and remux args. Sanitization is shared with the streaming writer.
- `frontend/src-tauri/src/audio/recording_saver.rs`: awaits `add_chunk`.
- `frontend/src/hooks/useTranscriptRecovery.ts` and `frontend/src/lib/ipc/recording.ts`: no API change. They are covered by the recovery commands accepting the stream files.
- No new dependencies. Needs the ffmpeg already bundled (verified on ffmpeg 8.1.2).
- Unchanged consumers of `audio.mp4`: player, import, retranscription, decoder, voiceprint clips, `asr_eval`. Meeting folder creation and `.checkpoints/` cleanup also stay unchanged.
