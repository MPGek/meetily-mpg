# Tasks

## 1. Backend

- [x] 1.1 `binding.rs`: `confirm_speaker_binding` resolves the displayed speaker (design D1) and writes per design D2.

## 2. Frontend

- [x] 2.1 `VirtualizedTranscriptView.tsx`: Check button and `isConfirm` for `matchedBy === 'teams'` (design D3).

## 3. Verification

- [x] 3.1 Rust tests in `binding.rs`: Teams row name on a differently bound cluster (single and cluster-wide), Teams cluster binding, existing confirm tests still pass. Run `cargo test --lib speaker`.
- [x] 3.2 `npx tsc --noEmit` and the frontend tests.
- [ ] 3.3 Manual, live app: on a meeting with `(Teams)` names, the Check button shows; clicking it leaves the same name, now plain, and it survives reopening the meeting.

Notes (2026-11-12):
- 3.1: `confirm_teams_row_name_pins_the_displayed_speaker` (single and cluster-wide) and `confirm_teams_cluster_binding_for_all_blocks` added; `cargo test --lib speaker` → 88 passed.
- 3.2: `tsc --noEmit` clean; `bun test tests/` → 167 passed.
- Known gap: an offline "apply to all" confirm of a row-level name relabels the other cluster blocks locally until the meeting reloads; the backend confirms only the block.
