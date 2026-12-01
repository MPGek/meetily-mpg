# Tasks

Upstream tag `v0.5.0` is fetched locally; compare with `git show <sha>` or `git diff v0.4.1 v0.5.0 -- <path>`. Rust commands run from the repo root.

## 1. Pin Rust (21de5b5)

- [x] 1.1 Add `rust-toolchain.toml` (channel 1.97.1) and pin `dtolnay/rust-toolchain` to 1.97.1 in `build.yml`, `build-windows.yml`, `build-devtest.yml`, `build-macos.yml`, `build-linux.yml`, each with the unpin condition; verify: `grep -c 'toolchain: "1.97.1"' .github/workflows/*.yml` shows 1 for each of the five, and `rustup show active-toolchain` in the repo prints 1.97.1.

## 2. One owner per stop (ff55ca1)

- [x] 2.1 In `audio/recording/stop.rs` add `StopOutcome`, the `IS_RECORDING_STOPPING` flag, a drop guard and `admit_stop`; `stop_recording` returns `Result<StopOutcome, String>`; verify: `cargo test -p meetily --lib recording::stop` passes, including `only_one_stop_owns_the_shutdown_until_it_ends` and `stop_outcomes_match_the_ipc_contract`.
- [x] 2.2 The `stop_recording` command (`lib.rs`) returns the outcome and runs the flag reset and notification only on `Stopped`; both tray handlers (`tray.rs`) emit `recording-stop-complete` only on `Stopped` and refresh the menu on `NotActive`; verify: `cargo check -p meetily` succeeds.
- [x] 2.3 `stopRecording` IPC returns `StopOutcome`; `RecordingControls` skips `onRecordingStop` unless the outcome is `stopped`; verify: `pnpm exec tsc --noEmit -p .` in `frontend/` is clean.
- [ ] 2.4 Manual (live app): start a recording, click Stop in the app, then Stop Recording in the tray while it saves; verify: the meeting is saved once, with speaker names, and the log shows `Stop request ignored: AlreadyStopping`.

## 3. Persistent rotated logs (#755 core)

- [x] 3.1 Move `tauri-plugin-log` to the common dependencies; add `log_plugin()` in `lib.rs` (stdout + `Folder` target `meetily`, `KeepSome(5)`, 10 MB, local time, `RUST_LOG` override, no files if the folder cannot be created); remove `env_logger` from `main.rs` and `show_console`; verify: `cargo check -p meetily` succeeds.
- [x] 3.2 Stop logging the auth-token prefix (`api/api.rs`) and log only the origin of the custom OpenAI endpoint (`summary/service.rs`); verify: `grep -n "Found auth token\|custom OpenAI endpoint" -A5` shows neither value printed.
- [ ] 3.3 Manual (release build): run the app, record a short meeting, close it; verify: `%APPDATA%\com.meetily.ai\logs\meetily.log` holds the session, `panic.log` is still there, and `show_console` prints new records.

## 4. Parakeet v3 source (d16c04f)

- [x] 4.1 Point the v3 spec at `huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce` and add the Meetily user agent to the Parakeet client; verify: `X-Linked-Size` of the three model files and `Content-Length` of `vocab.txt` at that revision equal `PARAKEET_V3_ARTIFACTS` (652183999, 18202004, 139764, 93939).

## 5. External links (4a41233)

- [x] 5.1 `open_external_url` validates HTTPS with `url::Url` and spawns `explorer`/`open`/`xdg-open` with the URL as one argument; verify: `cargo test -p meetily --lib external_url` passes.

## 6. Wrap-up

- [x] 6.1 Run the touched test modules and `openspec validate port-upstream-050`; verify: both pass.
- [x] 6.2 `graphify update .`; verify: it completes.
