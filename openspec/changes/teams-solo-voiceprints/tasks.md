# Tasks

## 1. Teams mark in storage (D5, D6)

- [x] 1.1 Add migration `frontend/src-tauri/migrations/20261127000000_voiceprint_from_teams.sql` with `ALTER TABLE speaker_embeddings ADD COLUMN from_teams INTEGER NOT NULL DEFAULT 0`; verify `cargo test --lib speaker` still passes and an existing row reads `from_teams = 0`
- [x] 1.2 Add a `from_teams: bool` parameter to `enroll_embeddings_from_buffer_outcome` and write it in the insert; the `enroll_embeddings_from_buffer` wrapper passes `false`. Update the two direct `_outcome` test calls; verify with a test that a `true` call stores `from_teams = 1`
- [x] 1.3 In `enforce_prototype_cap`, prune `ORDER BY is_verified ASC, from_teams DESC, duration_secs ASC`; verify with tests for both "Cap pruning removes Teams voiceprints first" scenarios
- [x] 1.4 In `collapse_duplicate_prototypes`, after the clip-donor update, set `from_teams = 0` on the kept row when any copy in its group has 0; verify with a test for "User copy wins over a Teams copy", including a verified Teams copy plus an unverified user copy (kept row verified and unmarked)
- [x] 1.5 `reconfirm_voiceprint` sets `from_teams = 0`, and `verify_speaker` takes `teams_only: bool` (`AND from_teams = 1` when true). Update callers in `speaker_commands.rs` with an optional `teams_only` argument; verify with tests for "Reconfirm clears the mark", "Verified Teams voiceprint keeps its mark" and "Verify only Teams voiceprints"

## 2. Stop-time Teams enrollment (D1, D2, D4)

- [x] 2.1 Split `meeting_local_prototypes` in `persist/teams.rs` into a solo-selection step (participant -> embeddings at least 80% inside their single-speaker stretches) and the existing cap/convert step; verify the existing overlap tests in `persist/teams.rs` pass unchanged
- [x] 2.2 Add `enroll_teams_solo(pool, meeting_id, sys_embeddings)`: `ensure_activity`, `Timeline`, `list_system_rows`, participants through `registry_speaker_for`, skip `is_room`. Give each solo embedding the cluster of the system row it overlaps most and skip embeddings with no row. Call `enroll_embeddings_from_buffer_outcome(..., from_teams = true)` once per (participant, cluster) over the whole recording, and log enrolled/dropped counts with `session_log`. Verify with tests for "Solo speech enrolled", "Overlap not enrolled", "Meeting room not enrolled", "Audio without a transcript row not enrolled" and "One-to-one call"
- [x] 2.3 Call it from the live stop path in `engine.rs` when `teams_stored`, after `split_rows_at_teams_turns` and before `recognize_transcript_rows`; a failure is logged and the save continues. Verify with an engine test for "Row without Teams evidence recognized from the same meeting" and a test that the live-rename path leaves Ivan no voiceprint from the renamed cluster ("Live rename overrides Teams")
- [x] 2.4 Verify re-match and Enhance enroll nothing: a test that runs `attribute_from_teams` / the refresh path on a meeting with Teams activity and asserts no new `from_teams = 1` rows ("Re-match enrolls nothing")
- [x] 2.5 Run `graphify update .` and `cargo test --lib` in `frontend/src-tauri`; verify all tests pass

## 3. Voiceprint browser (D7)

- [x] 3.1 Return `from_teams` on `VoiceprintRow` and `teams_unverified_count` on `SpeakerVoiceprints` in `voiceprints.rs` (both listing queries); verify with a `list_voiceprints` test for "Badge and count shown" and "Speaker without Teams voiceprints"
- [x] 3.2 Add the fields to `frontend/src/lib/ipc/speakers.ts` and `teamsOnly` to `VerifySpeakerArgs`. In `VoiceprintBrowser.tsx`, show a "Teams" badge on marked rows, the unverified Teams count in the speaker header, and a "Verify all Teams" button while that count is above 0, reusing the existing verify handler and refresh; verify with `npx tsc --noEmit` in `frontend`

## 4. Check on real data

- [x] 4.1 Replay on a DB copy of `meeting-898aae81` (recipe in the teams-speaker-turns notes: `MEETILY_VERIFY_DB=<copy> MEETILY_VERIFY_MEETING=<id>`), with a new ignored test that runs `enroll_teams_solo` from the cached system embeddings. Record per participant how many voiceprints were enrolled, how many the guard dropped, and how many best-match a different registry speaker; write the numbers into this change's design.md under Risks
- [ ] 4.2 Manual: record a Teams call with two or more remote participants, then check in the voiceprint browser that their Teams voiceprints have badges and counts, "Verify all Teams" verifies only those, and rejecting one lowers the count

## Workflow follow-up

- Archive the change after 4.1 and 4.2 are done.
