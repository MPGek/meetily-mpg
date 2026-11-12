# Proposal

## Why

With a reasoning model behind a Custom OpenAI endpoint (llama-server with `--reasoning on`), every summary stage thinks, including the translation and English-normalization passes. A blind benchmark on 4 real meetings (2026-11-12) showed thinking gives no translation quality gain (7.4 vs 7.25 of 10) but costs 7 s per summary on Qwen3.8-27B and 22 s on 35B MoE models. The report stage does gain from thinking (5.0 → 6.7), so thinking cannot simply be turned off on the server.

## What Changes

- Requests to a Custom OpenAI-compatible endpoint for the translation and English-normalization stages carry `chat_template_kwargs: {"enable_thinking": false}`. The report and chunk stages are unchanged and keep the server's reasoning setting.
- If the endpoint rejects that field (HTTP 400/422 whose body names `chat_template_kwargs`), the request is sent once more without it, like the existing Ollama `reasoning_effort` fallback.
- No other provider's request body changes.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `summary-service`: new requirement for Custom OpenAI mechanical stages asking the chat template to skip thinking, with a one-shot compatibility fallback.
- `llm-provider-resilience`: the "not retried" requirement names the Custom OpenAI compatibility re-send as a different request, alongside the Ollama one.

## Impact

- `frontend/src-tauri/src/summary/llm_client.rs`: `generate_summary` / `build_chat_request` take whether the stage may think; `ChatRequest` gains an optional `chat_template_kwargs`; the compatibility re-send covers Custom OpenAI.
- `frontend/src-tauri/src/summary/processor.rs`: `run_markdown_transform` (translation, normalization) passes "no thinking"; the other calls pass "thinking allowed".
- Endpoints that ignore unknown fields (llama.cpp, vLLM, LM Studio) need no configuration. Endpoints that reject unknown fields cost one extra request per mechanical stage.
