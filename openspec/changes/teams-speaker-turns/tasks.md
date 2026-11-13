# Tasks

## 1. Speaker-set partition of the timeline

- [ ] 1.1 `teams/activity.rs`: add `Stretch { start, end, speakers }`, `Timeline::partition(start, end)` and `MIN_STRETCH_S` = 1.0 (design D1). The partition is lag-compensated, applies the mute tie-break to every multi-speaker set, drops empty stretches and merges short ones into the longer neighbour. Verify with unit tests: two speakers back to back, a 0.6 s flicker merged, an overlap stretch, a muted co-speaker dropped. Run `cargo test --lib teams::activity`.

## 2. Split system rows at Teams speaker changes

- [ ] 2.1 Migration `20261113000000_teams_speaker_turns.sql`: `speakers.is_room INTEGER NOT NULL DEFAULT 0` and `transcripts.speaker_teams_count INTEGER`. Verify that the migration test pattern in `repositories/speaker/teams.rs` runs it on an existing schema.
- [ ] 2.2 `persist/teams.rs`: `split_rows_at_teams_turns(pool, meeting_id)` (design D2). It feeds partition stretches as `LabeledSpan`s to `split_tokens_by_speaker`, rewrites the first piece in place and inserts `{id}_t{n}`, all in one transaction. Rows without tokens, rows with an override and microphone rows are skipped. Verify with tests: a row cut at a change keeping all words in order, a word straddling the cut kept whole, a flicker not cut, an override row not cut, a second run producing no new rows.
- [ ] 2.3 Wire the split before row recognition: in `engine.rs::persist_session` (write activity → split → `recognize_transcript_rows` → attribute) and at the start of `persist/clusters.rs::refresh_transcript_row_matches`. Verify by extending `persist_session_applies_teams_below_live_user_bindings`, or a sibling engine test, with a two-speaker row that ends up as two rows with two Teams names. Also verify that a meeting without activity is unchanged.

## 3. Overlap rows

- [ ] 3.1 `teams/attribution.rs`: a pure `choose_overlap(candidates, scores) -> Option<(participant, score)>` with `OVERLAP_MIN_MARGIN` = 0.05 and `OVERLAP_MIN_SCORE` = 0.35, and the row rule that marks a row as overlap with its count (design D4). Verify with unit tests: a clear winner, a tie within the margin, a winner below the floor, a non-candidate never returned.
- [ ] 3.2 `persist/teams.rs`: build the candidate prototypes (registry prototypes of the candidate ids ignoring the allowlist, plus meeting-local embeddings ≥ 80% inside each candidate's single-speaker stretches, at most 32 each). Score each overlap row's own system embeddings and write `speaker_teams_id/score` and `speaker_teams_count`. Verify with a DB test: an overlap row decided by in-meeting audio only, and a row matching a third registry speaker best that is still not named after them.
- [ ] 3.3 Keep unsupported overlap matches on re-match (design D4): `clear_meeting_teams_matches` keeps rows with `speaker_teams_count >= 2` that the new pass found no embeddings for. Verify with a test: an overlap name set at stop survives a refresh with an empty cache. Run `cargo test --lib persist::teams`.

## 4. Meeting-room accounts (backend)

- [ ] 4.1 Repository: `set_speaker_room(id, bool)`, `is_room` on the speaker model and `list_speakers`, `room_speaker_ids(pool)`. Command `set_speaker_room(speaker_id, is_room, meeting_id: Option)`, registered in `lib.rs`; when given a meeting it runs `refresh_transcript_row_matches`. Verify with a repository test that the flag round-trips.
- [ ] 4.2 Stop-time and re-match rules (design D5): a room's row match only when the row has no voiceprint row match; no cluster binding; excluded from overlap candidates and from meeting-local prototypes; an overlap with a room is left to voiceprints. Verify with tests in `persist/teams.rs` (person in room recognized, unknown person shows the room, room cluster not bound, room plus Ivan overlap left alone) and in `attribution.rs` for the cluster rule.
- [ ] 4.3 Live: `TeamsActivity.rooms` loaded in `lifecycle.rs` from the registry (both name orders, normalised) before `start_teams_observer`; `apply_teams_name` skips a room. Verify with a test in `processor.rs::teams_naming_tests` that a room sole speaker leaves the turn unchanged.

## 5. Frontend

- [ ] 5.1 IPC and types: `setSpeakerRoom` in `lib/ipc/speakers.ts`, `is_room` on `Speaker`, `speaker_teams_count` on the transcript type and the display select (`TRANSCRIPT_DISPLAY_SELECT` gains the column). Verify with `npx tsc --noEmit`.
- [ ] 5.2 `VoiceprintBrowser.tsx`: a "Meeting room" toggle per speaker. Verify that toggling calls `setSpeakerRoom` without a meeting id and the list shows the new state. Add a bun test if the component has one, otherwise check by hand under 6.1.
- [ ] 5.3 `VirtualizedTranscriptView.tsx`: a "Meeting room" item in the speaker popover for Teams-named or room blocks, which calls `setSpeakerRoom` with the meeting id and reloads the transcript. Also the `×N` count badge with the tooltip "Teams showed N people speaking". Verify with `bun test tests/` and tsc.

## 6. Integration checks

- [ ] 6.1 Manual, live app (release build, Teams toggle on): a call with at least 3 remote people including deliberate talk-over. After stop: rows are cut at speaker changes with whole words, overlap rows show `×2` with one of the two names, the room toggle in a block's menu renames that meeting's room rows, and marking a room before the next call keeps its live turns on voiceprint names.
- [ ] 6.2 Offline replay on a copy of the 77-minute meeting `meeting-898aae81` (DB-copy recipe): run re-match, then count system rows before and after the split, rows named by Teams, overlap rows decided vs left, and Teams vs voiceprint agreement on single-speaker pieces. Record the numbers in this file and tune `MIN_STRETCH_S` / `OVERLAP_*` if needed.
- [ ] 6.3 `graphify update .` after the code changes.

## Workflow follow-up

- Archive the change after 6.1 is done or explicitly deferred, syncing `teams-speaker-attribution`.
