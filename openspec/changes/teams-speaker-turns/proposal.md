# Proposal

## Why

Teams names a system-channel row only when one participant speaks for at least half of it. A row that runs across a change of speaker gets one name for all its words, or no Teams name at all. When two people speak at once, Teams lights two tiles and the row falls back to voiceprints over the whole registry, although Teams already says which two people it can be. A meeting-room account (several people behind one Teams tile) is named after the room for everyone in it. On the 77-minute call of 2026-11-11, Teams named 395 of 427 system rows; the rest are mixed or overlapping rows.

## What Changes

- At stop, system-channel rows are cut where the Teams speaker changes. The cut falls between words (word timings of the row), so no word is split. Pieces too short to trust (Teams updates about once a second) stay with their neighbour.
- Each moment of the system channel gets a count of how many remote participants Teams shows speaking. A row piece where one person speaks is named from Teams, as today, without voiceprint matching. A piece where two or more speak is named by voiceprint, choosing only among those speaking participants. The candidates' registry voiceprints and their single-speaker audio from the same meeting are used.
- A row from an overlap piece shows how many people Teams showed speaking.
- A registry speaker can be marked as a meeting room. This can be done ahead of a meeting in the voiceprint browser, or afterwards from a block's speaker menu. Speech from a room account is named by voiceprints as if Teams were not observed. The room name is shown only when no voiceprint matches. A room account never binds a cluster. Marking or unmarking re-derives the current meeting's Teams names.
- Live turns from a room account keep their voiceprint name.
- Re-match and offline re-diarization apply the same rules to the stored activity.
- Out of scope: cutting the live ASR buffer at Teams speaker changes, and polling Teams faster than now.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `teams-speaker-attribution`: rows are split at Teams speaker changes; overlap pieces are named by voiceprint among the speaking participants and show the speaker count; meeting-room accounts; live, stop-time, cluster and re-match requirements change for rooms and overlaps.

## Impact

- Rust, Teams logic: `audio/meeting_ui/teams/activity.rs` gets a speaking-set partition of the timeline, and `attribution.rs` gets the split and the overlap rules.
- Rust, persistence:
  - `audio/diarization/persist/teams.rs`: new split and overlap passes.
  - `persist/clusters.rs` (refresh path) and `engine.rs::persist_session`: the split runs before row recognition.
  - `streaming/processor.rs`: live room check.
- Database: migration adds `speakers.is_room` and `transcripts.speaker_teams_count`, and new split rows are inserted into `transcripts`.
- IPC: a command to set or clear the room flag, which re-derives Teams names for a given meeting. `list_speakers` returns the flag.
- Frontend:
  - `VoiceprintBrowser.tsx`: room toggle.
  - `VirtualizedTranscriptView.tsx`: "Meeting room" item in the speaker menu and an overlap count badge.
  - The transcript type gains the count.
- Only meetings recorded with Teams observation are affected. Meetings without stored activity are unchanged.
