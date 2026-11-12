# Tasks

## 1. Request body

- [x] 1.1 `llm_client.rs`: add `chat_template_kwargs: Option<serde_json::Value>` (skipped when none) to `ChatRequest`; `build_chat_request` and `generate_summary` take `allow_thinking: bool` and set `{"enable_thinking": false}` only for `LLMProvider::CustomOpenAI` when `allow_thinking` is false (design D1–D3).
- [x] 1.2 Generalise the Ollama compatibility re-send to a per-provider field (design D4): Ollama → `reasoning_effort` via `ollama_rejected_reasoning_effort`; Custom OpenAI without thinking → `chat_template_kwargs` on HTTP 400/422 whose body names it. Still at most one re-send.
- [x] 1.3 `processor.rs`: `run_markdown_transform` passes `allow_thinking = false`; the chunk, combine and final-report calls pass `true`.

## 2. Verification

- [x] 2.1 Unit tests in `llm_client.rs`: only the Custom OpenAI body with `allow_thinking = false` carries `chat_template_kwargs.enable_thinking == false`; a 400 naming the field is re-sent once without it; the re-send is bounded to one; an unrelated 400 is not re-sent. Run `cargo test --lib summary::`.
- [x] 2.2 Against llama-server (`--reasoning on`) on the bench host: a translation request with the new body returns no `reasoning_content`, and the report request still reasons.
- [ ] 2.3 Manual, live app: summarise a meeting with the Custom OpenAI provider on a thinking model; the `_it_1.log` request carries `chat_template_kwargs` and the stage is faster than before.

Notes (2026-11-12):
- 2.1: 4 tests in `llm_client.rs` (body, re-send, bounded re-send, unrelated 400) plus `processor::tests::custom_openai_translation_skips_thinking_but_report_does_not` (end to end: report body without the field, translation body with it). `cargo test --lib summary::` → 132 passed.
- 2.2: Qwen3.8-27B UD-Q4_K_XL on llama.cpp b12317 with `--reasoning on --chat-template-kwargs '{"reasoning_effort":"low"}'`: the same translation request returned 0 reasoning chars in 0.9 s with the field and 681 chars in 3.4 s without it; identical translation. The per-request kwargs merge with the server's.
- 2.3 is still open (live app).
