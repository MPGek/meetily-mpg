# Proposal

## Why

Unassigned cluster caches never expire. Each meeting stores up to 32 exemplars per cluster, each with an Opus clip. On the working database on 2026-11-30, caches held 16,970 rows: 13 MB of embeddings and 347 MB of clips, about 70% of a 510 MB file. The cache grows by roughly 170 MB a month. Clips are only listened to while a meeting is fresh. The embeddings are what later naming and enrollment need, and they are small.

## What Changes

- At startup the app removes stored voice clips from unassigned cache rows older than 30 days. The embedding, provenance and every other column of the row stay.
- Enrolled prototypes (rows owned by a registry speaker) keep their clips, whatever their age.
- If a speaker is named in a meeting whose caches were stripped, the enrolled prototypes have no clip. They behave like legacy clip-less rows: playback falls back to the meeting file where it exists, and recognition is unchanged.
- The database file does not shrink. The freed pages are reused, so growth stops, but a one-time `VACUUM` is still needed to reclaim the disk space. This change does not run `VACUUM`.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `voiceprint-audio-clips`: the requirement that every row carries a clip gets an exception for unassigned cache rows past the retention window, and a new requirement defines that retention.

## Impact

- `frontend/src-tauri/src/database/repositories/speaker/voiceprints.rs`: a repository function that strips clips from cache rows older than a cutoff.
- `frontend/src-tauri/src/database/setup.rs`: runs it once in the background after the database initializes on a normal (not first) launch.
- No schema migration, no IPC or UI change. The manual bulk purge (`voiceprint-rejection`) is unchanged.
