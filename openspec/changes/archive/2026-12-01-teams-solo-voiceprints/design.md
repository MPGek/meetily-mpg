# Design

## Context

See proposal.md for why. The current state this design builds on:

- The live stop path in `engine.rs` runs in this order: cluster recognition (`persist_and_recognize_session`), storing Teams activity, `split_rows_at_teams_turns`, per-row voice recognition (`recognize_transcript_rows`), the Teams naming pass (`attribute_from_teams_logged`), then the user's live bindings (`rebind_cluster`) and overrides (`enroll_override_ground_truth`).
- `attribute_from_teams_with` also runs at re-match, after offline passes and after Enhance (`clusters.rs` refresh path), always with cached embeddings rather than the session buffer.
- `meeting_local_prototypes` (teams-speaker-turns D4b) already picks a participant's single-speaker audio: an embedding counts when at least 80% of it lies in a `Timeline::partition` stretch whose only speaker is that participant. `partition` compensates the display lag and returns stretches on the audio clock.
- `enroll_embeddings_from_buffer_outcome` already does what an enrollment from chunk embeddings needs: windowed selection, best-K=8, the coherence guard, skipping held duplicates, clip cutting and the per-person cap.
- `speaker_embeddings` has `is_verified` but no record of where a prototype came from. Today every prototype comes from a user action.

## Goals / Non-Goals

**Goals:**
- Turn the D4b selection into stored voiceprints with as little new code as possible, reusing the existing enrollment path.
- Keep Teams voiceprints from displacing anything the user made or verified.

**Non-Goals:**
- Any change to how Teams names rows or clusters, or to display-name resolution.
- Tuning the 80% share or the K=8 limit. They are reused as they are, and the replay task below only checks the result.

## Decisions

### D1. Selection reuses D4b, not `sole_speaker`
`meeting_local_prototypes` is split into a selection step that returns each participant's solo embeddings, and the existing cap-and-convert step. Both overlap decisions and the new enrollment call the selection step.
- Rejected: `sole_speaker`, which counts a participant who covers only 50% of a window. That is fine for a label but lets Teams' 1.6 s indicator hold at handovers into training data.

### D2. Cluster label from the overlapping row; one enrollment per (participant, cluster)
Each solo embedding takes the cluster of the system row it overlaps most. An embedding that overlaps no row is skipped, which also drops lit tiles over noise that ASR never transcribed. Enrollment runs once per (participant, cluster) group, with a window spanning the whole recording.
- Why: `demote_foreign_prototypes` and reject-demotion key on meeting and cluster, so provenance has to be the real cluster. That is also what makes "a user's cluster binding demotes Teams voiceprints" work with no new code.
- Rejected: one call per participant tagged with their dominant cluster. It is fewer calls but leaves wrong provenance on mixed participants.

### D3. Reuse buffer enrollment with a Teams flag
`enroll_embeddings_from_buffer_outcome` gains a `from_teams: bool` parameter that goes into the insert. The public `enroll_embeddings_from_buffer` wrapper passes `false`, so its callers (the ground-truth overrides) do not change.
- Rejected: a separate insert path. It would duplicate the guard, duplicate skip, clips and cap.

### D4. A separate stop-only function, called before row recognition
New `enroll_teams_solo(pool, meeting_id, sys_embeddings)` in `persist/teams.rs`. It loads activity through `ensure_activity`, builds the `Timeline`, lists system rows, maps participants with `registry_speaker_for` (the same mapping the naming pass uses), skips `is_room` speakers, then enrolls per D2. `engine.rs` calls it only when `teams_stored`, right after `split_rows_at_teams_turns` and before `recognize_transcript_rows`. Failures are written to the Teams session log and do not stop the save, as with `attribute_from_teams_logged`.
- Why not inside `attribute_from_teams_with`: that pass runs after row recognition, so same-meeting rows would not benefit. It also runs at re-match and Enhance, which would bring rejected voiceprints back.
- Cluster recognition (`persist_and_recognize_session`) runs earlier and does not see the new prototypes. That is acceptable: Teams cluster binding replaces auto bindings anyway.

### D5. `from_teams INTEGER NOT NULL DEFAULT 0` instead of a free-text source
It mirrors `is_verified`, sorts directly, and is added with a plain `ALTER TABLE ... ADD COLUMN` (no table rebuild). Existing rows get 0, which is correct: they all came from user actions.
- Rejected: a `source TEXT` column. A second kind of source is a non-goal.

### D6. The mark in pruning, duplicates, reconfirm and verify
- `enforce_prototype_cap` prunes `ORDER BY is_verified ASC, from_teams DESC, duration_secs ASC`.
- `collapse_duplicate_prototypes` keeps its ranking, so the verified copy is still the one kept. A follow-up update, built like the clip-donor update, sets `from_teams = 0` on the kept row when any copy in its group has 0.
- `reconfirm_voiceprint` sets `from_teams = 0`. `verify_voiceprint` does not touch it.
- `verify_speaker` gets `teams_only: bool`, which adds `AND from_teams = 1`.

### D7. Browser
`VoiceprintRow` gains `from_teams` (a number, like `is_verified`). `SpeakerVoiceprints` gains `teams_unverified_count`, computed in Rust next to `unverified_count`. The browser shows a small "Teams" badge on rows, the count in the header, and a "Verify all Teams" button next to "Verify all" while the count is above 0. Existing handlers and the refresh path are reused.

## Risks / Trade-offs

- [The indicator starts 0.5-1.8 s late, so up to 20% of an accepted embedding can be the previous speaker] → The coherence guard drops clear outliers, and the user reviews on the page. The replay task measures how often enrolled samples agree with the person's voice before release.
  - Measured on 2026-11-27 (task 4.1) on a copy of `meeting-898aae81`, using its 152 cached system embeddings; the stop path has the full buffer. Results: 76 voiceprints enrolled for 7 participants (2-23 each), 4 left out by the guard.
  - Against the registry before the meeting: 37 best-match their own person at or above τ=0.68 (some of those against this meeting's earlier user prototypes), and 34 match nobody. That second group is new evidence; Yury Kitsin and Dmitry Roy had none.
  - 5 of 76 (7%) best-match another person, all just over τ (0.69-0.79). Examples: Alexander Shingel → Pavel Krylatov / Mikita Peuneu 0.77; Dmitry Roy → Ivan Shingel 0.79.
  - Those 5 are the rows the browser's existing suspect flag targets, so they stay reviewable. The guard alone does not catch them.
- [A shared account or an unmarked meeting room gives a person a consistent wrong voice that the guard cannot see] → Reject, Replace, or marking the account as a room on the page.
- [A live single-block override inside a Teams stretch does not demote Teams voiceprints from that window, because ground-truth enrollment does not demote] → Accepted; the voiceprints stay visible as unverified Teams rows to reject.
- [More system-channel prototypes mean more candidates for auto matches in later meetings] → The threshold is unchanged and the allowlist still applies. Pruning keeps Teams voiceprints from outnumbering verified ones beyond the cap.
- [Storage grows by up to 8 clips per participant and cluster per meeting] → The per-person cap of 64 bounds it, and Teams voiceprints are pruned first.
- [Same-meeting voice naming is limited by the expected-speaker allowlist, while Teams naming is not] → As designed. Rows outside the allowlist keep their earlier names.

## Migration Plan

One additive migration (`ADD COLUMN from_teams ... DEFAULT 0`); no backfill. Older meetings gain nothing until they are re-recorded. Rollback is reverting the code: the column is ignored, and nothing reads it outside this change.
