# Tasks

## 1. Startup checksum repair

- [x] 1.1 In `frontend/src-tauri/src/database/manager.rs`, add private `repair_line_ending_checksums(pool, migrator)` per design decision 1. It skips when `_sqlx_migrations` is absent, rewrites only rows matching the LF or CRLF form of the embedded SQL, and logs `warn` per repaired version. Verify with `cargo check` in `frontend/src-tauri`.
- [x] 1.2 In `DatabaseManager::new`, build the migrator once, call the repair, then `migrator.run(&pool)`. Verify that no other production path calls `migrate!(...).run` on a persistent DB (`grep -rn "migrate!" src`, where all other hits must be test modules).
- [x] 1.3 Add a `#[tokio::test]` in `manager.rs` per design decision 3. A CRLF-hash row is repaired and `run()` succeeds. An unrelated-hash row is untouched and `run()` returns `VersionMismatch`. A fresh DB without `_sqlx_migrations` is a no-op. Verify with `cargo test --lib database::manager`.

## 2. Pin migration line endings

- [x] 2.1 Create root `.gitattributes` with `frontend/src-tauri/migrations/*.sql text eol=lf`. Verify with `git check-attr eol frontend/src-tauri/migrations/20250916100000_initial_schema.sql` → `eol: lf`.
- [x] 2.2 Re-check out the migration files so the working copy picks up the rule: delete them, then `git checkout -- frontend/src-tauri/migrations`. Verify that `git ls-files --eol frontend/src-tauri/migrations` shows `w/lf` for all 22 and `git status` shows no migration changes.

## 3. Integration check

- [x] 3.1 Back up `%APPDATA%\com.meetily.ai\meeting_minutes.sqlite`, then run `frontend\dev-gpu.bat`. Verify that the app starts, the log shows a repair `warn` for each of the 13 older (CRLF-recorded) migrations, and every `_sqlx_migrations.checksum` now equals the SHA-384 of its LF file. A second launch must log no repairs.

## Workflow follow-up

- Run `graphify update .` after the code change.
- Archive the change once 3.1 is confirmed.
