# Design

## Context

See proposal.md (Why). The current state that shapes the approach:

- `recording_saver.rs` runs an accumulation task. It receives mixed stereo `AudioChunk`s (interleaved f32, 48 kHz, L = mic, R = system) from a bounded `mpsc(128)` channel and calls `IncrementalAudioSaver::add_chunk` under an `AsyncMutex`. When the channel is full, the pipeline's `try_send` drops the chunk and reports it (`recording-save-durability`).
- `IncrementalAudioSaver` buffers 30 s and writes `.checkpoints/audio_chunk_NNN.flac` through `encode_pcm`, which sanitizes NaN/Inf and pipes the samples into a short-lived ffmpeg. `finalize` writes the remainder and runs the concat demuxer plus one AAC encode into `audio.mp4` (`AAC_OUTPUT_ARGS`, `+faststart`) under `merge_timeout(audio_secs)`. It then deletes `.checkpoints/`.
- The stop flow (`recording/stop.rs`) wraps `save_recording_only` in `save_timeout(finalize_budget)`. It probes the result's duration, and `build_audio_warning` uses `failed_checkpoints` to emit `recording-audio-warning`.
- Recovery (`recover_audio_from_checkpoints`, `has_audio_checkpoints`, `cleanup_checkpoints`) works on `.checkpoints/`: FLAC is encoded once, legacy `audio_chunk_*.mp4` is stream-copied.

**Spike** (ffmpeg 8.1.2, dev machine; scripts kept outside the repo):

| Check | Result |
|---|---|
| fMP4 `+empty_moov+default_base_moof -frag_duration 2000000`, no `-flush_packets` | Killed after 40 s fed: file is 28 bytes (ftyp only). Fragments are buffered in ffmpeg until exit. |
| Same plus `-flush_packets 1` | Killed after 40 s fed: 38.1 s decodable, click positions correct. |
| `-use_editlist 1` | No effect: the fMP4 still starts with 1024 samples of priming. |
| Normal close, then `-c copy +faststart` remux | Decodes to fed + 1024 frames, clicks +1024 samples late. |
| Remux with input `-itsoffset -1024/48000` | Exactly the fed frame count, clicks at offset 0. |
| One hour through the fMP4 path | Encode 24.5 s (spread over the session in production), file 35 MB, remux 0.6 s. |

## Goals / Non-Goals

**Goals:**
- Stop time for audio no longer grows with encoder speed.
- One lossy encode, sample-exact from sample 0 (spec `audio-encoding`).
- Crash loss bounded by one fragment.
- `recording_saver.rs`, the stop flow, IPC and the frontend keep their shape.

**Non-Goals:**
- Running the audio finalize in parallel with the transcription drain or the diarization finalize in `stop.rs`. That is a separate, smaller change.
- Playing the recording while it is being recorded.
- Changing codec settings, the stereo layout, or the mixer.
- Killing the encoder when the app dies. On a crash, the child seeing EOF on stdin and closing its file cleanly is the behaviour we want.

## Decisions

### D1: One ffmpeg per session, started on the first chunk

The encoder runs `ffmpeg -f f32le -ar 48000 -ac 2 -i pipe:0 <AAC args> -movflags +empty_moov+default_base_moof -frag_duration 2000000 -flush_packets 1 -f mp4 .checkpoints/stream_NNN.mp4`. The codec arguments (`-c:a aac -q:a 0.7 -profile:a aac_low`) are the ones `AAC_OUTPUT_ARGS` already uses, without `+faststart`, which needs a seekable finished file. They live in a new constant beside it, so the bitrate requirement keeps holding.

It is spawned lazily on the first `add_chunk`, not in `new`. A spawn failure then goes through the failure path in D3 instead of failing meeting-folder setup, and a session with no audio starts no process.

`-flush_packets 1` is required: without it nothing reaches the disk until ffmpeg exits (spike). 2 s fragments cost ~100 bytes of `moof` each, about 180 KB/h. That leaves the one-hour file well under the 50 MB bound.

Alternatives:
- **Plain MP4 written directly**: unreadable without `moov` after a crash.
- **MP3**: survives truncation, but changes the container every consumer of `audio.mp4` reads, and the spec requires AAC-LC MP4.
- **In-process encoder (Rust AAC crate)**: adds a dependency and a second AAC implementation next to the ffmpeg one used everywhere else.

### D2: A writer thread owns stdin; `add_chunk` awaits a bounded channel

- `IncrementalAudioSaver` holds a `tokio::mpsc::Sender<Vec<f32>>` with a small capacity (16 chunks) and the writer thread's join handle.
- `add_chunk` becomes `async` and awaits `send`. Its only production caller is the accumulation task, which already awaits the saver lock. Backpressure flows to the existing `mpsc(128)`, whose overflow is already logged and reported.
- The writer thread loops on `blocking_recv`. It sanitizes non-finite samples (the same rule as `encode_pcm`, shared through a helper) and calls `write_all` on the child's stdin.
- Counters live in the saver: frames sent (for `audio_secs`) and encoder failures (D3).

Alternative: write from the async task with `tokio::process`. Rejected: the watchdog in D3 needs a write it can interrupt by killing the child, and a std thread blocked in `write_all` gives that directly.

### D3: Encoder failure = kill, count, start the next stream file

- **Exit or broken pipe**: `write_all` returns an error. The writer kills and reaps the child, increments `encoder_failures`, drops that chunk, and spawns `stream_<n+1>.mp4` for the next chunk.
- **Hang**: the writer stores the start time of the current write in an atomic. A watchdog thread checks it every second. If one write has been blocked for longer than `STREAM_WRITE_TIMEOUT` (10 s), the watchdog kills the child through a shared `Arc<Mutex<Child>>`. The blocked write then fails and takes the exit path above.
- **Spawn failure**: counted like an exit. The chunk is dropped and the spawn is retried on the next chunk. After 3 failures in a row (spawn or write, with no successful write between), the writer stops retrying for the session and drops chunks while counting them, so the pipeline never blocks on a saver that cannot write. Counting write failures too stops a restart loop when ffmpeg starts but dies at once, for example on an unwritable folder.
- `failed_checkpoints`, as exposed by `get_failed_checkpoints` and `get_stats`, now returns `encoder_failures`. The field name in the `recording-audio-warning` payload and `recording.ts` stays, so the frontend needs no change. `build_audio_warning` already treats a non-zero value as partial audio.

Audio sent to a dead encoder is lost: up to one fragment plus the dropped chunk. The rest of the file is shifted earlier by that amount, as a dropped 30 s checkpoint shifts it today. The duration check surfaces it. Padding the next stream file with the lost duration was rejected: the writer cannot know how much of the in-flight data ffmpeg had already written.

### D4: Finalize = close, wait, remux with the priming trimmed

1. Drop the sender. The writer sees `None`, drops stdin, and waits for the child to exit, bounded by `ENCODE_TIMEOUT` (60 s; normally under 1 s). On expiry the child is killed. The fragments already on disk are still usable, so finalize continues.
2. Write `.checkpoints/stream_list.txt` with the stream files in index order. Run `ffmpeg -itsoffset -0.0213333 -f concat -safe 0 -i stream_list.txt -c copy -movflags +faststart -f mp4 audio.mp4` through `run_ffmpeg_with_timeout` under `MERGE_TIMEOUT` (120 s fixed: a copy is I/O bound, 0.6 s per hour measured).
3. On success, delete `.checkpoints/` as today. On failure, keep it, so recovery can retry, and return the error.

The negative `-itsoffset` of exactly 1024 / 48000 s makes the mp4 muxer write an edit list that skips the native AAC encoder's fixed 1024-sample priming. It applies once to the concatenated input, so later stream files (after a restart) keep their own priming: +1 frame per restart, which the spec allows. A single stream file goes through the same one-entry list, so there is one code path.

`finalize_budget` becomes `ENCODE_TIMEOUT + MERGE_TIMEOUT`, independent of length. `merge_timeout(audio_secs)` stays for legacy FLAC recovery.

Alternative: trim by re-encoding or with `-ss`. Rejected: re-encoding is what this change removes, and `-ss` with `-c copy` is not sample-exact.

### D5: Recovery reads stream files first

- `select_checkpoints` learns a third pattern, `stream_<n>.mp4`, which wins over `audio_chunk_<n>.flac` and `audio_chunk_<n>.mp4`. A folder never mixes them, but the order makes the choice deterministic.
- `recover_audio_from_checkpoints` runs the D4 remux for stream files, the existing FLAC encode for FLAC, and the existing copy merge for legacy AAC.
- `estimated_duration_seconds` for stream files comes from probing the recovered file. `probe_audio_duration` moves from `recording_saver.rs` to `encode.rs` so both callers can use it. The `count × 30 s` estimate is kept for checkpoint folders.
- `has_audio_checkpoints` and `cleanup_checkpoints` need no logic change beyond `select_checkpoints`.

### D6: How it is verified

- **Saver integration tests** (ffmpeg on PATH, like the existing ones):
  - Clicks fed across ~70 s land within one frame in `audio.mp4`, with the frame count equal to fed (reuses `clicked_chunks` and `assert_clicks_on_time`).
  - The stream file is decodable before finalize while the encoder is still running.
  - A killed encoder mid-session yields two stream files, `get_failed_checkpoints() == 1`, and a finalized file containing audio from both.
  - Recovery of a folder holding only a stream file whose encoder was killed.
  - The existing FLAC and legacy AAC recovery tests stay green.
- **Unit**: `select_checkpoints` ordering with all three patterns. Sanitization helper.
- **Manual**: record ≥ 60 min, stop, and time from stop to `recording-stopped`. Compare `ffprobe` duration with the session. Kill the app 1 min into a recording, then recover through the UI.

## Risks / Trade-offs

- [The ffmpeg process lives for hours, unlike today's 30 s runs] → The D3 watchdog and restart cover hangs and exits, and the encoder failure counter makes them visible.
- [Priming is assumed to be exactly 1024 samples] → True for ffmpeg's native AAC encoder, which the args pin. The click test fails if a future ffmpeg changes it.
- [Concat demuxer over fMP4 inputs] → Only measured with a single input. The restart test in D6 covers two inputs, and the restart path is rare.
- [A process is left running if the app is killed] → It gets EOF, finishes its file and exits. That is the desired crash behaviour.
- [Partial loss after an encoder failure shifts later audio earlier] → Same class of behaviour as today's dropped checkpoint. Surfaced by the existing duration warning.

## Migration Plan

- No data migration. Existing `audio.mp4` files are untouched. `.checkpoints/` folders left by older versions are recovered by the unchanged FLAC and AAC paths.
- Rollback: reverting the change brings back FLAC checkpoints. A folder left with stream files by the new version would then not be recognised by the old recovery code. That only matters for a crash that happened right before a downgrade.
