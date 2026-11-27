# Proposal

## Why

A Teams 1:1 call started from chat (not a scheduled meeting or "Meet now") got no Teams names. On 2026-11-23 a call with Ivan Auchynnikau logged "0 participant tile(s)" for all 2685 observer ticks. A probe on 2026-11-27 showed two causes:
- With the other person's camera off, Teams shows them as a menu item that holds only their name, so the tile filter rejected it.
- 1:1 calls expose no speaking indicator at all, so even a recognised tile would never be lit.

## What Changes

- A 1:1 call window is recognised by its title, "<other person> | <org> | <account> | Microsoft Teams".
- A menu item named just like the window title counts as that person's tile. This is how Teams shows a person whose camera is off.
- When the call window has exactly one remote tile and it matches the title, that person is recorded as speaking on every observer tick, and no speaking query runs. In a 1:1 call all system-channel audio is that person.
- The session log marks such a scan with "1:1 call: all system audio is the other person".
- The probe `scripts/teams_uia_probe.py` watches windows whose menu items Meetily reads no tile from. It logs where speaking-class elements sit and which CSS classes appear or disappear, and it stamps lines with the wall clock.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `teams-speaker-attribution`:
  - Observation finds the other person of a 1:1 call, camera on or off.
  - In a 1:1 call that person counts as speaking for the whole call instead of following the speaking indicator.
  - The "Lone participant in an unknown language" scenario no longer holds for a 1:1 call.

## Impact

- `frontend/src-tauri/src/audio/meeting_ui/teams/names.rs`: new `one_on_one_name`.
- `frontend/src-tauri/src/audio/meeting_ui/teams/observer.rs`:
  - `Tile.one_on_one`;
  - bare-name tiles;
  - skipping the speaking query;
  - the log marker.
- `scripts/teams_uia_probe.py`: diagnostics only.
- Downstream code is unchanged: activity file, live naming, row splitting and stop-time attribution. They consume the same speaking intervals, which now exist for 1:1 calls.
- No database or settings changes.
