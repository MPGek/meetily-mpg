use log::{info, warn};
use tauri::{AppHandle, Emitter, Manager};

use super::manager::DatabaseManager;
use super::repositories::speaker::SpeakerRepository;
use super::repositories::summary::SummaryProcessesRepository;
use crate::state::AppState;

/// Initialize database on app startup
/// Handles first launch detection and conditional initialization
pub async fn initialize_database_on_startup(app: &AppHandle) -> Result<(), String> {
    // Check if this is the first launch (no database exists yet)
    let is_first_launch = DatabaseManager::is_first_launch(app)
        .await
        .map_err(|e| format!("Failed to check first launch status: {}", e))?;

    if is_first_launch {
        info!("First launch detected - will notify window when ready");

        // Delay event emission to ensure window is ready and React listeners are registered
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
            app_handle
                .emit("first-launch-detected", ())
                .expect("Failed to emit first-launch-detected event");
            info!("Emitted first-launch-detected after delay");
        });
    } else {
        // Normal flow - initialize database immediately
        let db_manager = DatabaseManager::new_from_app_handle(app)
            .await
            .map_err(|e| format!("Failed to initialize database manager: {}", e))?;

        // No summary run can be active in this process yet, so any `pending`
        // row was left by a previous process that exited mid-run.
        match SummaryProcessesRepository::fail_interrupted_runs(db_manager.pool()).await {
            Ok(0) => {}
            Ok(count) => info!("Marked {} interrupted summary run(s) as failed", count),
            Err(e) => warn!("Failed to mark interrupted summary runs as failed: {}", e),
        }

        // Cache voice clips are only listened to while a meeting is fresh;
        // after 30 days keep the embeddings and free the clip bytes.
        let pool = db_manager.pool().clone();
        tauri::async_runtime::spawn(async move {
            let cutoff = chrono::Utc::now() - chrono::Duration::days(30);
            match SpeakerRepository::strip_cache_clips_before(&pool, cutoff).await {
                Ok(0) => {}
                Ok(n) => info!("Stripped voice clips from {} cache voiceprint(s) older than 30 days", n),
                Err(e) => warn!("Failed to strip old cache voice clips: {}", e),
            }
        });

        app.manage(AppState { db_manager });
        info!("Database initialized successfully");
    }

    Ok(())
}
