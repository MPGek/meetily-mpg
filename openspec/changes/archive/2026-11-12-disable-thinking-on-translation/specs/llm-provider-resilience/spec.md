## MODIFIED Requirements

### Requirement: Authentication and validation failures are not retried

When a call to an LLM provider fails with an HTTP 401 or HTTP 403 response, the system SHALL NOT retry the request and SHALL surface the failure to the caller immediately. Other non-transient HTTP 4xx responses (e.g. 400, 404) SHALL likewise not be retried. A single compatibility re-send without a field the provider rejected (Ollama's `reasoning_effort`, a custom endpoint's `chat_template_kwargs`) is a different request, not a retry.

#### Scenario: Invalid API key
- **WHEN** an LLM provider responds with HTTP 401 or HTTP 403
- **THEN** the system SHALL surface the failure immediately, with no retry attempt

#### Scenario: Malformed request
- **WHEN** an LLM provider responds with HTTP 400 or HTTP 404
- **THEN** the system SHALL surface the failure immediately, with no retry attempt

#### Scenario: Ollama compatibility re-send is bounded
- **WHEN** Ollama rejects `reasoning_effort` with HTTP 400 and the compatibility re-send without that field also returns HTTP 400
- **THEN** the system SHALL surface the second failure, having sent exactly two requests in total

#### Scenario: Custom endpoint compatibility re-send is bounded
- **WHEN** a custom OpenAI-compatible endpoint rejects `chat_template_kwargs` with HTTP 400 and the compatibility re-send without that field also returns HTTP 400
- **THEN** the system SHALL surface the second failure, having sent exactly two requests in total
