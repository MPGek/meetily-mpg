# Design

## Context

See proposal.md for the motivation. Tile recognition lives in `teams/names.rs`:
- `is_tile_name` keeps a UIA `MenuItem` whose name contains "ontext menu";
- `parse_tile_name` takes the first comma-separated part, or the second after "Myself video", as the name, and treats a part equal to "muted" as muted;
- `parse_tile` prefers the longest `Text` child that occurs in the tile name and is not a badge.

The name itself comes from the `Text` child, so it is language-independent. Only the markers are English. In `teams/observer.rs`, `run` created UI Automation once and returned on error.

Probe result from the Russian computer (`scripts/teams_uia_probe.py`, 180 s of a live call, 2026-11-16):
- **Tile names.** They read like "Marina Lanevskaya, видео включено, Управляет рабочими инструментами, уведомления отключены, Доступно контекстное меню".
- **Mute.** "уведомления отключены" tracks the microphone. It appears when a participant stops talking and disappears before they speak, so it is Teams' Russian for "muted".
- **Badge.** "Внешний незнакомый" is the "External unfamiliar" badge.
- **Text children.** The `Text` children list is empty, so names must come from the tile name itself.
- **Speaking.** The `vdi-frame-occlusion` speaking class works unchanged.
- **Own tile.** None was seen, so "Моё видео" stays a guess.

## Goals / Non-Goals

**Goals:**
- Russian new Teams works without a setting.
- One failed UI Automation start does not cost the whole recording.

**Non-Goals:**
- Mute state and the own tile in languages other than English and Russian. Both need words, and they are added when a log shows them.
- Classic Teams.
- Tile detection from UIA element classes. The probe dumps show no stable class on remote tiles: the own tile has `vdi-dynamic-occlusion`, the others `fui-Flex`. D5 uses the tile names' structure instead.

## Decisions

### D1. Lists of markers instead of per-language tables

`SELF_MARKERS`, `MUTED_MARKERS`, `BADGES` and the `normalize_name` suffixes hold both the English and the Russian strings and are compared in lower case.
- `is_tile_name` accepts "context menu" or "контекстн", so both "Доступно" and "Есть контекстное меню" match.
- A part counts as muted only when it equals a marker, so "Unmuted" and "Звук включен" stay unmuted.

**Alternative:** detect the Teams language and pick a table. Rejected: there is no language signal in the tree that is cheaper than the markers themselves.

**When a guess is wrong:**
- Wrong tile marker: no tiles, and the scan line lists the unread entries.
- Wrong self marker: the own tile counts as remote.
- Wrong mute marker: everyone counts as unmuted, which only loses the tie-break between two lit tiles.

### D2. Retry UI Automation every second for the whole recording

`Uia::new` returns `Result<Self, String>` whose error names the step: "create CUIAutomation" or "set up queries".

`run` retries every second, checking the stop flag every 100 ms. It logs:
- the first failure, then every 60th;
- the attempt that succeeded;
- the attempt count if the recording stopped first.

The 2026-11-16 failure came in the same second as the mic-mute watcher created its own UI Automation. A race is plausible but unproven, so the fix does not depend on the cause.

**Alternative:** share one UI Automation instance between the watchers. Rejected for now: it couples two features for an unproven cause.

### D4. Name from the leading parts of the tile name

`parse_tile_name` takes the first part as the name, or the first two when the second part is not a description and a third part follows. A description is a mute marker, a known descriptor ("video is on", "has control of production tools", "unmuted", "видео включено", "управляет рабочими инструментами") or the context-menu part. `normalize_name` then strips the badge and reorders "Piskun, Gregory" into "Gregory Piskun". The Text-child path of `parse_tile` still wins when Teams provides texts, as English Teams does.

**Risk:** an unknown description as the second part, such as a raised hand in another wording, would be glued into the name. It shows up in the `Teams tile` log lines, and the fix is to add it to `DESCRIPTORS`.

### D5. Language-independent tiles and names from the window's tile names

`TileContext::from_names(all menu item names of one window)` learns two sets:
- **Tile tails.** The last comma part of every name with at least two parts, kept when two or more names share it (the context-menu phrase).
- **Shared parts.** Parts after the first that occur in two or more of those tile names (video, rights, mute and similar descriptions).

A menu item is a tile when its name ends in a tile tail or matches the dictionary (`is_tile_name`). Its name is the leading part, or the leading two when the second is neither a dictionary descriptor nor a shared part and a third part follows (D4). Mute and the own tile come from the dictionary only.

The observer builds the context per window from all its menu items at every tile read. Parsed tiles are cached by raw name; the cache is cleared when the context's signature changes (participants joining add shared parts), so an early parse is not kept.

Evidence from both real calls:
- every tile ends with the same phrase;
- the descriptions repeat ("видео включено" in 6 of 7 tiles);
- "Общий контент от пользователя …" and "System" have no shared tail.

**Limits:**
- **One remote participant in an unknown language** has nothing to compare with and is not seen. English and Russian are covered by the dictionary.
- **A description only one tile carries** (say a raised hand as the second part) is not shared. It would be glued into that name until another tile shows it too. This is the same risk as D4, now only for one-off parts.

**Alternative:** learn mute from name changes. Rejected: video on/off toggles a part the same way, and telling them apart needs words.

### D3. Tile read lines in the log

When `tiles()` parses a tile name it has not seen before, it logs `Teams tile '<raw, ≤160 chars>' read as '<name>' (you) (muted)`, at most 20 per recording (`Uia::tiles_logged`). A mute change produces a new raw name, so the cap keeps a long call short. Names stay in the local log.

## Risks / Trade-offs

- **The guessed Russian strings may be wrong.** → The log lines show the real ones after one call (task 3.1).
- **A Russian badge text that is longer than the name** and not in `BADGES` would be taken as the name. → The tile lines show it, and the badge gets added.
- **Retrying every second for the whole recording** when UI Automation is permanently broken costs one failed COM call per second. → Negligible next to the 2 Hz observation it replaces.
