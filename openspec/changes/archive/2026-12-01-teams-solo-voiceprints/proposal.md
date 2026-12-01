# Proposal

## Why

Teams names system speech, but it never adds a voiceprint. A person Teams creates in the registry keeps zero prototypes until the user corrects one of their blocks by hand, and confirming a Teams name enrolls nothing. So the voice cannot recognize these people where Teams is not watching: speech from a meeting-room account (named only by voice), rows in a Teams call that the indicator does not cover, and later meetings without Teams observation. Speech where Teams shows exactly one participant speaking is already used as that participant's audio for overlap rows (teams-speaker-turns D4b), but it is thrown away after the stop-time pass.

## What Changes

- At the stop of a live recording with Teams activity, the system enrolls each participant's single-speaker system audio as that participant's voiceprints. It uses the same selection as overlap decisions and goes through the existing buffer enrollment, so the coherence guard, duplicate skip and K=8 limit apply. It never enrolls for meeting-room accounts.
- Enrollment runs before per-row voice recognition at stop. Rows in the same meeting that Teams does not name can then be recognized from this audio right away.
- Each voiceprint records whether Teams supplied it. Teams voiceprints start unverified.
- When a person reaches the 64-prototype cap, unverified Teams voiceprints are pruned first, then other unverified ones, and verified ones last. A duplicate of a user voiceprint keeps the user's mark. Reconfirming a voiceprint to a speaker clears the Teams mark.
- The voiceprint browser marks Teams voiceprints, shows each speaker's count of unverified Teams voiceprints, and offers "Verify all Teams" per speaker, separate from the existing "Verify all".

Non-goals (named, not built):
- Seeding the live prototype store from Teams during a recording: inside a Teams call, Teams already names about 93% of system rows (424/455 on `meeting-898aae81`).
- Enrolling from voice-only matches: that reinforces recognition errors.
- Enrolling at re-match, offline re-diarization or Enhance. Old meetings are not backfilled, and a rejected Teams voiceprint does not come back.
- A Teams-vs-voice conflict view, a source filter, special rules for 1:1 calls. A 1:1 call enrolls like any single-speaker stretch.

## Capabilities

### New Capabilities

(none)

### Modified Capabilities

- `teams-speaker-attribution`: single-speaker Teams stretches enroll the participant's voiceprints at the stop of a live recording.
- `speaker-identity-registry`: voiceprints carry a Teams mark; cap pruning, duplicate collapsing and reconfirm respect it.
- `voiceprint-review`: Teams voiceprints are marked and can be verified separately.

## Impact

- `frontend/src-tauri/migrations/`: new migration adding `speaker_embeddings.from_teams` (0/1, default 0).
- `frontend/src-tauri/src/audio/diarization/persist/teams.rs`: solo-embedding selection shared with `meeting_local_prototypes`, and a new stop-time enrollment function.
- `frontend/src-tauri/src/audio/diarization/engine.rs`: calls the new function after `split_rows_at_teams_turns` and before `recognize_transcript_rows`.
- `frontend/src-tauri/src/database/repositories/speaker/enrollment.rs`: `enroll_embeddings_from_buffer_outcome` takes the Teams mark; cap pruning order; duplicate collapsing keeps the user's mark.
- `frontend/src-tauri/src/database/repositories/speaker/voiceprints.rs`: the listing returns the Teams mark; reconfirm clears it; `verify_speaker` can be limited to Teams voiceprints.
- `frontend/src-tauri/src/database/speaker_commands.rs`, `frontend/src/lib/ipc/speakers.ts`, `frontend/src/components/VoiceprintBrowser.tsx`: the Teams mark, the badge and the "Verify all Teams" button.
- Recognition gets more candidates: Teams participants now have system-channel prototypes. The expected-speaker allowlist still limits voice matching.
