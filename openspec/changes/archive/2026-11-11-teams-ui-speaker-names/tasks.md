# Tasks

## 1. Data model and display resolution

- [x] 1.1 Add a SQL migration: `meeting_teams_activity` table, `transcripts.speaker_teams_id` / `speaker_teams_score`, and `'teams'` in the `meeting_speakers.matched_by` CHECK (table rebuild in a transaction, design D6); verify with a migration test that an existing DB upgrades with its `meeting_speakers` rows intact and that inserting `matched_by='teams'` succeeds
- [x] 1.2 Add repository functions in `repositories/speaker/`: write/load activity intervals, set/clear Teams row matches, `set_teams_binding_unless_user`; make `set_auto_binding_if_unbound` keep `'teams'` rows; verify with unit tests on `test_support` (user binding survives a Teams write, Teams binding survives an auto write)
- [x] 1.3 Change `TRANSCRIPT_DISPLAY_SELECT` and `get_transcript_display_name` to the D8 order with `'teams'` provenance and score; verify with repository tests covering every scenario of the modified "Speaker display name resolution" requirement
- [x] 1.4 Audit the other `matched_by` readers (`rematch_meeting_speakers`, `merge.rs`, `retranscription.rs`, `reconcile.rs`) per D8; verify that `cargo test` passes and that a rematch test leaves a `'teams'` binding untouched

## 2. Attribution logic (platform-independent)

- [x] 2.1 Implement Teams name normalisation (D9); verify with unit tests for "X External unfamiliar", "X External", "X (Guest)", whitespace, and the self tile
- [x] 2.2 Implement the `TeamsActivity` timeline (interval building with 0.5 s gap bridging, `covered_until`, lag-shifted sole-speaker query with the mute tie-break); verify with unit tests on synthetic intervals, including two ringed tiles where one is muted
- [x] 2.3 Feed `TeamsActivity` a per-tile speaking flag instead of pixel edge bins (D3), replacing the superseded learned-colour detector; verify with unit tests that speaking intervals follow the flag with 0.5 s gap bridging and that the activity tests still pass
- [x] 2.5 Read the display name from the tile's `Text` child and turn "Lastname, Firstname" into "Firstname Lastname", matching the registry in both orders (D9); verify with unit tests on the 2026-11-11 Piskun tile string and with attribution tests that "piskun, gregory" in the registry is reused and a new participant is created as "Gregory Piskun"
- [x] 2.4 Implement the row rule and the cluster rule (≥50% of the row; ≥60% and ≥5 s of the cluster) as pure functions over rows plus activity; verify with unit tests mirroring the stop-time scenarios of `teams-speaker-attribution`, using the spike case (SPEAKER_30, 17 of 18 s Ivan)

## 3. Windows observer

- [x] 3.1 Add a direct `windows` dependency (UI Automation and COM features) to the Windows target in `frontend/src-tauri/Cargo.toml`, plus the `audio/meeting_ui/teams` module with a non-Windows no-op stub; verify that `cargo check` passes on Windows and that the stub compiles under `cfg(not(windows))`
- [x] 3.2 Implement tile discovery (D2: cached `FindAll` of `MenuItem` per `ms-teams` window, pick the window with the most tiles, parse name/mute/self) with errors skipping the tick; verify manually in a Teams call that the session log lists the tiles and that a hover-heavy minute produces no observer exit
- [x] 3.3 Read the speaking state from the tile's `vdi-frame-occlusion` class (D3: one substring `ClassName` query per tick in the raw view, ancestor walk to the tile `MenuItem`, minimised windows included) at 2 Hz; verify with the live check during a call with every Teams window minimised that speaking intervals appear for the people who spoke
- [ ] 3.4 Write observer telemetry to `logs/teams-observer.log` (start, ticks, tiles, ticks with a speaking element, speaking intervals, UIA errors; attribution result); verify it is written at recording stop by a release build
- [ ] 3.5 Measure observer CPU during a 10-minute call and lower the rate to 2 Hz if it exceeds ~2% of one core; record the measured number in design.md Risks
- [x] 3.6 Remove the superseded pixel path: `PrintWindow` capture, the edge-band detector, the GDI/Xps/HiDpi `windows` features and the spike-only probes; verify `cargo test` passes and no `PrintWindow`/`edge_bins` reference remains

## 4. Lifecycle and setting

- [x] 4.1 Add the tri-state setting atomic and wire `set_diarization_clustering_settings`; start the observer in `start_live_session` when the setting is on and a system device exists, stop and join it in `finalize_session`; verify with a unit test of the setting gate and by checking that a recording with the setting off logs no observer start
- [x] 4.2 Add `teamsSpeakerNames` to `src/lib/diarization.ts` (default false) and a Windows-only toggle in `DiarizationSettings.tsx`; verify with a frontend test that the default is off and that the value syncs to the backend command

## 5. Stop time, re-match and offline paths

- [x] 5.1 Persist the activity and run `attribute_from_teams` in `persist_session` after `recognize_transcript_rows` and before live user bindings (D7); verify with an engine-level test that a user binding made live outranks the Teams binding, and that a meeting without activity is unchanged
- [x] 5.2 Call `attribute_from_teams` at the end of `rematch_meeting_speakers` and after the offline pass's row recognition; verify with tests that offline re-diarization of a meeting with stored activity re-attributes the new clusters and rows, and that a meeting without activity behaves exactly as before
- [x] 5.3 Map participants with `find_or_create_by_name` at stop time; verify with a test that an unknown participant creates one registry speaker and that a decorated name reuses the existing one

## 6. Live naming

- [x] 6.1 Pass the `TeamsActivity` handle into the streaming processor and name `System` turns without a user binding per D10 (`matched_by = "teams"`); verify with a processor test where a voiceprint names Alex and the activity names Ivan, and with one where two ringed tiles leave the name unchanged
- [x] 6.2 Add `'teams'` to the frontend provenance types and render it in `VirtualizedTranscriptView.tsx` with a Teams hint; verify with `live-speaker-labels.test.ts` cases that a pinned label beats a later Teams-named turn, and that a Teams name replaces an auto one

## 7. Integration validation

- [ ] 7.1 Record a real Teams call of at least 20 minutes with several active remote speakers, with the setting on; verify with a per-row dump (Teams name vs stored name vs the speaking intervals) that at least 80% of system rows with a single speaking tile resolve to that participant, measure `TEAMS_DISPLAY_LAG_S` against the recording, and record lag, thresholds and screen-share behaviour findings in design.md
- [ ] 7.2 Check in that recording that no image or pixel data was written to the meeting folder or the database, and that turning the setting off for the next recording stops observation; record the result in this task

## Workflow follow-up

- Archive the change after task 7 passes and the specs are synced.
