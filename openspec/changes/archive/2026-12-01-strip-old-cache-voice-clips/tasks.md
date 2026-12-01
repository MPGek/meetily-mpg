# Tasks

## 1. Repository

- [x] 1.1 Add `SpeakerRepository::strip_cache_clips_before(pool, cutoff)` in `database/repositories/speaker/voiceprints.rs`: it sets `audio_blob`, `audio_codec` and `audio_sample_rate` to NULL on rows with `speaker_id IS NULL`, a clip, and `created_at < cutoff`, and returns the number of rows changed. Verify: `strip_cache_clips_before_keeps_recent_caches_and_prototypes` passes in `cargo test --lib strip_cache_clips` (old cache stripped, recent cache and prototype keep clips, no row deleted).

## 2. Startup

- [x] 2.1 In `database/setup.rs`, after the database initializes on a normal launch, spawn a background task that calls it with `now - 30 days` and logs the count or the error. Verify: `cargo test --lib -- strip_cache_clips purge_unconfirmed` passes (7 passed on 2026-12-01); the log line after a real launch is checked in 3.1.

## 3. Integration

- [ ] 3.1 Live app: launch it against the working database, and in the voiceprint browser check that an old meeting's cache rows show no stored clip (or play from the meeting file) while a recent meeting's rows still play. Verify: the app log shows `Stripped voice clips from N cache voiceprint(s) older than 30 days` (N was 8105 on 2026-11-30), and a read-only query finds no clip-carrying cache row older than 30 days. The first launch strips those clips irreversibly; copy the database first if they matter.
