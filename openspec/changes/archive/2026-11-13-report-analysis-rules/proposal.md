# Proposal

## Why

Local models (Qwen3.8-27B on llama-server) present proposals as decisions, keep decisions the meeting later revised, give a task to the person who asked for it instead of the one who will do it, merge two people with the same first name and turn ASR garble into names. A blind benchmark on 4 real meetings (2026-11-13, 2 Opus judges per meeting against gold checklists) compared prompt, reasoning-budget and prompt-chain variants on Qwen3.8-27B UD-IQ4_XS:

| Variant | Score /10 | Core items |
|---|---|---|
| Current prompt (two runs) | 5.6 / 5.8 | 97, 93 / 110 |
| Analysis rules only | 6.0 | 99 |
| Rules + detailed highlights + open-questions section | **6.6** | **107** |
| Analyst-notes chain (2 calls) | 6.2 | 105 |
| Notes + verify chain (3 calls) | 5.9 | 94 |
| Reasoning budget 8192 / effort medium | 5.2 | 99 |

The rules plus a detailed Discussion Highlights section and an Open Questions section scored best, never below the current prompt in any of the 8 judged bundles. Report time grows about 50% and translation about 80% (longer text). Chains cost 3-6x and did not beat it.

## What Changes

- The final-report system prompt gains seven analysis rules: identify speakers and never merge same-name people; only agreed items are decisions; report the final state of revised decisions; action-item owner = who will do it, only committed tasks, due date only when stated; no names or numbers from garbled ASR; keep concrete facts exactly; a reference segment quotes the line at its timestamp.
- The built-in Standard Meeting template asks for a detailed Discussion Highlights section (one bullet per topic with positions, numbers and outcome) and gains an "Open Questions and Proposals" section.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `summary-service`: new requirement for the final-report analysis rules.

## Impact

- `frontend/src-tauri/src/summary/processor.rs`: `build_final_report_system_prompt` rules 9-15.
- `frontend/src-tauri/templates/standard_meeting.json` (+ README): new instruction and section. Other templates keep their sections and get the rules through the shared prompt.
- Chunk and combine prompts are unchanged.
