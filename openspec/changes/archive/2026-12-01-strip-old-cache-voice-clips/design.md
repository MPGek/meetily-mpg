# Design

## Context

Cache rows are written by `write_cluster_cache` with `speaker_id IS NULL` and `created_at = now`. Re-running diarization for a cluster deletes and rewrites that cluster's cache rows. Naming a cluster reparents its best 8 cache rows into prototypes. The rest stay in the cache indefinitely. The only cleanup today is the manual bulk purge, which deletes whole cache rows. See proposal.md for the measured sizes.

## Goals / Non-Goals

**Goals:**
- Stop the database from growing by clip bytes that nobody listens to.
- Keep everything later naming and enrollment need.

**Non-Goals:**
- Shrinking the database file (`VACUUM`).
- A user-facing setting for the retention window.
- Limiting the number of cache rows per cluster or meeting.

## Decisions

- **Strip clips, keep rows.** Embeddings are about 4% of the cache bytes. Keeping them means naming a speaker in an old meeting still enrolls prototypes. Deleting whole rows (as the manual purge does) would make that enrollment a no-op until diarization is re-run.
- **Age by the row's `created_at`, not the meeting date.** It is already on every row and needs no join. A re-run of diarization renews the window, which is what we want: the user is actively looking at that meeting again.
- **Run once at startup, in the background.** There is no scheduler in the app, and a launch happens often enough for a 30-day window. A spawned task keeps a single large `UPDATE` (about 8k rows on the current database) off the startup path. The first-launch branch is skipped because a fresh database has nothing old.
- **Fixed 30 days in code.** The cutoff is a parameter of the repository function so tests can pass a fixed date. The 30-day constant lives at the call site. A setting can come later if someone asks for it.
- **Compare timestamps as text.** `created_at` is stored as RFC 3339 UTC text (`...+00:00`, older fixtures use `Z`). Binding the cutoff as a UTC `DateTime` gives the same format, and lexicographic order matches time order to the second, which is enough for a day-granular window.

## Risks / Trade-offs

- [A clip is gone when the user opens the voiceprint browser for a meeting older than 30 days] → Playback falls back to the meeting file where it still exists, like legacy rows.
- [Disk space is not returned] → Freed pages are reused, so growth stops. A one-time `VACUUM` reclaims the space if wanted.
- [A clock set far ahead strips clips early] → The cost is lost clips only. Embeddings and recognition are unaffected.
