# Design

## Context

`generate_summary` builds one OpenAI-compatible body per call via `build_chat_request`. Ollama already gets `reasoning_effort: "none"` on every stage, with a one-shot re-send without the field when Ollama rejects it. Custom OpenAI gets only `max_tokens` / `temperature` / `top_p`. The mechanical stages (translation, English normalization) all go through `run_markdown_transform`; the report and chunk stages call `generate_summary` directly.

## Decisions

- **D1. Per-call flag, not a setting.** `generate_summary` and `build_chat_request` take `allow_thinking: bool`. `run_markdown_transform` passes `false`; the three direct calls pass `true`. No UI or config: the benchmark found no case where thinking helps translation.
- **D2. `chat_template_kwargs.enable_thinking = false`.** llama.cpp and vLLM pass `chat_template_kwargs` into the Jinja chat template; Qwen3.x, Gemma 4 and the other thinking templates benchmarked read `enable_thinking`. Templates without it ignore the key. `reasoning_effort` is not used for Custom OpenAI: llama-server treats it as a template kwarg too, but `"none"` is not a value those templates know.
- **D3. Only Custom OpenAI.** OpenAI, Groq and OpenRouter reject or ignore unknown fields in ways we do not test; Ollama keeps its own field. `ChatRequest.chat_template_kwargs` is `Option<serde_json::Value>`, skipped when `None`.
- **D4. Compatibility re-send generalised.** The existing Ollama branch becomes "the provider's compatibility field": Ollama → `reasoning_effort` (matched as before), Custom OpenAI with `allow_thinking == false` → `chat_template_kwargs` (matched on HTTP 400/422 whose lowercased body contains `chat_template_kwargs`). One re-send at most, as before.

## Risks

- A strict OpenAI-compatible proxy that rejects unknown fields pays one extra request per mechanical stage. Accepted: the re-send is cheap and bounded.
