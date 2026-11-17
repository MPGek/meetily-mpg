# Tasks

## 1. Russian Teams interface

- [x] 1.1 `names.rs`: `is_tile_name` accepts "context menu" / "контекстн". Add `SELF_MARKERS` ("myself video", "моё видео", "мое видео") and `MUTED_MARKERS` (English "muted", Russian "звук/микрофон отключен/выключен"), compared in lower case. `BADGES` and the `normalize_name` suffixes gain "Внешний", "Внешний пользователь", "(Гость)", "Гость" (design D1). Verify: `russian_tile_names_are_read` and the existing English tests in `cargo test --lib teams::names` pass.

## 2. Observer start and log

- [x] 2.1 `observer.rs`: `Uia::new` names the failing step, and `run` retries every second until it succeeds or the recording stops, logging the first failure, every 60th, the successful attempt or the final count (design D2). Verify: `cargo test --lib teams` builds and passes; on Windows the code path compiles (it is `cfg(windows)`).
- [x] 2.2 `observer.rs`: log `Teams tile '<raw>' read as '<name>' (you) (muted)` for the first 20 distinct tile names per recording (design D3). Verify: same test run; check the line format in a live run (3.1).

## 3. Verification on a Russian Teams

- [ ] 3.1 (The probe already confirmed tile detection and the speaking indicator on the Russian Teams; what remains is the app itself.) Manual, on the computer with the Russian new Teams, with a release build from this change and the Teams toggle on. Make a call with at least 2 remote participants, then read `%APPDATA%\com.meetily.ai\logs\teams-observer.log`. Expect:
  - a "Teams scan" line with participant tiles > 0;
  - "Teams tile" lines with the real Russian wording;
  - the local user marked "(you)";
  - a muted participant marked "(muted)";
  - the first speaking indicator logged;
  - system rows named from Teams after stop.
- [x] 3.2 Replace any wrongly guessed marker in `names.rs` with the real wording, extend `russian_tile_names_are_read` with the real strings, and record them in design.md. Done from the probe log (`scripts/teams_uia_probe.py`, 2026-11-16):
  - mute is "уведомления отключены";
  - the badge is "Внешний незнакомый";
  - there are no Text children, so names come from the leading parts (design D4).

  Verified by `cargo test --lib teams` (80 passed). The own-tile marker is still unverified.

## 4. Any interface language

- [x] 4.1 `names.rs`: `TileContext::from_names` (tile tails and shared parts, design D5), `TileContext::is_tile` and `TileContext::parse` (dictionary or learned descriptors); `parse_tile` takes the context. `is_tile_name` / `parse_tile_name` stay as the dictionary-only path. Verify with tests on window-level name sets:
  - the English call (existing strings);
  - the Russian call from the probe log (7 tiles, "Общий контент…" and "System" rejected);
  - a synthetic German call with 3 tiles ("Müller, Hans" → "Hans Müller", all unmuted);
  - a lone unknown-language tile rejected and a lone Russian tile accepted.
- [x] 4.2 `observer.rs`: `tiles()` builds the context from all menu item names of the window and clears the parse cache when the context signature changes. Verify: `cargo test --lib teams` passes.
- [x] 4.3 `scripts/teams_uia_probe.py`: mirror the context so the probe reports what the app would read. Verify: on the Russian strings from the probe log it prints the same names as the Rust tests.

## Workflow follow-up

- Commit `names.rs`, `observer.rs` and `scripts/teams_uia_probe.py` with this change, apart from the uncommitted mic-mute work in the same tree.
- Archive after 3.1/3.2, syncing `teams-speaker-attribution`.

Notes (2026-11-16): 4.1–4.3 done. `cargo test --lib teams` → 84 passed, including `a_russian_window_is_read`, `a_window_in_another_language_is_read_from_its_structure` (German), `a_lone_tile_is_read_only_in_a_dictionary_language` and `an_english_window_reads_as_before`. The probe's `Context` gives the same names on the Russian and German sets.
