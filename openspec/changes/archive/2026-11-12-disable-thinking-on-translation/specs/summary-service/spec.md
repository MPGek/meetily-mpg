## ADDED Requirements

### Requirement: Custom OpenAI mechanical stages ask the template to skip thinking
Requests to a custom OpenAI-compatible endpoint for the translation and English-normalization stages SHALL include `chat_template_kwargs: {"enable_thinking": false}`. Requests for the final-report and chunk stages, and requests to any other provider, SHALL NOT include `chat_template_kwargs`.

#### Scenario: Translation stage skips thinking
- **WHEN** the translation stage calls a custom OpenAI-compatible endpoint
- **THEN** the request body carries `chat_template_kwargs: {"enable_thinking": false}`

#### Scenario: Report stage keeps the server's reasoning setting
- **WHEN** the final-report stage calls a custom OpenAI-compatible endpoint
- **THEN** the request body does not contain `chat_template_kwargs`

#### Scenario: Other providers are unchanged
- **WHEN** a summary stage calls OpenAI, Groq, OpenRouter, or Ollama
- **THEN** the request body does not contain `chat_template_kwargs`

### Requirement: Rejected template kwargs fall back to one plain request
If a custom OpenAI-compatible endpoint rejects `chat_template_kwargs` with HTTP 400 or 422 and an error body that names the field, the system SHALL send the request once more without the field. Other errors SHALL be surfaced without a second request.

#### Scenario: Endpoint rejects the field
- **WHEN** the endpoint answers a translation or normalization request with HTTP 400 and an error body naming `chat_template_kwargs`
- **THEN** the system sends one more request with the same messages and without `chat_template_kwargs`, and uses that response

#### Scenario: Unrelated 400 is surfaced
- **WHEN** the endpoint answers with HTTP 400 for a reason that does not name `chat_template_kwargs`
- **THEN** the error is surfaced without a second request
