# Spec Delta

## ADDED Requirements

### Requirement: Application logs persist in rotated files
The application SHALL write its log records both to standard output and to files in `<app data>/com.meetily.ai/logs` (release builds) or `<app data>/com.meetily.ai/logs-dev` (debug builds), named `meetily.log`. When a file reaches 10 MB the system SHALL rotate it and keep at most 5 rotated files, deleting only its own rotated log files. Each record SHALL carry a local timestamp with milliseconds, the level and the module target.

#### Scenario: Diagnosing a past meeting
- **WHEN** a release build records a meeting and is closed
- **THEN** the meeting's application log records SHALL be readable afterwards in `<app data>/com.meetily.ai/logs/meetily.log` or its rotated files

#### Scenario: Other files in the log folder are kept
- **WHEN** log rotation deletes old files
- **THEN** `panic.log` and any file that is not one of the rotated `meetily_<timestamp>.log` files SHALL stay untouched

#### Scenario: Log folder cannot be created
- **WHEN** the log folder cannot be created at startup
- **THEN** the application SHALL still start, logging to standard output only

### Requirement: Log level defaults and override
By default the application SHALL record `info` and above from its own code and `warn` and above from dependencies. When the `RUST_LOG` environment variable holds a single level name (for example `debug`), that level SHALL apply to all records instead.

#### Scenario: Debugging on a test PC
- **WHEN** the app is started with `RUST_LOG=debug`
- **THEN** debug records SHALL appear in the console and in the log files

### Requirement: Retained logs exclude credentials
Because log files are kept on disk, log records SHALL NOT contain credentials: no API keys, auth tokens or token prefixes, and for user-configured endpoint URLs only the scheme, host and port.

#### Scenario: Custom OpenAI endpoint with a query key
- **WHEN** a summary uses a custom OpenAI endpoint such as `https://host/v1?api-key=secret`
- **THEN** the log SHALL show only `https://host`
