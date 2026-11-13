#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

fn main() {
    // Respect RUST_LOG from the environment (e.g. RUST_LOG=debug on a test PC); default info.
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    // Async logger will be initialized lazily when first needed (after Tauri runtime starts)
    log::info!("Starting application...");
    app_lib::run();
}
