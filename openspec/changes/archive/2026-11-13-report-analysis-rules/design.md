# Design

## Context

The final-report system prompt (`build_final_report_system_prompt`) is shared by every template; templates only add section instructions. Benchmark round 5 (2026-11-13) tested the candidate changes on Qwen3.8-27B UD-IQ4_XS with blind Opus judges; see the proposal for scores.

## Decisions

### D1. Rules go into the shared prompt, sections into the Standard template

The seven analysis rules (speakers, decisions vs proposals, final state, owner = doer, ASR garble, exact facts, reference quote) apply to any meeting, so they live in the shared final-report prompt. The detailed Discussion Highlights instruction and the "Open Questions and Proposals" section are content choices, so only the built-in Standard Meeting template changes. Other templates keep their sections.

### D2. The proposal rule does not name a section

The benchmarked prompt said "put them in Discussion Highlights". Other templates have no such section, so rule 10 says "in a discussion or open-questions section". Rule 15 says "A Reference Transcript Segment" so it reads as conditional for templates without that column.

### D3. No prompt chain, no larger reasoning budget

An analyst-notes pre-pass scored 6.2 at 3-4x the time; adding a verify pass dropped coverage (5.9); a reasoning budget of 8192 with effort medium scored worst (5.2, most hallucinations). One call with the rules and the richer template (6.6) beats all of them, so the pipeline stays one report call plus translation.

## Risks

- Longer reports: about +50% report time and +80% translation time on the local model, and more output tokens on paid providers.
- Speaker misattributions remain high on local models (20-31 per 4 meetings vs 3 for GPT-6 Luna): the rules do not fix wrong `(?)` labels, which needs work on the diarization side.
