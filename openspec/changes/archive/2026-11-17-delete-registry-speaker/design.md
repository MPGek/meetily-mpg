# Design

## Context

A first cut is already in the working tree (uncommitted): `SpeakerRepository::delete_speaker` calls `replace_speaker(id, None)` and then `DELETE FROM speakers WHERE id = ?`, plus the command, IPC wrapper and browser button. Its test passes. Reading the schema and the display query turned up two gaps in that cut:

- **References the foreign keys do not reach.** `speaker_embeddings` and `meeting_expected_speakers` cascade, and `meeting_speakers.speaker_id` is `ON DELETE SET NULL`. But `transcripts.speaker_override_id`, `speaker_teams_id` and `speaker_auto_id` have no foreign key, so they keep the deleted id. The display query (`repositories/meeting.rs`) LEFT JOINs them, so the name falls through correctly, but its provenance CASE checks `t.speaker_override_id IS NOT NULL` and reports `'user'` for a row whose override no longer exists.
- **Bindings stuck as `user`/`teams` with no speaker.** `ON DELETE SET NULL` clears `speaker_id` but leaves `matched_by = 'user'` or `'teams'`. `set_auto_binding_if_unbound` never overwrites such rows, and the display query uses `matched_by = 'user'` to hide the per-row auto name. The cluster stays anonymous for good and never gets re-matched.

`replace_speaker(source, None)` already unbinds `auto` rows, drops the source's prototypes and re-matches affected meetings from cached centroids outside its transaction. It deliberately leaves `user` and `teams` rows alone.

## Goals / Non-Goals

**Goals:**
- After deletion, no row anywhere refers to the deleted id, and no binding keeps a provenance for a person who no longer exists.
- Clusters that pointed at the deleted speaker get the same re-matching as auto-bound ones.
- Reuse `replace_speaker` instead of copying its re-match loop.

**Non-Goals:**
- Undo or soft delete.
- Re-running per-row (`speaker_auto_id`) recognition for the affected transcript rows. Those ids are written at stop and Enhance time; a cleared row falls back to its cluster name until the next Enhance.
- Stopping Teams from recreating a deleted name. A later Teams match with the same display name creates a new speaker; that is correct for a real participant.
- Bulk delete of several speakers at once.

## Decisions

**D1. Demote, then replace, then delete.** `delete_speaker` runs three steps:
1. In one transaction: set `matched_by = 'auto'` on every `meeting_speakers` row bound to the speaker; set `speaker_override_id`, `speaker_teams_id` and `speaker_auto_id` (and the matching score columns) to NULL on every transcript row that points at it.
2. `replace_speaker(id, None)`: unbinds every binding of the speaker (step 1 made them all `auto`), deletes its prototypes and re-matches the affected meetings.
3. `DELETE FROM speakers WHERE id = ?`. The cascade removes expected-speaker entries; no `meeting_speakers` rows remain to set to NULL.

*Alternative:* one transaction that clears everything and deletes, followed by a copied re-match loop. It is atomic, but duplicates about 40 lines of `replace_speaker`. *Alternative:* rely only on the foreign keys (the current cut). Rejected for the two gaps above.

**D2. Not atomic across steps, and that is acceptable.** Each step commits on its own. A failure after step 1 leaves the speaker with demoted bindings and cleared transcript references. A failure after step 2 leaves a speaker with no prototypes and no bindings. Both are valid states the app already handles, and running the delete again finishes the job, because every step is idempotent for a given id.

**D3. Unbound rows go to `matched_by = NULL`.** `replace_speaker`'s unbind sets `speaker_id = NULL` and keeps `matched_by = 'auto'`. That is equivalent for display and re-match (both treat a non-`user`/`teams` row as unbound). The decision is to keep that behaviour rather than add a special case.

**D4. In-app confirmation dialog.** A shared `ConfirmActionDialog` (built like `ConfirmPurgeCachesDialog`) for speaker delete and voiceprint reject/demote; TranscriptRecovery confirms inline in its own modal. `window.confirm` was tried first and failed in the app: tauri-plugin-dialog replaces it with an async function, so without `await` the always-truthy Promise skipped the question, and with `await` the call needs the `dialog:allow-confirm` capability and still opened no window here.

**D5. Return `bool`, not counts.** The browser reloads after the action, so the counts are visible there. `replace_speaker`'s counts are not surfaced.

## Risks / Trade-offs

- [The user deletes a real person by mistake; manual work in many meetings is lost] → The confirmation names the speaker and says it cannot be undone. The cluster labels and Teams names still show, so the transcript stays readable.
- [The re-match after deletion gives a cluster to the wrong remaining person (for example, the "Alex Shingel" clusters go to "Alexander Shingel")] → That is the intended merge for duplicates. For a wrong match, the existing correction flow applies.
- [The foreign key behaviour depends on SQLite `foreign_keys = ON`] → sqlx enables it by default for SQLite connections. The repository test uses the same pool setup, so a regression would fail it. After D1, only the expected-speaker cascade still depends on it.
- [Clearing `speaker_auto_id` drops per-row matches for that speaker without recomputing them] → Rows fall back to the cluster name. Running Enhance on the meeting recomputes them.
