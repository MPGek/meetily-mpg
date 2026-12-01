# Design

## Context

See proposal.md (Why) and the three spec deltas for required behaviour. Facts that shape the approach, from the 2026-11-09..11 spikes on real Teams calls and from the code:

- **Teams UI Automation tiles.** The new Teams client (`ms-teams.exe`, WebView2) exposes participant tiles to UIA as `MenuItem` elements. Each name is a comma-separated description such as `"Ivan Auchynnikau, Has control of production tools, muted, Context menu is available"`; the local user's tile is `"Myself video, Vasiliy Kotov, ..., Unmuted, ..."`. The name carries the mute state. A `Text` child holds the clean display name.
- **The speaking state is a CSS class.** Chromium exposes an element's DOM `class` attribute as its UIA `ClassName`. While a participant speaks, an unnamed `Group` inside the tile switches its class from `fui-Flex ___dv8x4j0 …` to `fui-Flex vdi-frame-occlusion ___1vvhwjq …`; this element draws the coloured speaking outline. On a 2026-11-11 work call the class matched the pixel outline on every speaker and every short remark, appearing about 1 s **before** the outline. On a test call it switched while every Teams window, main and compact view, was minimised. The element is hidden in UIA's default *control view*: it only appears in the *raw view*. Name and HelpText never carry a speaking state (2026-11-09 spike, 30 min).
- **Superseded pixel approach.** The first implementation read the outline's pixels with `PrintWindow`. It worked when the window was covered, but not when it was minimised; it cost ~15% of a core in debug builds, and it needed a learned colour plus a band position that varies per tile (0–4 px on one tile, 4–8 px on another). Both the 2026-11-11 live view and the user's request to support minimised Teams are why it was replaced.
- **Timing.** The pixel outline followed the audio by about 1 s (best alignment +1.0 s over 37 rows); the class leads the outline by about 1 s, so it is close to the audio. The local user's tile never shows it.
- **Fragility.** Call UI elements disappear mid-walk: the first probe died on an unhandled `ElementNotAvailable` after 30 s.
- **Live path.** `SpeakerTurn` (`streaming/units.rs`) carries `display_name`, `matched_by` and `match_score` and is emitted as `online-speaker-turn`. Its name is chosen in `streaming/processor.rs` (user binding > voiceprint recognition). `LiveBlock`s copy the turn's name. The frontend renders `display_name` and pins user edits.
- **Stop path.** `DiarizationEngine::persist_session` runs, in order: expected speakers, `persist_and_recognize_session` (cluster bindings), `recognize_transcript_rows` (row matches), enrollment, live user bindings, turn overrides. Display resolution is the `COALESCE` in `TRANSCRIPT_DISPLAY_SELECT`.
- **Clock and settings.** Recording time 0 is `RecordingState.recording_start`. `audio_start_time` is seconds since that instant, including pauses. Persisted diarization booleans reach Rust through `set_diarization_clustering_settings` into tri-state atomics in `config.rs`.

## Goals / Non-Goals

**Goals:**
- Run one Teams observer per recording, off the audio threads. A failure in it can only cost Teams names, never the recording.
- Read only the accessibility tree: no screen or window capture.
- Reuse the existing identity slots and passes instead of adding a parallel naming system.
- Keep enough stored evidence (intervals only) to re-attribute after re-match and offline re-diarization.

**Non-Goals:**
- Participants who are not on rendered tiles (hidden in Teams' "+N" overflow) get no Teams evidence.
- More than one simultaneous Teams call window: the window with the most tiles wins.
- Calibrating the display lag per machine. A fixed constant is used, see Open Questions.
- Automatic voiceprint enrollment from Teams-labelled audio, live captions, Teams on the web, macOS.

## Decisions

### D1. Windows-only observer module on its own thread
A `audio/meeting_ui/teams/` module (`#[cfg(target_os = "windows")]` for the UIA part, a no-op elsewhere) owns one `std::thread`, initialised as COM MTA. It is started after recording time 0 exists, when the setting is on, diarization is live and a system device is present. It is stopped through an `AtomicBool` in `finalize_session` and joined there.

It writes into an `Arc<Mutex<TeamsActivity>>`: per normalised participant name, sorted speaking and unmuted intervals in recording seconds, plus a `covered_until` watermark. Every UIA call is wrapped so that an error skips the current tick and the loop never exits early. Release builds hide the console, so the observer also appends its start, its stop summary and the attribution result to `logs/teams-observer.log` in the app data folder.
*Alternatives:* a tokio task (blocking COM calls would block a runtime worker); a separate helper process (more packaging for little gain).

### D2. Tiles by polled, cached UIA queries, not UIA events
The observer runs `FindAll(Descendants, ControlType == MenuItem)` on the `TeamsWebView` top-level windows. Minimised windows are included: their tree stays live. It keeps the `MenuItem` names containing "context menu" and picks the window with the most tiles. From each tile it reads the display name (from its `Text` children, D9, re-read only when the tile's UIA name changes), the mute state and the self tile. Tile discovery is the expensive part: a full scan of every Teams window took ~600 ms on 2026-11-11. So the call window's tiles are refreshed every 2 s, and all windows are rescanned every 10 s or as soon as the call window loses its tiles.
*Alternative:* property-change events would give changes at once, but the spike showed them to be noisy (hover re-parents) and fragile.

### D3. Speaking state from the tile's `vdi-frame-occlusion` class, twice a second
Every 500 ms the observer asks each remote tile, kept as a live UIA element, whether its raw-view subtree holds an element whose `ClassName` contains `vdi-frame-occlusion`. It uses a substring property condition with the cache request's tree filter set to the raw view. The answer comes from the tile itself, not from coordinates, because a minimised window reports no usable rectangles. A participant is speaking at a tick when their tile has such an element; gaps under 0.75 s (one missed tick) are bridged. Measured on 2026-11-11: ~4 ms of queries per tick for 6 tiles. A first version searched the whole window's raw view each tick (~340 ms) and was dropped.
*Alternatives:* the pixel outline (the first implementation: no minimised support, CPU cost, a learned colour); a property-change event subscription on `ClassName` (cheaper, but subtree events on WebView2 were noisy in the spike, and polling keeps one code path).

### D4. One class name, visible when it breaks
The CSS class is internal to Teams and can change in any update. The observer does not try to guess replacements. The session log reports the number of ticks that saw a speaking element, so a rename shows up as "0 speaking intervals" while tiles and mute are still found. The class name is one constant.

### D5. Fixed display-lag compensation
Intervals are stored as observed. Every consumer evaluates a transcript window `[a, b]` against the activity at `[a + LAG, b + LAG]`, with one constant `TEAMS_DISPLAY_LAG_S` in `diarization/config.rs`. The pixel outline followed the audio by ~1.0 s and the class leads the outline by ~1 s, so the constant started at 0.0 s. Task 7.1 measures it on a recording. Storing raw intervals keeps a later change free of data migration.

**Measured (2026-11-12, after archive).** On the 77-min release-build call of 2026-11-11 (meeting-898aae81, 427 system rows), the UIA speaking class switched on a median 0.77 s after a row's speech onset (IQR 0.50–1.05 s, 114 onsets). `TEAMS_DISPLAY_LAG_S` is now 0.8 s. With the old 0.0, the first ~0.8 s of each turn was compared against the previous speaker's indicator. Stored meetings pick up the new lag on re-match, because the raw intervals are unchanged.

### D6. Persistence: an interval table plus a separate Teams row-match slot
A migration adds:
- `meeting_teams_activity(meeting_id, participant TEXT, kind TEXT CHECK (kind IN ('speaking','unmuted')), start_s REAL, end_s REAL)`;
- `transcripts.speaker_teams_id` / `speaker_teams_score`;
- `'teams'` in `meeting_speakers.matched_by`. SQLite needs a table rebuild to change a CHECK; the rebuild is its own re-runnable migration file.

The Teams row match gets its own columns rather than sharing `speaker_auto_id`. Voiceprint passes clear and refill `speaker_auto_*` on every run, and Teams results must survive those passes; separate slots also make the resolution order a plain `COALESCE`.
*Alternative:* one row-match slot with a `source` column, which would spread "preserve Teams rows" across every voiceprint caller.

### D7. One attribution pass, called from every identity path
`attribute_from_teams(pool, meeting_id)` in `persist/teams.rs`:
1. loads the activity and maps participants to registry speakers (D9);
2. clears and refills `speaker_teams_*` for system rows by the row rule;
3. clears the meeting's Teams cluster bindings, then per system cluster sums the Teams-attributed row seconds per participant and binds through `set_teams_binding_unless_user` by the cluster rule.

It runs:
- in `persist_session`, after `recognize_transcript_rows` and before live user bindings and turn overrides, so user decisions land last;
- from `refresh_transcript_row_matches`, which both re-match and the offline pass call.

`set_auto_binding_if_unbound` keeps `'teams'` rows as it keeps `'user'` rows. A meeting without activity rows returns at once.

### D8. Display resolution and other `matched_by` readers
`TRANSCRIPT_DISPLAY_SELECT` becomes:
`COALESCE(override, user cluster, teams row, teams cluster, voice row, auto cluster, legacy)`
with the matching provenance/score `CASE`. `get_transcript_display_name` is brought to the same order.

Other places that read `matched_by`:
- `rematch_meeting_speakers` treats `'teams'` like `'user'`: it does not rebind.
- `merge.rs` keeps filtering `'auto'`.
- `retranscription.rs` deletes `'teams'` rows like `'auto'` ones; the pass then recomputes them from the stored activity.

Frontend readers: the transcript view renders `'teams'` as "Name (Teams)" but keeps the one-click confirm button for `'auto'` only. Confirming goes through the cluster binding, which for a Teams row match can be someone else; choosing the name in the list still pins it. The speaker-labeled copy/summary text treats `'teams'` like `'auto'` ("Name (?)").

### D9. Name normalisation
**Where the name comes from.** The tile's own UIA name is a comma-separated description (`"Piskun, Gregory External unfamiliar, video is on, …"`). Splitting it at the first comma cut corporate "Lastname, Firstname" names down to the surname (2026-11-11 live check). The display name is therefore read from the tile's `Text` child (`"Piskun, Gregory"`; the "External unfamiliar" badge is a separate `Text`). The observer takes the longest `Text` inside the tile's rectangle whose name occurs in the tile's own name and is not a badge. Splitting at the first comma remains the fallback.

**Normalisation.** Trim; drop a trailing ` External`, ` External unfamiliar` or `(Guest)`; collapse whitespace. A name with exactly one comma and non-empty parts on both sides is turned from "Lastname, Firstname" into "Firstname Lastname" (decision of 2026-11-11: show "Gregory Piskun"). A comma that is not a name separator ("Ivanov, LLC Romashka") would be reordered too; accepted as rare.

Live turns use the normalised string as `display_name` and do no database writes. Registry rows are created only at stop. Lookup is case-insensitive and tries both orders: "Gregory Piskun", then "Piskun, Gregory" (last word moved to the front). Only when neither exists is "Gregory Piskun" created.

### D10. Live naming at turn emission
`processor.rs` reads the running observer's `TeamsActivity`. For a `System` turn without a user binding, it asks for the sole speaking participant over the part of the span the observer has already covered (`covered_until`): not self, ≥50% of the lag-shifted span. If there is one, it sets `display_name`, `matched_by = "teams"` and `match_score` = the share.

The turn's `LiveBlock`s inherit this. Frontend: `'teams'` in the provenance union, rendered like `auto` with a "Teams" hint; pinning is unchanged and already gives user labels precedence.
*Trade-off:* each live turn is judged alone. A short turn emitted before the observer covered its window keeps its voiceprint name, which shows as a mixed-name block (seen live on 2026-11-11). Accepted, because stop time recomputes every row from the full activity.

### D11. Setting plumbing
Frontend: `teamsSpeakerNames` in `src/lib/diarization.ts` (localStorage, default unset = off), a toggle in `DiarizationSettings.tsx` shown only on Windows. It is synced through the existing `set_diarization_clustering_settings` into a tri-state atomic read when a recording starts. That gives "next recording" semantics for free.

## Risks / Trade-offs

- **Teams renames the CSS class or changes its tile markup** → no speaking intervals; tiles and mute may still work. The session log makes it visible, and names fall back to voiceprints. Fixing it is a one-constant change once the new class is found with the spike probe recipe (memory: teams-ui-speaker-spike).
- **CPU** → 3.3% of one core in a debug build over 45 s with 7 tiles (2026-11-11), almost all of it tile discovery. Task 3.5 confirms on a 10-minute call.
- **Thresholds and lag come from a few short samples** → they are constants in one place. Validation on a longer call with several active speakers (task 7.1) tunes them before archive.
- **Muted-but-speaking or unmuted listeners** → mute only filters among several speaking tiles. It is never used as evidence on its own, because the spike showed unmuted listeners.
- **Reading another app's accessibility tree (privacy, corporate policy)** → opt-in, default off, Windows only. No pixels are read; only names and intervals are stored.
- **A localised Teams UI** (non-English tile strings) → mute parsing and the self tile rely on the English words "muted" and "Myself video". Other languages yield wrong mute states or a self tile treated as remote; names still parse. Extend the word lists once seen.
- **One person under two registry names** (a voiceprint speaker "Greg" and Teams' "Gregory Piskun") → each source names correctly but differently, so a block can mix both names. Merging the two registry speakers fixes it; automatic merging is out of scope.

## Migration Plan

- Forward SQL migrations (D6). Existing rows get NULL Teams columns and no activity rows, so resolution stays identical for old meetings.
- Rollback: turn the setting off, which stops new evidence. Old Teams bindings keep resolving. A user can correct them like any auto binding.

## Open Questions

- Should `LAG` be measured per session (cross-correlating class onsets with system VAD onsets) instead of fixed? Deferrable: D5 keeps raw intervals, so this only changes the constant's source.
