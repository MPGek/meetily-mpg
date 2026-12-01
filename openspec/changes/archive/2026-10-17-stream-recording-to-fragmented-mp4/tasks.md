# Tasks

Test command for this change (from `frontend/src-tauri`, ffmpeg on PATH): `cargo test --lib audio::incremental_saver audio::encode audio::recording_saver`.

## 1. Encode helpers

- [x] 1.1 In `audio/encode.rs`, add `AAC_STREAM_ARGS`: the codec arguments of `AAC_OUTPUT_ARGS` without `+faststart`, plus `-movflags +empty_moov+default_base_moof -frag_duration 2000000 -flush_packets 1 -f mp4` (design D1). Add `STREAM_WRITE_TIMEOUT` (10 s) and `AAC_PRIMING_FRAMES` (1024). Verify it builds and a unit test asserts the stream args share the codec, quality and profile values with `AAC_OUTPUT_ARGS`.
- [x] 1.2 Extract the non-finite-sample replacement from `encode_pcm` into a helper used by both `encode_pcm` and the stream writer. Verify the existing sanitization tests still pass and a new unit test covers NaN, +Inf and −Inf.
- [x] 1.3 Move `probe_audio_duration` from `recording_saver.rs` to `encode.rs` (pub(crate)) and update its caller. Verify `recording_saver` tests pass unchanged.
- [x] 1.4 Add `remux_streams(list_file, output)`: it builds the D4 command (`-itsoffset -AAC_PRIMING_FRAMES/48000 -f concat -safe 0 -i <list> -c copy -movflags +faststart -f mp4 -y <out>`, CREATE_NO_WINDOW on Windows) and runs it through `run_ffmpeg_with_timeout` with `MERGE_TIMEOUT`. Verify it with the click test in 2.6.

## 2. Streaming saver

- [x] 2.1 Add the writer thread to `incremental_saver.rs` (design D2): it owns the child's stdin, keeps the child in `Arc<Mutex<Child>>`, loops on `blocking_recv`, sanitizes and calls `write_all`, and spawns `.checkpoints/stream_<NNN>.mp4` lazily on the first chunk. Remove the 30 s FLAC checkpoint buffering from the live path. Verify with 2.6.
- [x] 2.2 Make `add_chunk` async: it sends the chunk's samples on a bounded `tokio::mpsc` (capacity 16) and adds to the frames-sent counter. Update the call in `recording_saver.rs` accumulation task to `.await`. Verify `cargo build` and that `audio_secs()` equals the fed frames divided by 48 000 in a unit test.
- [x] 2.3 Implement the failure path (design D3): on a write error or child exit, kill and reap the child, increment `encoder_failures`, drop the chunk, and start the next stream file on the next chunk. After 3 consecutive spawn failures, stop retrying and only count dropped chunks. `get_failed_checkpoints` and `get_stats` return `encoder_failures`. Verify with test 2.7.
- [x] 2.4 Add the watchdog: the writer records when the current write started, and a thread kills the child when one write has been blocked longer than `STREAM_WRITE_TIMEOUT`. Verify with a test that injects a stalled encoder (for example a command that never reads stdin) and asserts that a restart happens within ~11 s.
- [x] 2.5 Rewrite `finalize` (design D4): drop the sender, join the writer, which closes stdin and waits up to `ENCODE_TIMEOUT` and kills on expiry. Then write `stream_list.txt`, run `remux_streams` into `audio.mp4`, delete `.checkpoints/` on success and keep it on failure. `finalize_budget` becomes `ENCODE_TIMEOUT + MERGE_TIMEOUT`. Verify that the empty-recording test still returns the "no audio" error.
- [x] 2.6 Replace `test_checkpoint_creation` and `test_merged_checkpoints_keep_the_recorded_timing` with stream equivalents: ~70 s of `clicked_chunks` produce exactly one stream file, `audio.mp4` decodes to the fed frame count, `assert_clicks_on_time` passes (first click included, no +1024 offset), and `.checkpoints/` is gone. Verify the tests pass.
- [x] 2.7 Replace `test_checkpoint_failure_drop_and_continue` with an encoder-kill test: feed 20 s, kill the child, feed 20 s more, and finalize. Two stream files existed, `get_failed_checkpoints() == 1`, and `audio.mp4` contains clicks from both halves. Verify the test passes.
- [x] 2.8 Add a test that the live stream file is decodable before `finalize`: feed 10 s, wait for one fragment, decode `stream_000.mp4` with ffmpeg, and assert at least 6 s of audio. Verify the test passes.

## 3. Recovery

- [x] 3.1 Extend `select_checkpoints` with `stream_<n>.mp4`, preferred over `audio_chunk_<n>.flac`, preferred over `audio_chunk_<n>.mp4`, ordered by numeric `n`. Update `test_checkpoints_are_ordered_by_index_and_flac_wins` and `test_has_audio_checkpoints_accepts_either_format` to cover all three patterns. Verify they pass.
- [x] 3.2 In `recover_audio_from_checkpoints`, route stream files through `remux_streams`. Set `estimated_duration_seconds` from `probe_audio_duration` of the recovered file. Keep the FLAC and AAC paths and the `AudioRecoveryStatus` shape. Verify with a new test that kills the encoder after ~40 s of clicked audio without calling `finalize`, then recovers: at least 37 s are present and the clicks are on time. `test_recovery_of_flac_checkpoints_keeps_the_recorded_timing` and `test_recovery_of_legacy_aac_checkpoints` still pass.

## 4. Integration checks

- [x] 4.1 Run `cargo test --lib`, `cargo clippy` (no new warnings over the baseline) and the frontend typecheck (`pnpm tsc --noEmit` in `frontend`). Verify all pass.
- [ ] 4.2 Manual: record ≥ 60 min with both channels and stop. Note the time from pressing stop to the meeting opening, and the `Successfully merged` / finalize log timings. `ffprobe` duration must be within 0.5 s of the session length, and no `recording-audio-warning` should appear.
- [ ] 4.3 Manual: start a recording, kill the app from Task Manager after ~1 min, restart, and recover the meeting from the recovery dialog. Audio plays up to within ~2 s of the kill, and `.checkpoints/` is removed after the recovery is saved.
- [x] 4.4 Run `graphify update .` from the repo root and verify it completes.

## Workflow follow-up

- Archive the change once 4.2 and 4.3 have been run by hand. If archived before that, record them as open manual checks.
