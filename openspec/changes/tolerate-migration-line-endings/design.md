# Design

## Context

- `sqlx::migrate!("./migrations")` (sqlx 0.8.6) embeds each `.sql` file at compile time. `Migration::checksum` is `Sha384(sql bytes)`, and `Migration::sql` holds the exact embedded text. On `run()`, every applied row in `_sqlx_migrations` whose `checksum` differs from the embedded one aborts with `MigrateError::VersionMismatch`.
- sqlx 0.8 cannot ignore characters when hashing. `ignored-chars` in `sqlx.toml` only exists in 0.9.
- Every production startup path, including `import_legacy_database`, goes through `DatabaseManager::new` (`frontend/src-tauri/src/database/manager.rs`), which calls `sqlx::migrate!("./migrations").run(&pool)`. Tests create in-memory DBs with `migrate!` directly. They never have history, so they are unaffected.
- The git index holds all 22 migrations with LF. Working-copy line endings currently depend on each file's history, and the repo has no `.gitattributes`.

## Goals / Non-Goals

**Goals:**
- No startup failure when only line endings differ, whichever side has CRLF.
- Identical embedded bytes for builds on Windows, macOS and Linux from now on.

**Non-Goals:**
- Tolerating other whitespace or content edits to applied migrations. Those stay a hard error.
- Upgrading to sqlx 0.9.
- Changing how tests set up their DBs.

## Decisions

**1. Repair checksums before `run()`, in `DatabaseManager::new`.**
Build the migrator once (`let migrator = sqlx::migrate!("./migrations")`). If `_sqlx_migrations` exists, read `(version, checksum)` for every row. For each embedded migration whose recorded checksum differs from `migration.checksum`, compute `Sha384` of `sql` with every `\r\n` turned into `\n`, and of that LF text with every `\n` turned into `\r\n`. If the recorded checksum equals either one, run `UPDATE _sqlx_migrations SET checksum = ? WHERE version = ?` and log at `warn` with the version. Then call `migrator.run(&pool)` as before.
- Why here rather than wrapping `run()` and retrying on `VersionMismatch`: a single pre-pass handles several mismatched rows at once and never runs migrations against a half-checked history.
- Why rewrite the stored checksum instead of keeping a custom migrator with normalized checksums: sqlx keeps its standard behaviour. The repair is idempotent, and on a healthy DB it does nothing after the first launch.
- Alternative rejected: implementing our own `Migrator` over normalized SQL. That means more code and a fork of sqlx semantics.
- Keep the repair as a small private async fn (`repair_line_ending_checksums(&pool, &migrator)`) so the unit test can call it against an in-memory pool.

**2. `.gitattributes` at the repo root: `frontend/src-tauri/migrations/*.sql text eol=lf`.**
- Why LF rather than CRLF: LF matches the index, macOS and Linux checkouts, and the 9 migrations this fork added. Mixed DBs are healed by decision 1 anyway.
- Why not `-text`: `-text` stops git from normalizing a CRLF file that gets committed later. `text eol=lf` normalizes on commit and forces LF on checkout.

**3. Test with real embedded migrations.** In an in-memory DB, run all migrations, overwrite one row's checksum with the hash of its CRLF variant, call the repair, then assert `migrator.run()` succeeds. Overwrite another row with an unrelated hash and assert the repair leaves it alone and `run()` fails with `VersionMismatch`.

## Risks / Trade-offs

- [The repair hides an accidental edit that only changes line endings] → The change is semantically identical SQL, so accepting it is correct. A `warn` log is still left for each repair.
- [The repair hides a real content change] → It cannot. Only an exact hash match against one of the two line-ending forms of the embedded SQL triggers a rewrite.
- [Existing Windows working copies keep CRLF files until they are re-checked out] → The task list includes a one-time re-checkout of the migrations. Until then the startup repair covers the local dev DB.
- [Debug and release builds share one DB (`com.meetily.ai`), so each build flavour may rewrite checksums back and forth if their checkouts differ] → After `.gitattributes`, every checkout is LF, so this stops.

## Migration Plan

Ship the code and `.gitattributes` together. On the first launch of the new build, any CRLF-recorded rows are rewritten to LF checksums. Rollback: an older build compiled from a CRLF checkout would then fail on those rows. Re-checking out with CRLF does not help by itself, because the old build has no repair. In that case revert the checksums, or run the older build from an LF checkout.
