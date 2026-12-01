#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

fn main() {
    // Logging (stdout + rotated files, RUST_LOG override) is set up by app_lib::run.
    app_lib::run();
}
