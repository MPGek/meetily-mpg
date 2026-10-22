# Spec Delta

## MODIFIED Requirements

### Requirement: Transcript chunking for large inputs
The system SHALL split transcripts into chunks that fit within the model's token threshold when the full text exceeds available context. A chunk shortened to end at a boundary SHALL prefer a line break, then a sentence boundary, then a word boundary, so that chunks normally start at the beginning of a speaker turn. Every character of the transcript SHALL appear in at least one chunk, including when a chunk is shortened to end at a line, sentence or word boundary, and chunking SHALL always make forward progress so it terminates for any chunk size and overlap. Each chunk's output SHALL be cleaned of model reasoning before it is combined. A chunk that fails SHALL be retried once; if it fails again, the whole summary run SHALL fail with a user-visible error and no partial summary SHALL be published.

#### Scenario: Chunk 50K-word transcript for Ollama
- **WHEN** transcript text exceeds the available token budget (context_size - 300)
- **THEN** system splits into sequential chunks and processes each, combining results

#### Scenario: Chunk ends at a line break
- **WHEN** a chunk's size limit falls inside a speaker turn and a line break lies before it, further from the chunk start than the overlap
- **THEN** the chunk ends right after that line break and the next chunk starts with the following turn's `[MM:SS] Label:` prefix

#### Scenario: Boundary snap-back longer than the overlap loses no text
- **WHEN** a chunk's last sentence boundary (". ") lies further back from the chunk's size limit than the configured overlap
- **THEN** the text between that boundary and the size limit SHALL appear at the start of the next chunk rather than being skipped

#### Scenario: Boundary inside the overlap is not used
- **WHEN** the only line, sentence or word boundary in a chunk lies within the overlap length from the chunk's start
- **THEN** the system SHALL end the chunk at its size limit instead of at that boundary, so the next chunk still starts after the current one

#### Scenario: Overlap equal to the chunk size still terminates
- **WHEN** the configured overlap is equal to or larger than the chunk size
- **THEN** each new chunk SHALL start at least one character after the previous chunk's start, and chunking SHALL finish with the final chunk ending at the end of the text

#### Scenario: Multi-byte text is split on character boundaries
- **WHEN** the transcript contains multi-byte (non-ASCII) characters near a chunk boundary
- **THEN** every chunk SHALL be valid text that starts and ends on a character boundary

#### Scenario: Chunk reasoning never reaches the combine step
- **WHEN** a chunk's model output contains a `<think>…</think>` block followed by visible summary text
- **THEN** only the visible summary text of that chunk is included in the input to the combine step

#### Scenario: Failed chunk succeeds on retry
- **WHEN** a chunk's first attempt fails (a request error, or output with no visible content after cleaning) and its second attempt succeeds
- **THEN** the run continues with that chunk's second output and completes normally

#### Scenario: Chunk fails twice
- **WHEN** a chunk fails on both its first attempt and its retry
- **THEN** the run ends as failed with an error that names the failed section (e.g. "transcript section 3 of 7") and asks the user to retry
- **AND** no combine or final-report call is made for that run
- **AND** the meeting's previously saved summary, if any, remains the displayed summary

#### Scenario: Cancellation is not retried
- **WHEN** the user cancels while a chunk is being processed
- **THEN** the chunk is not retried and the run ends as cancelled, not failed

## ADDED Requirements

### Requirement: Summary prompts explain speaker labels
Every summary stage that reads transcript text (chunk and final report) SHALL tell the model four things:
- `Me` is the recording owner.
- A label ending in `(?)` is an automatic guess that may be wrong.
- When the content contradicts such a label, the model SHALL trust the content.
- `[mic]` marks a speaker on the recording owner's side: the owner or someone in the same room.

The combine stage SHALL keep any uncertainty wording it receives.

#### Scenario: Single-pass summary
- **WHEN** a transcript is summarized in a single pass
- **THEN** the final-report prompt contains the speaker-label explanation

#### Scenario: Chunked summary
- **WHEN** a long transcript is summarized in chunks
- **THEN** every chunk prompt and the final-report prompt contain the speaker-label explanation

### Requirement: Uncertain attributions are not stated as fact
The summary prompts SHALL instruct the model to word decisions, statements and action items from a `(?)`-labeled speaker as uncertain (for example "probably Boris"), or to describe the speaker without a name. The uncertainty SHALL be written as prose, not as the `(?)` marker, so that it survives the translation stage.

#### Scenario: Action item from an auto-matched speaker
- **WHEN** a turn labeled `Boris (?)` says "I'll send the draft tomorrow"
- **THEN** the prompt instructs the model to attribute the action item as uncertain (e.g. "probably Boris") rather than to "Boris" outright
