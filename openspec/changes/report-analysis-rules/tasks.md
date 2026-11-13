# Tasks

## 1. Prompt and template

- [x] 1.1 `processor.rs`: add rules 9-15 to `build_final_report_system_prompt` (the benchmark's "rich" prompt; the proposal rule names "a discussion or open-questions section" instead of Discussion Highlights so it fits every template).
- [x] 1.2 `standard_meeting.json`: detailed Discussion Highlights instruction and a new "Open Questions and Proposals" list section; README section list.

## 2. Verification

- [x] 2.1 Unit test `final_report_prompt_carries_analysis_rules`; `cargo test --lib summary::`.
- [x] 2.2 Benchmark (sumbench round 5, 2026-11-13): the same rules and section scored 6.6 vs 5.6-5.8 for the current prompt.
- [ ] 2.3 Manual, live app: summarise a long meeting with the Standard Meeting template; the report has the Open Questions and Proposals section and the translated Russian report keeps it.
