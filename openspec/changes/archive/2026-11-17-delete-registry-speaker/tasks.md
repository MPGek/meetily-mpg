# Tasks

## 1. Registry delete

- [x] 1.1 In `SpeakerRepository::delete_speaker` (`database/repositories/speaker/crud.rs`), add the D1 step 1 transaction before `replace_speaker`: demote the speaker's `meeting_speakers` rows to `matched_by = 'auto'` and clear `speaker_override_id`, `speaker_teams_id`/`speaker_teams_score` and `speaker_auto_id`/`speaker_auto_score` on transcripts that point at it. Verify with `cargo test --lib delete_speaker`.
- [x] 1.2 Extend `delete_speaker_unbinds_meetings_and_drops_prototypes`: seed a prototype, a user binding, a teams binding, an auto binding with a cached centroid that matches another speaker, and transcript rows with each of the three references. Assert that the prototype is gone, no `meeting_speakers` row has `matched_by` `'user'` or `'teams'` with a NULL speaker, the auto cluster is re-matched to the other speaker, no transcript column holds the deleted id, the expected-speaker list is empty, and a second delete returns false. Verify with `cargo test --lib delete_speaker`.
- [x] 1.3 Add a test that the display query (`MeetingsRepository` transcript read) reports `speaker_matched_by` other than `'user'` for a row whose override pointed at a deleted speaker, and shows the cluster or Teams name. Verify with `cargo test --lib`.

## 2. Command and browser control

- [x] 2.1 Add the Tauri command `delete_speaker(speakerId) -> bool` in `database/speaker_commands.rs`, register it in `lib.rs`, and add `deleteSpeaker` to `lib/ipc/speakers.ts`. Verify that `cargo test --lib delete_speaker` compiles the command and `npx tsc --noEmit` passes.
- [x] 2.2 Add delete state and `handleDeleteSpeakerConfirm` to `hooks/useVoiceprintActions.ts` (call, reload, set the error on failure), `ConfirmActionDialog` naming the speaker, and a Delete button per confirmed-speaker group in `components/VoiceprintBrowser.tsx`. Verify with `npx tsc --noEmit`.

## 3. Integration check

- [x] 3.1 In the running app, delete "Piskun", "mar" and "Alex Shingel" from Settings → Voiceprints. Check that each confirmation names the speaker, cancelling keeps it, confirming removes the group and lowers the Speakers/Prototypes counts, and a meeting that used one of them shows the cluster or Teams name instead.

## Workflow follow-up

- Run `graphify update .` after the code tasks.
- Archive the change once 3.1 has been checked by hand.
