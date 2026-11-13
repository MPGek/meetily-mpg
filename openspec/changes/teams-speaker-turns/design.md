# Design

## Context

See proposal.md for the motivation. What exists today:

- **Activity.** `teams/activity.rs` stores per-participant speaking and unmuted intervals. They are persisted in `meeting_teams_activity`. `Timeline::sole_speaker(start, end)` answers "one participant ≥ 50% of the window, lag-compensated (`TEAMS_DISPLAY_LAG_S` = 0.8 s)".
- **Stop-time attribution.** `teams/attribution.rs::attribute` names whole rows and binds clusters (60% / 5 s). `persist/teams.rs::attribute_from_teams` writes the result to `transcripts.speaker_teams_id/score` and `meeting_speakers` (`matched_by='teams'`). It runs at the end of `engine.rs::persist_session` and of `persist/clusters.rs::refresh_transcript_row_matches`, which re-match and the offline pass both call.
- **Row split.** System rows carry word tokens in `transcripts.tokens` (JSON, word start/end). `core/timeline.rs::split_tokens_by_speaker(tokens, spans)` already splits a row's tokens over labelled spans and is used by the offline cluster split (`persist/offline_split.rs`). That split rewrites the first piece in place and inserts the others as new rows (`{id}_split{n}`).
- **Row voiceprints.** `recognize_transcript_rows` matches each row's overlapping embeddings against candidate prototypes. At stop it uses every chunk embedding of the session. At re-match it uses the persisted cluster cache, which keeps at most 32 exemplars per cluster.
- **Display order** (`TRANSCRIPT_DISPLAY_SELECT`): override > user cluster > Teams row > Teams cluster > voiceprint row > auto cluster.

Assumptions made without asking (the user did not answer the question):

1. Rows are cut only at stop, re-match and offline. Live rows and the live ASR buffer are not cut at Teams speaker changes.
2. The room mark lives on the registry speaker. It is set from the voiceprint browser and from a block's speaker menu.

## Goals / Non-Goals

**Goals:**
- One Teams speaker per stored system row wherever Teams evidence allows.
- Overlaps decided among the people Teams says were speaking.
- Rooms named by voice.

**Non-Goals:**
- **Live overlap naming.** A live turn with two speakers keeps today's behaviour. Stop-time fixes it.
- **Cutting rows that have no word tokens.**
- **Telling apart several people in one room through Teams.** Only voiceprints and clusters can do that.
- **Enrolling voiceprints from Teams-named rows.**

## Decisions

### D1. The speaker set is derived, not stored

`Timeline::partition(start, end) -> Vec<Stretch { start, end, speakers: Vec<String> }>` cuts a window, lag-compensated, into maximal stretches with a constant set of speaking participants.

- The mute tie-break of `sole_speaker` applies to every set: when two or more speak, those muted throughout the stretch drop out.
- Stretches with an empty set are dropped.
- Stretches shorter than `MIN_STRETCH_S` = 1.0 s are merged into the longer neighbour. Teams updates about once a second, so a shorter stretch is mostly indicator hold time.

The overlap count asked for is `speakers.len()`. It is computed from the stored intervals whenever needed, so no new activity table is added. The only stored copy is `transcripts.speaker_teams_count` (D4), which the UI reads.

**Alternative:** store overlap intervals at stop time. Rejected, because the intervals already contain them and re-match would need to rebuild them anyway.

### D2. Split rows with the existing token splitter

`split_rows_at_teams_turns(pool, meeting_id)` in `persist/teams.rs`:

1. Lists the meeting's system rows with tokens. Rows with `speaker_override_id` are skipped.
2. Partitions each row's window (D1) and turns the stretches into `LabeledSpan`s, one label per distinct speaker set.
3. Calls `split_tokens_by_speaker`. Tokens are atomic, so every cut falls between words.

When it returns more than one block, the row is rewritten exactly as `offline_split.rs` does:
- The first piece stays in place.
- The other pieces are inserted as `{id}_t{n}`, copying `meeting_id`, `timestamp`, `source_device` and `speaker` (cluster label).

The insert and the update share one transaction per meeting.

Running it again is a no-op: a piece with a single speaker set yields one block. Pieces keep their cluster label, so cluster-based display and per-window live overrides (`apply_turn_overrides`) still apply.

It runs before row voiceprint recognition, so new pieces get their own row matches:
- **`persist_session`:** after `persist_and_recognize_session`, the activity is written, then the split runs, then `recognize_transcript_rows`, then `attribute_from_teams`. The order is moved up from today's.
- **`refresh_transcript_row_matches`:** the split runs first, then clear and recognize, then attribute.

**Alternative:** split by `sole_speaker` at fixed steps. Rejected, because it duplicates what the splitter and the timeline already give.

### D3. Single-speaker rows: unchanged rule, now applied to pieces

`attribute` keeps the `sole_speaker` row rule. After D2 most rows lie in one stretch, so the rule names them. Voiceprints do not decide these rows: the Teams row match already outranks the voiceprint row match in display order. No extra disagreement check is added, per the user's "do not apply diarization where one person speaks".

### D4. Overlap rows: candidate-restricted voiceprint choice

A row whose partition, after the mute tie-break, has a stretch with two or more speakers covering at least 50% of the row is an overlap row. Its `speaker_teams_count` is set to the largest set size that covers ≥ 50%.

Naming it:
- **Candidates:** the participants of that set, mapped to registry speakers (`registry_speaker_for`). If any candidate is a room, the row is left to the room rule (D5).
- **Candidate prototypes:**
  - (a) the registry prototypes of each candidate (`load_candidate_prototypes`, filtered to the candidate ids, ignoring the expected-speaker allowlist, like Teams names);
  - (b) meeting-local prototypes: the meeting's system embeddings lying ≥ 80% inside that candidate's single-speaker stretches, at most 32 per candidate, the longest first.
- **Row evidence:** the row's overlapping system embeddings. These are session chunk embeddings at stop and cached exemplars at re-match, the same source `recognize_transcript_rows` uses.
- **Score:** the best cosine of any row embedding against any prototype of the candidate. The winner must beat the runner-up by `OVERLAP_MIN_MARGIN` = 0.05 and reach `OVERLAP_MIN_SCORE` = 0.35, a floor well below the open-registry threshold because the candidate set is closed.

The winner is written as the row's Teams match (`speaker_teams_id`, score = cosine) and shows `(Teams)` with the count badge. A row with no clear winner gets no Teams match.

The pure part (scores in, winner out) lives in `attribution.rs` and is tested there. The embedding plumbing lives in `persist/teams.rs`.

**Re-match.** The cache can lack embeddings for a row. `clear_meeting_teams_matches` keeps an overlap match when the recomputation has no evidence for that row: the match is marked by `speaker_teams_count >= 2`, and the old row stays in a keep-list when the new pass found no embeddings.

**Alternative:** run the open-registry recognition restricted afterwards. Rejected: its threshold drops many true answers that a two-way choice gets right.

### D5. Meeting rooms

Migration: `speakers.is_room INTEGER NOT NULL DEFAULT 0` and `transcripts.speaker_teams_count INTEGER`.

Command `set_speaker_room(speaker_id, is_room, meeting_id?)`:
- updates the flag;
- when `meeting_id` is given, runs `refresh_transcript_row_matches(meeting_id)` (D2 order) and returns, so the open meeting reloads its transcript;
- `list_speakers` gains `is_room`.

Stop-time and re-match rules, where a participant is a room when its mapped registry speaker has `is_room`:
- **Rows.** A room's single-speaker row gets a Teams match to the room only if the row has no voiceprint row match (`speaker_auto_id IS NULL`) after recognition. `attribute_from_teams` already runs after recognition, so this is a filter, not a reorder. A row with a voiceprint match is left to the voiceprint.
- **Clusters.** Rooms are dropped from cluster binding.
- **Overlaps.** Rooms are excluded from overlap candidates. A room's stretches are excluded from D4(b).
- **Pieces.** D2 still cuts at a room's turns: a room piece is a clean boundary even though its name comes from the voice.

Live: `TeamsActivity` gains `rooms: HashSet<String>`, holding normalised names in both name orders. The recording start in `lifecycle.rs` loads it from the registry before starting the observer. `apply_teams_name` skips a sole speaker in `rooms`. A room marked during a recording takes effect at stop.

Frontend:
- `VoiceprintBrowser.tsx`: a per-speaker "Meeting room" toggle.
- `VirtualizedTranscriptView.tsx`: a "Meeting room" checkbox item in the speaker popover for blocks whose `matchedBy` is `'teams'` or whose speaker is a room, so it can be unmarked. It calls the command with the meeting id and reloads.
- The count badge: `×N` next to the name with the tooltip "Teams showed N people speaking".

## Risks / Trade-offs

- **Teams hold time.** The indicator can stay lit about 1 s after someone stops, which creates false two-speaker stretches. → `MIN_STRETCH_S` merges short ones, and a real overlap row is decided by voice among two candidates, which is right in either case.
- **Lag error moves a cut by up to one word.** → The cut snaps to token boundaries. 0.8 s is the measured median, so stretch edges are approximate by design.
- **Rows without tokens are not split.** → Whisper and Parakeet rows carry tokens today. Older meetings may not, and keep whole-row naming.
- **Cache-only re-match has less evidence.** → Overlap names are kept when unsupported (D4). Single-speaker naming does not need embeddings.
- **More rows per meeting.** → Pieces are at least 1 s. The 77-minute call is used to check the count (task 6.2).
- **Changing a room mark rewrites names for that meeting only.** → Other meetings change on their next re-match. This is stated in the UI tooltip.
