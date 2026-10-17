# Proposal

## Why

On 2026-10-15 the app panicked at startup with `migration 20260817000000 was previously applied but has been modified`. The SQL had not changed. Only its line endings had: a merge re-checked the file out as CRLF (`core.autocrlf=true`), while the user's DB had recorded the checksum of the LF copy. `sqlx::migrate!` (sqlx 0.8.6) hashes the bytes on disk at compile time. So a migration's checksum depends on how the build machine checked it out, not on the commit. This user's DB already mixes both: 13 older migrations recorded with CRLF, 9 newer ones with LF. Any re-checkout, branch switch, or build from a checkout with the other line endings breaks startup again. That covers a Windows release built from an LF checkout, or the reverse.

## What Changes

- At startup, before running migrations, the app repairs recorded checksums that differ from the embedded migration only by line endings (CRLF vs LF). It updates the recorded checksum to the embedded one and logs each repair. A migration whose SQL really changed still fails startup as before.
- A `.gitattributes` rule pins `frontend/src-tauri/migrations/*.sql` to LF in every checkout on every OS. Builds then embed the same bytes, and the same checksums, no matter where they are built.
- Existing DBs whose migrations were recorded with CRLF (older upstream Windows installs, and the 13 older migrations in this user's DB) are healed by the startup repair on first launch of the new build. No manual step is needed.

## Capabilities

### New Capabilities

_None._

### Modified Capabilities

- `database`: adds a requirement that startup tolerates line-ending-only differences between applied and embedded migrations, while still rejecting real content changes.

## Impact

- Code: `frontend/src-tauri/src/database/manager.rs` (`DatabaseManager::new`, the single path every startup and legacy import goes through), plus a unit test.
- Repo: new root `.gitattributes`. On existing Windows checkouts, the migration files need one re-checkout to become LF.
- Dependencies: none new (`sha2` is already a direct dependency).
- Data: writes to `_sqlx_migrations.checksum` only for rows whose normalized SQL matches. No schema change.
