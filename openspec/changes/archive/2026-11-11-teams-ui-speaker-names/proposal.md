# Proposal

## Why

All remote Teams participants reach Meetily as one mixed system-audio channel, and their names today come only from voiceprints. People with no enrolled voiceprint get the nearest wrong name or none: in the 2026-11-10 spike call, Ivan Auchynnikau (registered, zero voiceprints) was labelled "Alex Shingel" and "Artsiom Skaruba", while the Teams window was highlighting his tile the whole time. Teams already knows who is speaking and marks it on the participant's tile, in a way its accessibility tree exposes; reading it gives correct names for exactly the people voiceprints cannot name.

## What Changes

- New opt-in setting (default off, Windows only): while a recording runs, observe the Microsoft Teams desktop call window.
- A per-recording observer reads participant tiles (display name, mute state) and which tile shows the "speaking" indicator, all through Windows UI Automation. No screen or window capture is involved, and it keeps working while Teams is covered or minimised. It produces an in-memory timeline of who was speaking and who was unmuted, on the recording's own clock.
- **Live**: system-channel speaker turns shown during recording carry the Teams speaker's name when the timeline names exactly one speaking participant for that turn. User-pinned live labels still win.
- **Stop time**: the timeline becomes an identity source for system-channel rows and clusters. A row gets a Teams row-level match when one participant was speaking through it. A cluster is bound to a participant when most of its Teams-covered speech belongs to that one person. Teams results rank above voiceprint matches and below every user decision.
- Teams display names map to registry speakers by case-insensitive name (decorations such as " External unfamiliar" stripped; "Piskun, Gregory" shown as "Gregory Piskun" and matched in either order). A missing speaker is created.
- A new `teams` provenance is recorded for these bindings and matches, returned by transcript queries and shown distinctly from voiceprint `auto` names. A database migration widens `meeting_speakers.matched_by`, adds a Teams row-level match next to the voiceprint one, and stores the activity intervals per meeting.
- When the setting is off, Teams is not running, no call window exists, or no tiles are found, behaviour is exactly today's.

Out of scope: enrolling voiceprints automatically from Teams-labelled audio (follow-up once the labels are trusted), live captions, Zoom/Meet/browser Teams, macOS.

## Capabilities

### New Capabilities
- `teams-speaker-attribution`: observing the Teams desktop call window during a recording (tiles, mute state, speaking indicator), the activity timeline it produces, the opt-in setting, and how that timeline names live turns, rows and clusters on the system channel.

### Modified Capabilities
- `speaker-identity-registry`: `meeting_speakers.matched_by` gains `'teams'`. Display resolution and returned provenance include Teams matches, ranked above voiceprint auto matches and below user decisions. Re-match and offline re-diarization keep Teams results that the recording-time evidence still supports.
- `live-speaker-labels`: live system-channel turns may display a Teams-observed name in place of a voiceprint-recognized one; pinned user labels still take precedence.

## Impact

- Rust (Windows-only module): UI Automation through the `windows` crate (a new direct dependency), a per-recording background thread started and stopped with the recording session.
- Stop-time identity pass in `frontend/src-tauri/src/audio/diarization/persist/clusters.rs`, speaker repositories (bindings, row-level matches), transcript display resolution, and a new SQL migration.
- Live turn emission in the streaming diarization path. Frontend: provenance rendering, plus a toggle in the diarization settings.
- Privacy: the app reads another application's accessibility tree (participant names, mute and speaking state). This happens only with the setting on, and nothing is persisted except names and time intervals.
