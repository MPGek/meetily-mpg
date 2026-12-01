# Design

## Context

The observer (`audio/meeting_ui/teams/observer.rs`) finds the call window as the `TeamsWebView` window with the most participant tiles. A tile is a UIA `MenuItem` that `TileContext::is_tile` accepts: one with the context-menu phrase, or a comma-separated name whose last part it shares with another item. Each tick, the observer queries each remote tile for the raw-view `vdi-frame-occlusion` class (the speaking outline).

A probe of a 1:1 call from chat on 2026-11-27 (`scripts/teams_uia_probe.py`) showed:
- The call window is titled `Alexander Shingel | VENTION INC | <account> | Microsoft Teams`.
- With the camera off, the window's menu items are `Alexander Shingel` and `System`, with no Text children.
- With the camera on, the tile is the usual `Alexander Shingel, video is on, Context menu is available`.
- No `vdi-frame-occlusion` element appeared in about 290 s of the call, camera on or off.
- The self view is not a menu item.

## Goals / Non-Goals

**Goals:**
- Name system speech in 1:1 calls, camera on or off, without a speaking indicator.
- Leave meetings unchanged.

**Non-Goals:**
- Group calls from a group chat (not a meeting) were not probed. They may also lack the indicator; the observer still treats them like meetings.
- Finding a speaking indicator in 1:1 calls. All system audio belongs to the one remote person, so there is nothing to tell apart.

## Decisions

**D1: A 1:1 call is recognised by its window title.**

`one_on_one_name(title)` normalises the part of the title before the first ` | `, using the same `normalize_name` as tile names, so "Piskun, Gregory" becomes "Gregory Piskun". The window is a 1:1 call when its only remote tile has that name.

Alternatives rejected:
- "Exactly one remote tile": a meeting can show one tile while more people are present, and everyone would then be mislabelled.
- Probing class tokens such as `TeamsVideo`: undocumented, and unproven to differ from meetings.

A meeting window is titled with its subject, which matches no participant's name.

**D2: A bare menu item that equals the title is a tile.**

When `is_tile` rejects an item but its normalised name equals the title name, the item becomes a tile:
- the name is `normalize_name(raw)`;
- `unmuted` is true, because no mute state is exposed;
- it is not the user's own tile.

The Text-child lookup is skipped, because the probe found no Text children.

`System`, the main window's only item, never matches, because no window is titled "System | ...".

**D3: Every tick counts as speaking; the speaking query is skipped.**

`Tile.one_on_one` is set in `tiles()` when D1 holds, and `run_loop` records `speaking = true` for that tile without the UIA query. Downstream code consumes the same speaking intervals as before:
- the activity file;
- live naming;
- the turn split, which has no speaker changes to cut at;
- stop-time attribution.

So none of it changes.

Alternative rejected: a separate "1:1" flag in the activity file and the attribution code. It touches the file format and four consumers for the same result.

**D4: Log the decision.** The scan line gains `; 1:1 call: all system audio is the other person`, so the session log explains a recording whose every tick has a speaker.

## Risks / Trade-offs

- **[A popped-out 1:1 chat window may hold a menu item named after the person while no call runs]** → It would be read as a call, and system audio from another source would be named after that person. When a real call window is also open, the window with more tiles wins; in a tie, the first window enumerated wins. Unverified. Task 2.2 checks it.
- **[System audio that is not the other person, such as a video played locally, gets their name]** → The same is true for any single-speaker naming. Voice checks on overlaps do not apply, because there are none.
- **[Teams changes the title format]** → 1:1 detection stops, and the recording behaves as before this change. The scan line no longer shows the 1:1 marker.
- **[The bare item carries no mute state]** → The participant counts as unmuted throughout. A muted person produces no system audio, so no rows are misnamed.

## Migration Plan

None. The change only affects new recordings. Recordings made before it keep their activity and can be re-attributed only from it, which for 1:1 calls is empty.
