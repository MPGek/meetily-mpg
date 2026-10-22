# Proposal

## Why

Copy and summary generation flatten the transcript to `[MM:SS] text`. They drop the channel (`source_device`) and speaker name that every row already carries. A copied transcript does not show who said what. The summary LLM has to guess speakers from context, so it cannot tell the recording owner's own action items from everyone else's. The data is already in the database. Only the text we build from it is missing it.

## What Changes

- A single shared formatter turns transcript rows into speaker-labeled text. It merges consecutive rows from the same speaker into one turn: `[MM:SS] Label: text`. Rows are ordered by recording time.
- Label rules, in order of precedence:
  - A user-confirmed name (`speaker_matched_by = 'user'`) shows as plain `Name`.
  - An automatically matched name (`'auto'`) shows as `Name (?)`.
  - A microphone row with a name (either of the above) also gets ` [mic]`, e.g. `Vasiliy [mic]`, `Anna (?) [mic]`, so the name does not hide that the speaker is on the owner's side.
  - A microphone row with no name shows as `Me`. If the meeting has more than one microphone cluster, it shows as `Me (?)`.
  - A system row with no name shows as `Speaker N`, the same cluster label the UI shows. Without diarization it shows as `Others`.
  - Legacy rows that have no `source_device` get no label.
- Three call sites switch to this formatter: the meeting-details **Copy** button, the live-recording copy, and the summary transcript payload. Each keeps its own header.
- The summary prompts gain a speaker-label legend:
  - `Me` is the recording owner.
  - `[mic]` marks a speaker on the owner's side: the owner or someone in the same room.
  - A name marked `(?)` is an automatic guess and may be wrong. When the content contradicts the name, trust the content, and do not attribute decisions or action items to that name with confidence.
  - The legend goes into both the chunk prompt and the final-report prompt, so uncertainty is not lost during the chunk stage.
- Chunking prefers to break at a line boundary, so a chunk does not start in the middle of a turn without its label.
- **BREAKING (output format only)**: copied transcript text and the summary input text change format. Cached summaries keyed by transcript text no longer match, so the next generation re-runs.

Non-goals:
- No change to the two-pass pipeline (English analysis, then translation). We considered a single-pass mode and deferred it until a measurement shows it is worth doing.
- No echo or cross-channel de-duplication.
- No score threshold for hiding low-confidence names.
- No user-name setting for the `Me` label.
- No explicit link from a speaker name to the owner via the registry's `is_me` flag (nothing sets it today); deferred until `[mic]` proves insufficient.

## Capabilities

### New Capabilities
- `speaker-labeled-transcript-text`: how transcript rows become plain text for people and LLMs. Covers turn merging, ordering, the label precedence above, and the uncertainty marker.

### Modified Capabilities
- `summary-service`: chunking prefers line boundaries. Summary prompts carry the speaker-label legend and the rule to resolve contradictions in favor of the content.

## Impact

- Frontend:
  - `frontend/src/lib/transcript-formatting.ts` (new formatter).
  - `useCopyOperations.ts`, `TranscriptContext.tsx`, `useSummaryGeneration.ts` (call sites).
  - `VirtualizedTranscriptView.tsx` (`formatSpeakerId` moves to lib so UI and text share it).
  - Tests in `frontend/tests/lib/transcript-formatting.test.ts`.
- Backend: `frontend/src-tauri/src/summary/processor.rs` (prompt builders, `chunk_text` boundary).
- No DB, IPC or dependency changes. `speaker_matched_by` is already returned by `TRANSCRIPT_DISPLAY_SELECT`.
