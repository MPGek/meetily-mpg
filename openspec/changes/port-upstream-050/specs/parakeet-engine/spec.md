# Spec Delta

## MODIFIED Requirements

### Requirement: Model download with resume support
The system SHALL download Parakeet model files as a multi-file directory (encoder, decoder, preprocessor, vocab) from a version-pinned source, with progress reporting and HTTP range-resume. Every catalogued file SHALL have an exact byte size. A local file SHALL count as complete only at exactly that size. A resumed response SHALL be accepted only if its reported byte range continues the local file and ends at the exact size. A model SHALL become Available only when every file has exactly its catalogued size.

#### Scenario: Download parakeet-tdt-0.6b-v3-int8 model
- **WHEN** user clicks "Download" on the v3 Int8 model
- **THEN** system downloads 4 files (encoder-model.int8.onnx, decoder_joint-model.int8.onnx, nemo128.onnx, vocab.txt) and reports weighted progress

#### Scenario: Resume interrupted download
- **WHEN** download is interrupted at 60% and user resumes
- **THEN** system sends Range header to continue from the last byte received, and appends only after the server's partial response reports a range starting at that byte and ending at the file's exact size

#### Scenario: Completed file survives a failure in a later file
- **WHEN** the encoder has finished at its exact size, the next file fails (network loss or an HTTP error), and the user retries
- **THEN** the encoder SHALL NOT be deleted or requested again, and only the unfinished files SHALL be fetched

#### Scenario: Server ignores the range request
- **WHEN** a resume request receives a full `200` response instead of a partial one
- **THEN** the system SHALL replace the partial file from byte zero and SHALL report progress from the bytes actually confirmed, not from the discarded prefix

#### Scenario: Server rejects the range as unsatisfiable
- **WHEN** a resume request receives `416` reporting the file's exact total size
- **THEN** the system SHALL fetch the file again from byte zero, and SHALL fail the download if the `416` reports a different total

#### Scenario: Invalid or overlong response never publishes Available
- **WHEN** a response declares a length or byte range that does not match the catalogued size, or delivers more bytes than the catalogued size
- **THEN** the download SHALL fail with an error, the model SHALL NOT be reported Available, and bytes already confirmed SHALL be kept for a later resume

#### Scenario: Pinned source revision
- **WHEN** any catalogued Parakeet model is downloaded
- **THEN** the request URLs SHALL point at its Hugging Face repository at a fixed revision rather than a moving branch or a self-hosted mirror

#### Scenario: Downloads identify the app
- **WHEN** the system sends any Parakeet download request, including a range resume or a retry after `416`
- **THEN** the request SHALL carry the user agent `Meetily/<app version>`, as Whisper model downloads do
