# Tasks

## 1. Observer

- [x] 1.1 `scripts/teams_uia_probe.py`: for windows whose menu items yield no tile, log the speaking-class elements with their ancestors, and the CSS class tokens that appear or disappear. Stamp lines with the wall clock. Verify: ran during a 1:1 call on 2026-11-27 (`scripts/teams_uia_probe_20261127_111954.txt`). It showed the bare camera-off item, the window title format and no speaking indicator (design Context).
- [x] 1.2 `names.rs`: `one_on_one_name(title)` returns the normalised part before the first ` | ` (design D1). Verify: `a_one_on_one_window_is_named_after_the_other_person` in `cargo test --lib meeting_ui::teams` (45 passed).
- [x] 1.3 `observer.rs`: `tiles()` accepts a menu item whose normalised name equals the title name as a tile, unmuted and not the user's own (D2). It sets `Tile.one_on_one` when that is the window's only remote tile (D1). `run_loop` records it as speaking without the UIA query (D3). The scan line gets the 1:1 marker (D4). Verify: `TEAMS_PROBE_SECS=30 cargo test --lib teams_observer_live -- --ignored --nocapture` during a 1:1 call. On 2026-11-27 it gave 60/60 speaking ticks, 1 tile, 0 UIA errors, and one Speaking interval "Alexander Shingel" 0.24..29.53.

## 2. Verification in the app

- [ ] 2.1 Manual, with a build from this change and the Teams toggle on. Record a 1:1 call from chat with the other person's camera off for part of it, and stop. Expect:
  - a `teams-observer.log` scan line with `1 participant tile(s)` and `1:1 call`;
  - a stop line with nearly every tick having a speaker;
  - a `Teams attribution` line naming most system rows;
  - the transcript showing the other person's name on system rows;
  - Enhance keeping those names.
- [ ] 2.2 Manual: with a 1:1 chat popped out into its own window and no call running, record for a minute. Expect:
  - the scan line shows 0 participant tiles and no `1:1 call` marker;
  - if it shows the marker, the chat window is mistaken for a call (design Risks), so D1 needs a further check.

## Workflow follow-up

- Archive after 2.1 and 2.2, syncing the delta into `openspec/specs/teams-speaker-attribution/spec.md`.
