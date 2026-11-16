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

Requested later by the user: all Teams information is also kept in a file in the meeting folder, so that Enhance and other re-runs can restore it (D6). While checking that, it turned out that Enhance stores rows without word tokens, so neither row split can work after it (D7).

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
2. Partitions each row's window (D1) and builds one `LabeledSpan` per speaker turn with `attribution::turn_spans`:
   - **Overlaps.** A stretch with two or more speakers belongs to whoever speaks alone right after it (the new speaker at a handover, the main speaker after a backchannel), else to whoever spoke alone right before.
   - **Snap.** Each change of speaker moves back to the longest pause (≥ 0.2 s) within 2 s before the new indicator, because Teams lights speakers 0.5–1.8 s late and never early. The row start counts as a pause only when the row's first speaker was already lit before the row began, i.e. was only held over.

   The user's 2026-11-13 report:
   - Krystsina's reply «Ну, и там было, получается,» went to Alexander. Alexander's indicator was held about 3 s after he stopped, and Krystsina was lit 1.8 s late.
   - With this rule the row stays whole and is hers.
   - On the 77-minute call the rule also fixed 900 s («Да, работа есть.» Artsiom | «Отлично, хорошо…» Alexander) and 3874 s.
   - Known risk: a speaker who really finishes a sentence at the start of a row may lose it to the next speaker (13.11 at 962 s, «это легко объяснить.»).
   - Snapping inside a row needs real word timings: Whisper spreads words evenly within a segment, so without word alignment only the row start is a real pause.

   An earlier variant gave several-speaker stretches no span at all, so their words went to the nearest single speaker; it put the cut in the middle of a handover. The replay on the 77-minute call (task 8.3) showed why. Cutting at every change of the speaker set gave 649 rows instead of 427 and 171 overlap rows, half of them ≤ 2 s. These were mostly Teams holding the previous speaker's indicator: handover overlaps have a median of 1.6 s. Short tiles lit inside someone else's speech were mostly backchannel, and voice gave 49 of 58 of those to the main speaker.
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
- **Rows.** A room's single-speaker row gets a Teams match to the room only if, after recognition, the row has no voiceprint row match (`speaker_auto_id IS NULL`) and its cluster has no `auto` or `user` binding. `attribute_from_teams` already runs after recognition, so this is a filter, not a reorder. A row with a voiceprint match is left to the voiceprint.
- **Clusters.** Rooms are dropped from cluster binding.
- **Overlaps.** Rooms are excluded from overlap candidates. A room's stretches are excluded from D4(b).
- **Pieces.** D2 still cuts at a room's turns: a room piece is a clean boundary even though its name comes from the voice.

Live: `TeamsActivity` gains `rooms: HashSet<String>`, holding normalised names in both name orders. The recording start in `lifecycle.rs` loads it from the registry before starting the observer. `apply_teams_name` skips a sole speaker in `rooms`. A room marked during a recording takes effect at stop.

Frontend:
- `VoiceprintBrowser.tsx`: a per-speaker "Meeting room" toggle.
- `VirtualizedTranscriptView.tsx`: a "Meeting room" checkbox item in the speaker popover for blocks whose `matchedBy` is `'teams'` or whose speaker is a room, so it can be unmarked. It calls the command with the meeting id and reloads.
- The count badge: `×N` next to the name with the tooltip "Teams showed N people speaking".

### D6. Activity file in the meeting folder

`teams-activity.json` sits next to `audio.mp4`, `transcripts.json` and `metadata.json`. The folder comes from `meetings.folder_path`.

Format, version 1:

```json
{ "version": 1, "source": "observer", "tick_s": 0.5, "lag_s": 0.8, "covered_until": 4620.5,
  "events": [ { "t": 12.5, "p": "Ivan Auchynnikau", "speaking": true, "unmuted": true },
              { "t": 13.0, "gap": true }, ... ] }
```

- **Events.** One event per change: a participant's speaking or unmuted flag flips, a tile appears or disappears (a disappearing tile counts as both flags off), or the call window goes missing (`gap`). Each event carries the tick time. Names are the normalised display names the observer already uses. The local user's tile is never in the file.
- **Lossless.** `intervals()` only changes state at transitions. `covered_until` is the last tick time, which ends any open interval. Replaying the events into a `TeamsActivity` (one frame per event time plus a final frame at `covered_until`) therefore yields the same `rows()` as the live frames.
- **Unit test.** Build random frames, write, read, compare `rows()`.
- **`lag_s` and `tick_s`** are informational. Derivation always uses the current `TEAMS_DISPLAY_LAG_S`, as the database path does.
- **`source: "intervals"`** marks a file backfilled from database intervals for older meetings. Its events are the interval edges, and `tick_s` is null.

Flow:

1. **Stop.** `TeamsActivity::events()` produces the event list. `stop_teams_observer` returns `(rows, events, covered_until)`, and `OnlineSessionData` carries them. `persist_session` first writes the database rows, as today, then the file. It writes to a temporary file and renames it. A failed write is logged in `teams-observer.log`, and naming goes on from the database.
2. **Derive.** `attribute_from_teams`, and the split before it, call `ensure_activity(pool, meeting_id)`:
   - if the database has no rows and the file exists, parse it, rebuild the rows and store them;
   - if the database has rows and the file is missing, write the file with `source: "intervals"`;
   - if the file is corrupt or of an unknown version, log it and treat the meeting as having no activity.

   Enhance needs nothing extra: it keeps `meeting_teams_activity` and its automatic speaker analysis ends in `refresh_transcript_row_matches`.

**Alternative:** store only the derived intervals in the file. Rejected: the bridging of short gaps would be baked in, and re-tuning it later would be impossible.

### D7. Enhance keeps word tokens

`retranscription.rs::transcribe_segment` calls `transcribe_audio_with_tokens` on both engines, the calls the live worker uses (`transcription/worker.rs`), and returns the tokens.
- Tokens are segment-relative. They are shifted by the segment's start time, as `worker.rs` does (`t.start += audio_start_time`).
- `create_transcript_segments_with_source` and `create_transcript_segments` carry them into `TranscriptSegment.tokens`.
- The insert in `update_meeting_transcripts` adds the `tokens` column.
- `transcripts.json` gets them too through the existing serde field.

Word alignment refinement needs no change: `offline_split.rs` already refines tokens without refined timestamps before splitting.

Whisper's `transcribe_audio_with_tokens` takes an initial prompt. Enhance passes `None`, as its text-only call does now, so the text should not change. Task 7.1 checks that the text stays the same.

### D8. A session log that explains a silent observer

From the user's report of 2026-11-16: a release build named speakers from Teams on one computer and not on another. The old log could not show why.
- "No Teams window" and "a window with no recognised tiles" both ended as "N ticks without a call window".
- A recording that never started the observer, in a non-live diarization mode or without a system device, left no line at all.

`teams-observer.log` therefore also records:
- **At recording start:** the app version and the number of marked rooms, or why the recording runs without observation (`lifecycle.rs`: diarization mode, no system device).
- **On every full scan whose outcome changes:**
  - the number of `TeamsWebView` windows, menu items and tiles;
  - up to 5 other top-level windows whose title mentions Teams (classic Teams, another build);
  - with zero tiles, up to 4 menu items that were not read as tiles. These reveal a localised Teams, since tile detection relies on the English wording "Context menu is available" / "Myself video" / "muted".

  Scan diagnostics are collected in `Uia::diag` and logged by `log_scan` only when the key (window found, tiles found, tile count) changes, so a steady call writes one line.
- **During the call:** participant list changes (checked every tile refresh), the first speaking indicator with its time, and scan errors.

Participant names stay in the local log; nothing leaves the machine.

**Alternative:** log every scan. Rejected: a 1-hour call rescans 360 times.

**Known gap:** tile detection itself stays English-only. Supporting another Teams language needs its wording, which the new log lines provide.

## Risks / Trade-offs

- **Teams hold time.** The indicator can stay lit about 1 s after someone stops, which creates false two-speaker stretches. → `MIN_STRETCH_S` merges short ones, and a real overlap row is decided by voice among two candidates, which is right in either case.
- **Lag error moves a cut by up to one word.** → The cut snaps to token boundaries. 0.8 s is the measured median, so stretch edges are approximate by design.
- **Rows without tokens are not split.** → Whisper and Parakeet rows carry tokens today. Older meetings may not, and keep whole-row naming.
- **Cache-only re-match has less evidence.** → Overlap names are kept when unsupported (D4). Single-speaker naming does not need embeddings.
- **More rows per meeting.** → Pieces are at least 1 s. The 77-minute call is used to check the count (task 8.3).
- **The file and the database can disagree.** This happens if the user edits the file or the database is restored from an older backup. → The database wins while it has rows. The file is read only when the database has none, and is never merged.
- **Enhance with tokens may produce slightly different text** if the token call decodes differently from the text call. → Task 7.1 compares the text of both calls on the same segments.
- **Changing a room mark rewrites names for that meeting only.** → Other meetings change on their next re-match. This is stated in the UI tooltip.
