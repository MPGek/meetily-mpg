# Proposal

## Why

The speaker registry collects junk entries (Teams display-name fragments like "mar", duplicates like "Alex Shingel" next to "Alexander Shingel", people who never speak) and the app has no way to remove one: "Replace speaker across meetings" drops prototypes and moves auto bindings but leaves the speaker row in the registry, the person picker and the meeting-room dropdown. Today the only fix is hand-editing the SQLite file.

## What Changes

- New registry operation: delete a speaker. It removes the speaker row, its voiceprint prototypes and its expected-speaker entries, and turns every reference to it in meetings into an anonymous speaker, so meetings that named the person fall back to the cluster label or the next-best source (Teams name, per-row auto match).
- Unlike corpus-wide replacement, deletion does not preserve manual bindings or block overrides to the deleted person: there is no person left to point at. Those references are cleared, and the cleared clusters become eligible for automatic re-matching again.
- Voiceprint browser: each confirmed-speaker group gets a Delete control next to "Replace speaker across meetings", guarded by a confirmation that names the speaker and states the action cannot be undone.
- New Tauri command `delete_speaker(speakerId) -> bool` (false when the speaker no longer exists).

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `speaker-identity-registry`: adds a requirement for deleting a registry speaker and what happens to its prototypes, bindings, overrides and allowlist entries.
- `voiceprint-review`: adds a requirement for the per-speaker Delete control and its confirmation in the voiceprint browser.

## Impact

- Rust: `SpeakerRepository::delete_speaker` (`database/repositories/speaker/crud.rs`), reusing `replace_speaker(source, None)`; Tauri command in `database/speaker_commands.rs`, registered in `lib.rs`.
- Frontend: `deleteSpeaker` in `lib/ipc/speakers.ts`, `handleDeleteSpeaker` in `hooks/useVoiceprintActions.ts`, button in `components/VoiceprintBrowser.tsx`.
- Data: relies on the existing `ON DELETE CASCADE` (prototypes, expected speakers) and `ON DELETE SET NULL` (`meeting_speakers.speaker_id`) foreign keys; the transcript columns `speaker_override_id`, `speaker_teams_id`, `speaker_auto_id` have no foreign key and need explicit clearing.
- No migration. Teams-observed speakers deleted this way can be recreated by a later Teams match with the same display name.
