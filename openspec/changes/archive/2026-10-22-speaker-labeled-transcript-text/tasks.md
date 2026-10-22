# Tasks

## 1. Shared speaker-labeled formatter

- [x] 1.1 Move `formatSpeakerId` from `VirtualizedTranscriptView.tsx` into `frontend/src/lib/` and import it back into the view. Verify: the transcript view still shows "Speaker N" / "Mic Speaker N", and `npm test` passes.
- [x] 1.2 Rewrite `formatTranscriptForClipboard` in `lib/transcript-formatting.ts` to cover the whole `speaker-labeled-transcript-text` spec, following design decisions 3–6:
  - stable sort by `audio_start_time`;
  - label precedence `user` > `auto (?)` > `Me` / `Me (?)` > `Speaker N` / `Others`;
  - merge on the rendered label;
  - legacy rows unlabeled and never merged;
  - wall-clock fallback for rows without a start time.
- [x] 1.3 Update `frontend/tests/lib/transcript-formatting.test.ts` so it has one test per spec scenario: interleaving, a three-row merge, confirmed vs auto not merging, the `(?)` suffix, `Me`, `Me (?)` with two mic clusters, `Speaker 2`, `Others`, legacy unchanged, and the wall-clock fallback. Verify: `npm test` in `frontend/` passes.
- [x] 1.4 Append ` [mic]` to named microphone labels in the formatter (after any ` (?)`), per the "Named microphone turns carry the channel marker" requirement. Verify: new tests for a confirmed mic name (`Vasiliy [mic]`), an auto mic name (`Anna (?) [mic]`), a named system row without the marker, and system `Anna` vs mic `Anna [mic]` not merging; `bun test tests/` in `frontend/` passes.

## 2. Call sites use the formatter

- [x] 2.1 `useCopyOperations.handleCopyTranscript`: keep the header and date lines, replace the inline `formatTime`/map with the shared formatter. Verify: the Copy button on a saved meeting puts labeled turns on the clipboard.
- [x] 2.2 `useSummaryGeneration.buildSummaryTranscriptPayload`: set `transcriptText` from the shared formatter, leave `transcriptTexts` (language detection) unchanged, and delete the duplicate `formatTime`. Verify: the LLM debug log (`llm-debug-logging`) shows labeled turns in the request.
- [x] 2.3 `TranscriptContext.copyTranscript` (live) already calls the formatter. Verify: during a recording, copy yields `Me:` / `Speaker N:` / `Others:` turns, and a label the user edited mid-recording appears plain.

## 3. Summary prompts and chunking

- [x] 3.1 In `summary/processor.rs`, add one speaker-label legend `const` and interpolate it into `build_chunk_summary_user_prompt` and `build_final_report_system_prompt`. The legend states:
  - `Me` is the owner;
  - `(?)` marks a guess;
  - trust the content when it contradicts a label;
  - word uncertain attributions as prose ("probably X"), never with the `(?)` marker.

  Add a keep-uncertainty-wording sentence to `build_combine_summary_user_prompt`. Verify: new unit tests assert that the chunk and final-report prompts contain the legend, in the style of `chunk_summary_prompt_forces_english_base_output`.
- [x] 3.2 In `chunk_text`, try a line-break boundary before `". "` and `' '` under the same beyond-overlap filter. Verify: a new test shows that a chunk limit inside a turn ends the chunk after the preceding `\n`, and the existing `chunk_text_*` tests still pass (`cargo test --lib summary::processor` in `frontend/src-tauri`).
- [x] 3.3 Add the `[mic]` line (owner's side: the owner or someone in the same room) to `SPEAKER_LABEL_LEGEND`. Verify: `chunk_and_final_report_prompts_explain_speaker_labels` also asserts `[mic]` is explained, and `cargo test --lib summary::processor` in `frontend/src-tauri` passes.

## 4. Integration check

- [x] 4.1 In the app, generate a summary for one of the two RU benchmark meetings that has at least one auto-matched speaker, with a cloud provider and with Ollama. Verify by reading the result: the owner's action items are attributed to the owner, `(?)` speakers appear as "probably X" or unnamed, and no literal `(?)` remains in the translated summary. Outcome (2026-10-22): verified in the app by the user, works.
- [x] 4.2 Run `graphify update .` and `openspec validate speaker-labeled-transcript-text --strict`. Verify: both succeed.

## Workflow follow-up

- Archive the change once 4.1 is checked in the live app.
