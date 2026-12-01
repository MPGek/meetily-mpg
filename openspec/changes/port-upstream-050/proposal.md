# Proposal

## Why

Upstream Meetily v0.5.0 (2026-11-14, 84 commits after v0.4.1) is mostly Linux support: PipeWire/PulseAudio capture, .deb/AppImage packages, Linux device IDs. A few changes also apply to this Windows-focused fork, which last synced at v0.4.1 (`git merge -s ours v0.4.1`, 113cdd4):
- CI builds on `dtolnay/rust-toolchain@stable`. Rust 1.100 moved build-script `OUT_DIR` one level deeper, and `tauri-build` 2.6.1 and `ort-sys` find the target dir by a fixed parent count. Upstream's Windows release build failed on it (`ort-sys` could not copy `DirectML.dll`).
- Two stop requests can both run the whole shutdown. `stop_recording` (`audio/recording/stop.rs`) checks only `IS_RECORDING`, which stays true until the end of the shutdown. A tray Stop during a UI Stop therefore runs a second tail with no manager, which emits a second `recording-stopped` (empty speaker assignments) and a second `recording-stop-complete`.
- Release builds keep no logs: `env_logger` writes to stdout, which a `windows_subsystem = "windows"` app does not have. Only `panic.log` survives a session.

## What Changes

- **Rust pinned to 1.97.1** (idea from upstream `21de5b5`, which pins 1.99.1). Add `rust-toolchain.toml` and pin every CI toolchain step to the same version. 1.97.1 is the version the fork is built with locally, so the local target cache stays valid. Unpin after `tauri-build >= 2.7` and `ort >= 2.0.0-rc.14`. No spec.
- **One owner per stop** (upstream `ff55ca1`, simplified). A `compare_exchange` flag admits one stop; the others return `already_stopping` (or `not_active`) without touching the shutdown. `stop_recording` returns a `StopOutcome` over IPC, and the tray and the Stop button run post-stop work only on `stopped`. Upstream's session-matching and Linux start-cancel parts are not needed: the fork has no automatic stop path.
- **Persistent rotated logs** (core of upstream #755, `beec9b8`/`defefec`). One `tauri-plugin-log` pipeline replaces `env_logger`: stdout plus `logs/meetily.log` (`logs-dev` in debug builds), 5 x 10 MB rotation, startup continues without files if the folder cannot be created. `RUST_LOG=<level>` keeps working as an override. Two log lines that could leak credentials are trimmed (auth-token prefix, custom OpenAI endpoint). Upstream's per-chunk log rewrites across 28 files are not ported.
- **Parakeet v3 from Hugging Face** (upstream `d16c04f`). The v3 source moves from the self-hosted mirror to `istupakov/parakeet-tdt-0.6b-v3-onnx` at revision `8f23f0c0`; the file sizes are byte-identical. Parakeet downloads send `User-Agent: Meetily/<version>` like Whisper downloads.
- **External links open safely** (upstream `4a41233`, without the new `open` crate). `open_external_url` accepts only HTTPS URLs and opens them with `explorer` instead of `cmd /C start`, which splits a URL at `&` and runs the rest as a command. No spec.

Not ported: Linux capture and packaging, device-ID migration (`ee4d607`, `8f62458`; Linux ID format), default-device following and system-audio recovery (`7005086`; Linux-only code), mixer late-sample fix (`70b829f`; Linux-only), OpenSSL 4 `llama-helper` fix (`4cf4836`; macOS runners), feedback page and seasonal doodles.

## Capabilities

### New Capabilities
- `app-logging`: where application logs go, how long they are kept, the level defaults, and keeping credentials out of retained logs. `panic-logging` stays separate (panic records only).

### Modified Capabilities
- `audio-engine`: adds "One owner per recording stop".
- `parakeet-engine`: "Model download with resume support" pins every model to a Hugging Face revision and requires the Meetily user agent.

## Impact

- **Rust**: `audio/recording/stop.rs`, `audio/recording_commands.rs` (re-export), `lib.rs` (stop command, log plugin), `tray.rs`, `main.rs`, `console_utils/console_utils.rs`, `panic_log.rs` (`APP_IDENTIFIER` visibility), `api/api.rs`, `summary/service.rs`, `parakeet_engine/parakeet_engine.rs`.
- **Dependencies**: `tauri-plugin-log` moves from macOS-only to all platforms (already in `Cargo.lock`; drops the unused `colored` feature). `env_logger` stays for the `asr-eval` binary.
- **Frontend**: `lib/ipc/recording.ts` (`StopOutcome`), `services/recordingService.ts`, `components/RecordingControls.tsx`.
- **IPC contract change**: `stop_recording` now returns `"stopped" | "already_stopping" | "not_active"` instead of `null`.
- **CI**: the five build workflows; new `rust-toolchain.toml` (rustup downloads 1.97.1 once on machines that only have `stable`).
- **User-visible**: release builds leave `meetily.log` files (up to ~60 MB) next to `panic.log`. Parakeet v3 downloads come from Hugging Face.
