# Design

## Context

See proposal.md for the motivation. Current state that shapes the approach:

**The transcript body is built in three places.**

| Call site | How it builds the body |
|---|---|
| `useCopyOperations.handleCopyTranscript` | its own inline `formatTime` |
| `TranscriptContext.copyTranscript` (live) | `formatTranscriptForClipboard` |
| `useSummaryGeneration.buildSummaryTranscriptPayload` | another copy of `formatTime` |

All three emit `[MM:SS] text`.

**Every saved row already carries the speaker data.** `TRANSCRIPT_DISPLAY_SELECT` (`database/repositories/meeting.rs`) returns `source_device`, `speaker` (cluster id: `MIC_SPEAKER_n` for the microphone, `SPEAKER_n` for system audio), `speaker_label` (the resolved name) and `speaker_matched_by` (`user` | `auto` | `fallback`).

**Live rows carry less.** They have `speaker_label`/`speaker_matched_by` only after the user edits a label (`TranscriptContext` sets `matched_by: 'user'`). Otherwise they fall back to channel labels.

**The UI already formats cluster ids.** `formatSpeakerId` in `VirtualizedTranscriptView.tsx` turns `SPEAKER_1` into "Speaker 2".

**The summary backend receives finished text from the frontend.** `processor.rs` has these prompt builders:
- `build_chunk_summary_user_prompt`
- `build_combine_summary_user_prompt`
- `build_final_report_system_prompt`

The single-pass path uses only the final-report prompt. The pipeline is two-pass: an English analysis first, then translation or normalization.

## Goals / Non-Goals

**Goals:**
- One pure formatter, unit-tested, used by all three call sites.
- The prompt legend reaches every stage that sees raw transcript text.

**Non-Goals:**
- Moving formatting to the backend or adding IPC.
- Changing the two-pass language pipeline.
- Localizing the labels.

## Decisions

**1. Format in the frontend, in `lib/transcript-formatting.ts`.**
- All three call sites already live in the frontend and already hold `Transcript[]` from `getMeetingTranscripts`. The summary backend only receives text.
- The existing `formatTranscriptForClipboard` becomes the shared formatter. Its old `[--:--]` behavior for rows without a start time is replaced by the wall-clock fallback that the meeting-details copy uses.
- Alternative considered: a backend formatter exposed via IPC. It is more code, and it would also need an IPC round trip for the live copy, which has no saved rows yet.

**2. Labels are fixed English tokens (`Me`, `Others`, `Speaker N`, ` (?)`, ` [mic]`).**
- The UI is English and already shows "Speaker N" and "(auto)".
- The summary prompts are English, and pass one writes English.
- In a Russian copy, `Me` reads as English. We accept that.
- The prompt tells the model to call the owner "Me". The translation stage turns that into the target language's first person.
- Alternative considered: a user-name setting. No such setting exists, so it is deferred.

**3. Confirmation comes only from `speaker_matched_by`.**
- `user` means plain name, and `auto` means `Name (?)`.
- `fallback` ignores `speaker_label` and uses the channel rule. On a fallback row, `speaker_label` comes from `t.speaker_label`, the raw live-time value, which nobody confirmed.
- A missing `speaker_matched_by` with a present `speaker_label` (a live row before any edit) is treated like `fallback`.
- We do not use a score threshold. Showing the guess marked `(?)` gives the LLM more information than hiding it.

**4. "Shared microphone" means more than one distinct `MIC_SPEAKER_*` cluster** among the microphone rows of the formatted set. It is computed once per call. That makes the result whole-transcript, not per-turn. A row-level heuristic would flip-flop.

**5. Merge key is the rendered label string.**
- `Anna` and `Anna (?)` differ, so confirmation state is part of the key for free.
- Unlabeled (legacy) rows never merge, which keeps legacy output byte-identical except for ordering.

**6. Sort by `audio_start_time`, with a stable fallback.**
- Rows without a start time keep their input order (stable sort with `undefined` treated as equal). This keeps legacy meetings unchanged.

**7. Prompt legend is one Rust `const`, interpolated into the chunk user prompt and the final-report system prompt.**
- The combine prompt gets one extra sentence: keep uncertainty wording.
- The `(?)` marker must become prose ("probably X") in pass one. The translation prompt preserves meaning, but it may drop a bare marker.

**8. `chunk_text` tries `rfind('\n')` before `". "` and `' '`**, under the same "beyond the overlap" filter. Every existing scenario keeps holding, because the line break is just one more boundary candidate.

**9. Keep the two-pass pipeline.**
- Pass one in English exists because small local models followed English instructions more reliably (commits `10305ef`, `2136426`).
- Switching to a single pass needs a measurement first. It is out of scope here.

**10. ` [mic]` goes only on named microphone turns.**
- `Me` already says the channel, and on system rows a marker adds nothing: "not the owner's side" is the default.
- A name on a microphone row is the one case where the label hides the channel: the owner's own confirmed name, or a person in the same room.
- The marker is part of the rendered label, so Decision 5's merge key keeps `Anna` (system) and `Anna [mic]` apart for free.
- Alternative considered: link the owner via the registry's `is_me` flag (`Vasiliy (Me)`). It is more precise, but nothing sets the flag today. It would need a UI toggle and an `is_me` column in `TRANSCRIPT_DISPLAY_SELECT`, so it is deferred.

## Risks / Trade-offs

- [Echo: without headphones, system audio leaks into the microphone and gets labeled `Me`.] → It is no worse than today, but it is now visible. Out of scope; this is a separate de-duplication change if it shows up in practice.
- [Cached summaries are keyed by transcript text, so every meeting's next generation misses the cache.] → This is expected. It is a one-time cost per meeting, and only when the user regenerates.
- [A fallback row whose `t.speaker_label` holds a real legacy name now shows as `Speaker N` / `Me`.] → This is a deliberate choice (Decision 3). If old meetings matter, the user confirms the speaker in the UI, which writes a `user` binding.
- [`Me (?)` for a whole meeting just because diarization split the owner into two mic clusters.] → This errs toward caution. The LLM is told to trust content, and the user can confirm the name to remove the marker.
- [`Vasiliy [mic]` does not state that Vasiliy is the owner; the LLM has to infer it.] → In a headphone call it is the only microphone speaker, so the inference is easy. If summaries still miss it, the next step is the `is_me` link (Decision 10's alternative), as a separate change.
- [The LLM ignores the legend and still states `(?)` attributions as fact.] → This can be checked manually on the ASR benchmark meetings (task 4.x). If it happens, we tighten the wording.

## Migration Plan

No data migration. The change ships as a normal frontend + backend build. To roll back, revert the commit. Copied text and summary input return to the old format, and the cache is keyed by text, so it stays consistent either way.
