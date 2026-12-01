# Tasks

## 1. Speaker-set partition of the timeline

- [x] 1.1 `teams/activity.rs`: add `Stretch { start, end, speakers }`, `Timeline::partition(start, end)` and `MIN_STRETCH_S` = 1.0 (design D1). The partition is lag-compensated, applies the mute tie-break to every multi-speaker set, drops empty stretches and merges short ones into the longer neighbour. Verify with unit tests: two speakers back to back, a 0.6 s flicker merged, an overlap stretch, a muted co-speaker dropped. Run `cargo test --lib teams::activity`.

## 2. Split system rows at Teams speaker changes

- [x] 2.1 Migration `20261113000000_teams_speaker_turns.sql`: `speakers.is_room INTEGER NOT NULL DEFAULT 0` and `transcripts.speaker_teams_count INTEGER`. Verify that the migration test pattern in `repositories/speaker/teams.rs` runs it on an existing schema.
- [x] 2.2 `persist/teams.rs`: `split_rows_at_teams_turns(pool, meeting_id)` (design D2). It feeds partition stretches as `LabeledSpan`s to `split_tokens_by_speaker`, rewrites the first piece in place and inserts `{id}_t{n}`, all in one transaction. Rows without tokens, rows with an override and microphone rows are skipped. Verify with tests: a row cut at a change keeping all words in order, a word straddling the cut kept whole, a flicker not cut, an override row not cut, a second run producing no new rows.
- [x] 2.3 Wire the split before row recognition: in `engine.rs::persist_session` (write activity → split → `recognize_transcript_rows` → attribute) and at the start of `persist/clusters.rs::refresh_transcript_row_matches`. Verify by extending `persist_session_applies_teams_below_live_user_bindings`, or a sibling engine test, with a two-speaker row that ends up as two rows with two Teams names. Also verify that a meeting without activity is unchanged.
- [x] 2.4 Cut points follow Teams' late indicator (design D2, requirement "Split points follow Teams' late indicator"; from the user's report on `meeting-c410b243` at 639 s). `attribution::turn_spans` builds one span per speaker turn: several-lit stretches go to whoever then speaks alone, and each cut moves back to the longest pause ≥ 0.2 s within 2 s before the new indicator. The row start counts as a pause only for a speaker lit before the row (`Timeline::speaking_at`); `split_rows_at_teams_turns` passes the pause before the row. Verify with the 6 `turn_spans` unit tests in `attribution.rs` (late indicator, handover, backchannel, pause snap, no pause, speaker lit within the row) and `a_reply_after_a_pause_is_not_given_to_the_held_indicator` in `persist/teams.rs`; replay the 77-min call (8.3 recipe) and check 900 s and 3874 s.

## 3. Overlap rows

- [x] 3.1 `teams/attribution.rs`: a pure `choose_overlap(candidates, scores) -> Option<(participant, score)>` with `OVERLAP_MIN_MARGIN` = 0.05 and `OVERLAP_MIN_SCORE` = 0.35, and the row rule that marks a row as overlap with its count (design D4). Verify with unit tests: a clear winner, a tie within the margin, a winner below the floor, a non-candidate never returned.
- [x] 3.2 `persist/teams.rs`: build the candidate prototypes (registry prototypes of the candidate ids ignoring the allowlist, plus meeting-local embeddings ≥ 80% inside each candidate's single-speaker stretches, at most 32 each). Score each overlap row's own system embeddings and write `speaker_teams_id/score` and `speaker_teams_count`. Verify with a DB test: an overlap row decided by in-meeting audio only, and a row matching a third registry speaker best that is still not named after them.
- [x] 3.3 Keep unsupported overlap matches on re-match (design D4): `clear_meeting_teams_matches` keeps rows with `speaker_teams_count >= 2` that the new pass found no embeddings for. Verify with a test: an overlap name set at stop survives a refresh with an empty cache. Run `cargo test --lib persist::teams`.

## 4. Meeting-room accounts (backend)

- [x] 4.1 Repository: `set_speaker_room(id, bool)`, `is_room` on the speaker model and `list_speakers`, `room_speaker_ids(pool)`. Command `set_speaker_room(speaker_id, is_room, meeting_id: Option)`, registered in `lib.rs`; when given a meeting it runs `refresh_transcript_row_matches`. Verify with a repository test that the flag round-trips.
- [x] 4.2 Stop-time and re-match rules (design D5): a room's row match only when the row has no voiceprint row match; no cluster binding; excluded from overlap candidates and from meeting-local prototypes; an overlap with a room is left to voiceprints. Verify with tests in `persist/teams.rs` (person in room recognized, unknown person shows the room, room cluster not bound, room plus Ivan overlap left alone) and in `attribution.rs` for the cluster rule.
- [x] 4.3 Live: `TeamsActivity.rooms` loaded in `lifecycle.rs` from the registry (both name orders, normalised) before `start_teams_observer`; `apply_teams_name` skips a room. Verify with a test in `processor.rs::teams_naming_tests` that a room sole speaker leaves the turn unchanged.

## 5. Frontend

- [x] 5.1 IPC and types: `setSpeakerRoom` in `lib/ipc/speakers.ts`, `is_room` on `Speaker`, `speaker_teams_count` on the transcript type and the display select (`TRANSCRIPT_DISPLAY_SELECT` gains the column). Verify with `npx tsc --noEmit`.
- [x] 5.2 `VoiceprintBrowser.tsx`: a "Meeting room" toggle per speaker. Verify that toggling calls `setSpeakerRoom` without a meeting id and the list shows the new state. Add a bun test if the component has one, otherwise check by hand under 8.1.
- [x] 5.3 `VirtualizedTranscriptView.tsx`: a "Meeting room" item in the speaker popover for Teams-named or room blocks, which calls `setSpeakerRoom` with the meeting id and reloads the transcript. Also the `×N` count badge with the tooltip "Teams showed N people speaking". Verify with `bun test tests/` and tsc.

## 6. Activity file in the meeting folder

- [x] 6.1 `teams/activity.rs`: `TeamsActivity::events()` returns the change events plus `covered_until`, and `TeamsActivity::from_events()` replays them (design D6). Add a `teams/activity_file.rs` with the version-1 serde types, `write_atomic(folder, …)` (temporary file then rename) and `read(folder)`, which rejects unknown versions. Verify with unit tests: the round trip `from_events(events()).rows() == rows()` over generated frames that include gaps, bridged flickers and an open interval at the end; a corrupt file and version 2 are rejected; the interval backfill turns interval edges into events.
- [x] 6.2 Stop path: `stop_teams_observer` also returns events and `covered_until`; `OnlineSessionData` carries them; `persist_session` writes `teams-activity.json` to the meeting's `folder_path` after the database rows and logs a failed write without failing persist. Verify with an engine test using a temporary folder that the file exists and its derived rows equal the stored ones.
- [x] 6.3 `persist/teams.rs::ensure_activity` runs before the split and attribution. With no database rows and a file present it imports the file; with database rows and no file it backfills the file with `source: "intervals"`; a bad file is logged and the meeting is treated as having no activity. Verify with tests: names restored after deleting `meeting_teams_activity` rows, an older meeting gets a file, a corrupt file leaves the meeting as without Teams. Run `cargo test --lib teams`.

## 7. Enhance keeps word tokens

- [x] 7.1 `retranscription.rs`: `transcribe_segment` uses `transcribe_audio_with_tokens` for Whisper (prompt `None`) and Parakeet. It shifts tokens by the segment start and carries them through `create_transcript_segments*` into `TranscriptSegment.tokens` and the `INSERT` (with a `tokens` column) in `update_meeting_transcripts` (design D7). Verify with a unit test on the shift and segment building. The token calls decode with the same parameters and text cleanup as the text-only calls (diffed in code), so the text cannot change. The by-hand check on a real meeting moved to 8.2.
- [x] 7.2 Verify that after Enhance the automatic speaker analysis splits a cross-speaker system row at a word boundary, and on a meeting with Teams activity at Teams speaker changes. Use a DB test that calls `refresh_transcript_row_matches` on rows inserted the way retranscription now inserts them.

## 8. Integration checks

- [ ] 8.1 Manual, live app (release build, Teams toggle on): a call with at least 3 remote people including deliberate talk-over. After stop:
  - rows are cut at speaker changes with whole words;
  - overlap rows show `×2` with one of the two names;
  - the room toggle in a block's menu renames that meeting's room rows;
  - marking a room before the next call keeps its live turns on voiceprint names;
  - the meeting folder holds `teams-activity.json`.
- [ ] 8.2 Manual: on that meeting run Enhance. Teams names and splits come back, the text matches the pre-change Enhance of the same meeting, and the rows carry tokens (`SELECT COUNT(*) FROM transcripts WHERE meeting_id=? AND tokens IS NOT NULL`). Then, on a copy of the database with that meeting's `meeting_teams_activity` rows deleted, run Enhance again: names are restored from the file.
- [x] 8.3 Offline replay on a copy of the 77-minute meeting `meeting-898aae81` (DB-copy recipe). Run re-match (this also backfills its file), then count:
  - system rows before and after the split;
  - rows named by Teams;
  - overlap rows decided vs left;
  - Teams vs voiceprint agreement on single-speaker pieces.

  Record the numbers in this file and tune `MIN_STRETCH_S` / `OVERLAP_*` if needed.
- [x] 8.4 `graphify update .` after the code changes.

## 9. Diagnostics

- [x] 9.1 (design D8, requirement "The session log explains missing Teams names") `teams-observer.log` explains a machine where Teams naming does nothing (user report 2026-11-16: a release build worked here, not on another computer). It logs:
  - the app version and marked rooms at start, and why a recording runs without observation (diarization mode, no system device);
  - each change of scan outcome: TeamsWebView windows, menu items, tiles, other Teams-titled windows, and up to 4 menu items not read as tiles (a localised Teams lacks the English "Context menu is available");
  - participant list changes, the first speaking indicator, and scan errors.

  Verify: `cargo test --lib teams` passes; on the other computer a recording leaves these lines in `%APPDATA%\com.meetily.ai\logs\teams-observer.log`.

## Workflow follow-up

- Archive the change after 8.1 and 8.2 are done or explicitly deferred, syncing `teams-speaker-attribution` and `source-labeled-retranscription`.

Notes (2026-11-13):
- 8.3: on a copy of `meeting-898aae81` (77 min), using the ignored test `persist::teams::tests::replay_teams_turns_on_a_real_meeting` (MEETILY_VERIFY_DB / MEETILY_VERIFY_MEETING, the copy's folder_path is cleared so nothing is written to the real folder):
  - **First rule (cut at every change of the speaker set):** 427 → 649 system rows, 171 overlap rows, median 2.0 s, half ≤ 2 s. Activity shows handover overlaps with a median of 1.6 s (indicator hold). For short lit tiles inside someone else's speech, voice picked the main speaker 49 of 58 times. So the rule was changed to cut only at changes of the sole speaker (design D2, spec scenario "Indicator held over a handover").
  - **Final rule:**
    - system rows 427 → 455; no new ≤ 1 s rows (33 before and after);
    - Teams-named rows 354 → 424 (3048 s → 3321 s of speech);
    - 34 overlap rows (median 3.2 s), 16 decided by voice;
    - single rows where Teams and the cache-based voiceprint both have a name: 118, agreeing in 79. Aliases such as "Alexander Shingel"/"Alex Shingel" count as disagreement, and the cache-only re-match recognizes fewer rows than stop time did.
  - `MIN_STRETCH_S` and `OVERLAP_*` are not tuned: there is no ground truth for the 34 overlap rows.
- 7.1: the by-hand Enhance text comparison is now part of 8.2.
- 8.4: `graphify update .` run after the code changes.
- 5.2: no component test exists for `VoiceprintBrowser`; the "Meeting rooms" panel is checked by hand under 8.1.
- 2026-11-13, after the user's report: on meeting `meeting-c410b243` at 639 s, Krystsina's «Ну, и там было, получается,» was named Alexander.
  - Cause: Alexander's indicator was held about 3 s after he stopped, and Krystsina was lit 1.8 s late.
  - Fix: `attribution::turn_spans` (design D2, new requirement "Split points follow Teams' late indicator"). Overlap stretches go to whoever then speaks alone; cuts move back to the longest pause within 2 s before the new indicator; the row start counts only for a held-over speaker. Tested by `a_reply_after_a_pause_is_not_given_to_the_held_indicator` plus 5 unit tests.
  - Replay on the 77-min call:
    - 454 rows, 421 Teams-named, 32 overlap rows (12 decided);
    - 900 s and 3874 s are now split at the right word;
    - 2629 s moved wholly to Dmitry Roy (ambiguous).
  - Already-split rows of past meetings are not re-merged; the fix applies to new recordings and to rows still whole.
  - This meeting's system words carry no real timings (1800 Whisper tokens, evenly spread, none refined), so only row starts are real pauses.
