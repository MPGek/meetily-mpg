# Spec Delta

## ADDED Requirements

### Requirement: Migration checksums tolerate line-ending differences
Before running migrations at startup, the system SHALL treat an applied migration as unchanged when its recorded checksum matches the embedded migration's SQL with CRLF or LF line endings, and SHALL update the recorded checksum to the embedded one and log the repair. An applied migration whose SQL differs in anything other than line endings SHALL still fail startup with a checksum mismatch.

#### Scenario: Migration recorded with LF, build embeds CRLF
- **WHEN** the database records a migration's checksum computed over LF line endings and the running build embeds the same SQL with CRLF line endings
- **THEN** the app starts normally, the recorded checksum is replaced with the embedded one, and a log line names the repaired migration version

#### Scenario: Migration recorded with CRLF, build embeds LF
- **WHEN** the database records a migration's checksum computed over CRLF line endings and the running build embeds the same SQL with LF line endings
- **THEN** the app starts normally and the recorded checksum is replaced with the embedded one

#### Scenario: Migration content really changed
- **WHEN** a recorded checksum matches neither the LF nor the CRLF form of the embedded SQL
- **THEN** the recorded checksum is left untouched and startup fails with the migration mismatch error as before

#### Scenario: Fresh database
- **WHEN** the database has no migration history yet
- **THEN** the repair step does nothing and all migrations are applied normally

### Requirement: Migration files have LF line endings in every checkout
The repository SHALL pin migration SQL files to LF line endings in the working tree regardless of OS or git line-ending settings, so builds on any machine embed identical migration bytes.

#### Scenario: Windows checkout with autocrlf enabled
- **WHEN** the repository is checked out on Windows with `core.autocrlf=true`
- **THEN** every file under `frontend/src-tauri/migrations/` has LF line endings on disk
