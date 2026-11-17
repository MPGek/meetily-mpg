# Proposal

## Why

On a second computer, which runs the new Teams with a Russian interface, Teams speaker names never appeared:
- **2026-11-13:** the observer ran for 80 minutes and never found a participant tile. Tiles are recognised only by the English accessibility wording ("Context menu is available", "Myself video", "muted").
- **2026-11-16:** creating UI Automation failed once with `E_FAIL` (0x80004005), and the observer gave up for the whole recording.

The code fixes are already in the working tree (`names.rs`, `observer.rs`), uncommitted. This change records them.

## What Changes

- **Russian tiles.** Tiles of the new Teams in Russian are recognised. The wording was confirmed by a probe on the Russian computer (`scripts/teams_uia_probe.py`, 2026-11-16):
  - a tile carries "Доступно контекстное меню";
  - a muted participant shows "уведомления отключены", Teams' Russian for "muted";
  - the badge "Внешний незнакомый" is not part of the name.

  Russian Teams exposes no Text children inside a tile, so the name is read from the tile name itself: the leading part, or the leading two for "Lastname, Firstname". The own-tile marker ("Моё видео") is still a guess, because the probe saw no own tile.
- **Any interface language.** Tiles and names are found from the structure of the tile names, not from words. All participant tiles of a window end with the same context-menu phrase. Description parts (video, rights, mute) repeat across tiles, while each person's name is their own. So with two or more remote participants, tiles and names are read in any language. The English and Russian words stay as a dictionary: they recognise a lone remote participant and are the only source for the mute state and the own tile. In other languages, everyone counts as unmuted and the own tile counts as remote.
- **Retry on start failure.** When UI Automation cannot be created, the observer retries every second for the rest of the recording instead of stopping. The log names the step that failed and the attempt that succeeded.
- **Tile lines in the log.** The session log shows how each new tile was read: its full accessibility name and the resulting name, self and mute flags, for up to 20 tiles per recording. Wrong guesses can then be fixed from one log.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `teams-speaker-attribution`:
  - "Teams call activity is observed during a recording": any interface language of the new Teams (mute state and own tile in English and Russian); a failed UI Automation start does not end observation.
  - "The session log explains missing Teams names": per-tile read lines and the UI Automation start step.

## Impact

- `frontend/src-tauri/src/audio/meeting_ui/teams/names.rs`: a window-level `TileContext` (shared last part, shared description parts) plus the English/Russian dictionary; tests on English and Russian strings from real calls and on a synthetic German call.
- `scripts/teams_uia_probe.py`: a portable `uv` script that shows what the observer would read on any machine; it mirrors `names.rs`.
- `frontend/src-tauri/src/audio/meeting_ui/teams/observer.rs`: step-labelled UI Automation start with a one-second retry; tile read lines in `teams-observer.log`.
- No database, IPC or UI change. English Teams behaves as before.
