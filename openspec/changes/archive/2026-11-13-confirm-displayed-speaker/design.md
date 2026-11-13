# Design

## D1. Resolve the displayed speaker in SQL

`confirm_speaker_binding` reads the block's displayed speaker id with the same COALESCE order as `TRANSCRIPT_DISPLAY_SELECT` (`repositories/meeting.rs`), over the same joins, so a dangling id is skipped exactly as the display skips it:

`override → cluster if 'user' → Teams row → cluster if 'teams' → voiceprint row unless the cluster is 'user' → cluster`.

No displayed speaker (only a raw label) → return 0, nothing written.

## D2. What gets written

- Cluster bound to the displayed speaker: `matched_by='user'`, `match_score=NULL` (as before).
- Single block (`scope_all = false`), or the cluster is bound to someone else: `speaker_override_id = displayed`. A cluster-wide confirm of a block whose name comes from its row, not its cluster, therefore confirms only that block; the rest of the cluster keeps its own names.
- Returns 1 when something was confirmed, 0 otherwise. The frontend ignores the number.

## D3. Frontend

`isConfirm` and the Check button accept `'teams'` as well as `'auto'`. The live path is unchanged: it sends the displayed name as a per-turn assignment, as it already does for `(auto)`.

## Not done

- Enrolling voiceprints on confirm (the requirement keeps "SHALL NOT re-enroll"). A confirmed Teams name does not teach the registry.
