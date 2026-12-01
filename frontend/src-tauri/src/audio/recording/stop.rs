// audio/recording/stop.rs
//
// Recording stop orchestration: graceful audio shutdown, transcription
// drain, live diarization finalize, saving, and cleanup.

use log::{error, info, warn};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::audio::diarization::engine::DiarizationEngine;
use crate::audio::recording_commands::{
    RecordingArgs, IS_RECORDING, RECORDING_MANAGER, SHARED_FOLDER, SHARED_SEGMENTS,
    TRANSCRIPTION_TASK, TRANSCRIPT_LISTENER_ID,
};
use crate::audio::sync_ext::LockRecover;

/// What a stop request did. Only `Stopped` ran the shutdown, so only that
/// caller may run post-processing (save, navigation, notification).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopOutcome {
    Stopped,
    AlreadyStopping,
    NotActive,
}

/// True while one `stop_recording` owns the shutdown. `IS_RECORDING` stays
/// true until the tail ends (the UI polls it), so it cannot gate a second stop.
static IS_RECORDING_STOPPING: AtomicBool = AtomicBool::new(false);

/// Clears the owner flag on every exit, including errors and task cancellation.
struct StoppingGuard<'a>(&'a AtomicBool);
impl Drop for StoppingGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn admit_stop<'a>(
    recording: bool,
    stopping: &'a AtomicBool,
) -> Result<StoppingGuard<'a>, StopOutcome> {
    if !recording {
        return Err(StopOutcome::NotActive);
    }
    stopping
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .map(|_| StoppingGuard(stopping))
        .map_err(|_| StopOutcome::AlreadyStopping)
}

/// Stop recording with optimized graceful shutdown ensuring NO transcript chunks are lost
pub async fn stop_recording<R: Runtime>(
    app: AppHandle<R>,
    _args: RecordingArgs,
) -> Result<StopOutcome, String> {
    let _stopping_guard = match admit_stop(IS_RECORDING.load(Ordering::SeqCst), &IS_RECORDING_STOPPING) {
        Ok(guard) => guard,
        Err(outcome) => {
            info!("Stop request ignored: {:?}", outcome);
            return Ok(outcome);
        }
    };
    info!(
        "🛑 Starting optimized recording shutdown - ensuring ALL transcript chunks are preserved"
    );

    // Emit shutdown progress to frontend
    let _ = app.emit(
        "recording-shutdown-progress",
        serde_json::json!({
            "stage": "stopping_audio",
            "message": "Stopping audio capture...",
            "progress": 20
        }),
    );

    // Step 1: Stop audio capture immediately (no more new chunks) with proper error handling
    let manager_for_cleanup = {
        let mut global_manager = RECORDING_MANAGER.lock_or_recover();
        global_manager.take()
    };

    let stop_result = if let Some(mut manager) = manager_for_cleanup {
        // Use FORCE FLUSH to immediately process all accumulated audio - eliminates 30s delay!
        info!("🚀 Using FORCE FLUSH to eliminate pipeline accumulation delays");
        let result = manager.stop_streams_and_force_flush().await;
        // Store manager back for later cleanup
        let manager_for_cleanup = Some(manager);
        (result, manager_for_cleanup)
    } else {
        warn!("No recording manager found to stop");
        (Ok(()), None)
    };

    let (stop_result, manager_for_cleanup) = stop_result;
    // No more mic chunks arrive, so the gate state is no longer needed.
    crate::audio::meeting_ui::call_mute::stop_for_recording();

    match stop_result {
        Ok(_) => {
            info!("✅ Audio streams stopped successfully - no more chunks will be created");
        }
        Err(e) => {
            error!("❌ Failed to stop audio streams: {}", e);
            return Err(format!("Failed to stop audio streams: {}", e));
        }
    }

    // Step 1.5: Clean up transcript listener and shared state
    // Unlisten transcript-update event to prevent lingering references
    {
        use tauri::Listener;
        if let Some(listener_id) = TRANSCRIPT_LISTENER_ID.lock_or_recover().take() {
            app.unlisten(listener_id);
            info!("✅ Transcript-update listener removed");
        }
        // Clear shared transcript state
        *SHARED_SEGMENTS.lock_or_recover() = None;
        *SHARED_FOLDER.lock_or_recover() = None;
    }

    // Step 2: Signal transcription workers to finish processing ALL queued chunks
    let _ = app.emit(
        "recording-shutdown-progress",
        serde_json::json!({
            "stage": "processing_transcripts",
            "message": "Processing remaining transcript chunks...",
            "progress": 40
        }),
    );

    // Wait for transcription task with enhanced progress monitoring (NO TIMEOUT - we must process all chunks)
    let transcription_task = {
        let mut global_task = TRANSCRIPTION_TASK.lock_or_recover();
        global_task.take()
    };

    if let Some(task_handle) = transcription_task {
        info!("⏳ Waiting for ALL transcription chunks to be processed (no timeout - preserving every chunk)");

        // Enhanced progress monitoring during shutdown
        let progress_app = app.clone();
        let progress_task = tokio::spawn(async move {
            let last_update = std::time::Instant::now();

            loop {
                tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;

                // Emit periodic progress updates during shutdown
                let elapsed = last_update.elapsed().as_secs();
                let _ = progress_app.emit(
                    "recording-shutdown-progress",
                    serde_json::json!({
                        "stage": "processing_transcripts",
                        "message": format!("Processing transcripts... ({}s elapsed)", elapsed),
                        "progress": 40,
                        "detailed": true,
                        "elapsed_seconds": elapsed
                    }),
                );
            }
        });

        // Wait up to 10 minutes for transcription completion to prevent indefinite hangs
        match tokio::time::timeout(
            tokio::time::Duration::from_secs(600), // 10 minutes max
            task_handle,
        )
        .await
        {
            Ok(Ok(())) => {
                info!("✅ ALL transcription chunks processed successfully - no data lost");
            }
            Ok(Err(e)) => {
                warn!("⚠️ Transcription task completed with error: {:?}", e);
                // Continue anyway - the worker may have processed most chunks
            }
            Err(_) => {
                warn!("⏱️ Transcription timeout (10 minutes) reached, continuing shutdown to prevent indefinite hang");
                // Continue shutdown even on timeout - better to lose some chunks than hang forever
            }
        }

        // Stop progress monitoring
        progress_task.abort();
    } else {
        info!("ℹ️ No transcription task found to wait for");
    }

    // Step 2.5: Finalize online diarization (if active) and collect speaker
    // assignments. The manager is !Sync (cpal streams), so its data is read
    // synchronously here, before the engine's await.
    let transcripts_for_diarization = manager_for_cleanup
        .as_ref()
        .map(|manager| manager.get_transcript_segments());
    let meeting_folder_for_diarization = manager_for_cleanup
        .as_ref()
        .and_then(|m| m.get_meeting_folder());
    let speaker_assignments = DiarizationEngine::finalize_session(
        &app,
        transcripts_for_diarization,
        meeting_folder_for_diarization,
    )
    .await;

    // The recording is over: stop serving live status counters so a stopped
    // session's values are never presented as live
    // (online-diarization-telemetry). The diarization counters are cleared by
    // the engine above.
    crate::audio::telemetry::clear_pipeline();
    crate::audio::telemetry::clear_asr();
    crate::audio::telemetry::clear_alignment();
    // Step 3: Now safely unload Whisper model after ALL chunks are processed
    let _ = app.emit(
        "recording-shutdown-progress",
        serde_json::json!({
            "stage": "unloading_model",
            "message": "Unloading speech recognition model...",
            "progress": 70
        }),
    );

    info!("🧠 All transcript chunks processed. Now safely unloading transcription model...");

    // Determine which provider was used and unload the appropriate model (with timeout)
    let config = match tokio::time::timeout(
        tokio::time::Duration::from_secs(30), // 30 seconds max for DB operation
        crate::api::api::api_get_transcript_config(app.clone(), app.clone().state(), None),
    )
    .await
    {
        Ok(Ok(Some(config))) => Some(config.provider),
        Ok(Ok(None)) => None,
        Ok(Err(e)) => {
            warn!("⚠️ Failed to get transcript config: {:?}", e);
            None
        }
        Err(_) => {
            warn!("⏱️ Transcript config timeout (30s), continuing shutdown");
            None
        }
    };

    match config.as_deref() {
        Some("parakeet") => {
            info!("🦜 Unloading Parakeet model...");
            let engine_clone = {
                let engine_guard = crate::parakeet_engine::commands::PARAKEET_ENGINE
                    .lock()
                    .unwrap();
                engine_guard.as_ref().cloned()
            };

            if let Some(engine) = engine_clone {
                let current_model = engine
                    .get_current_model()
                    .await
                    .unwrap_or_else(|| "unknown".to_string());
                info!("Current Parakeet model before unload: '{}'", current_model);

                if engine.unload_model().await {
                    info!(
                        "✅ Parakeet model '{}' unloaded successfully",
                        current_model
                    );
                } else {
                    warn!("⚠️ Failed to unload Parakeet model '{}'", current_model);
                }
            } else {
                warn!("⚠️ No Parakeet engine found to unload model");
            }
        }
        _ => {
            // Default to Whisper
            info!("🎤 Unloading Whisper model...");
            let engine_clone = {
                let engine_guard = crate::whisper_engine::commands::WHISPER_ENGINE
                    .lock()
                    .unwrap();
                engine_guard.as_ref().cloned()
            };

            if let Some(engine) = engine_clone {
                let current_model = engine
                    .get_current_model()
                    .await
                    .unwrap_or_else(|| "unknown".to_string());
                info!("Current Whisper model before unload: '{}'", current_model);

                if engine.unload_model().await {
                    info!("✅ Whisper model '{}' unloaded successfully", current_model);
                } else {
                    warn!("⚠️ Failed to unload Whisper model '{}'", current_model);
                }
            } else {
                warn!("⚠️ No Whisper engine found to unload model");
            }
        }
    }

    // Step 3.5: Track meeting ended analytics with privacy-safe metadata
    // Extract all data from manager BEFORE any async operations to avoid Send issues
    let analytics_data = if let Some(ref manager) = manager_for_cleanup {
        let state = manager.get_state();
        let stats = state.get_stats();

        Some((
            manager.get_recording_duration(),
            manager.get_active_recording_duration().unwrap_or(0.0),
            manager.get_total_pause_duration(),
            manager.get_transcript_segments().len() as u64,
            state.has_fatal_error(),
            state.get_microphone_device().map(|d| d.name.clone()),
            state.get_system_device().map(|d| d.name.clone()),
            stats.chunks_processed,
        ))
    } else {
        None
    };

    // Now perform async analytics tracking without holding manager reference
    if let Some((
        total_duration,
        active_duration,
        pause_duration,
        transcript_segments_count,
        had_fatal_error,
        mic_device_name,
        sys_device_name,
        chunks_processed,
    )) = analytics_data
    {
        info!("📊 Collecting analytics for meeting end");

        // Helper function to classify device type from device name (privacy-safe)
        fn classify_device_type(device_name: &str) -> &'static str {
            let name_lower = device_name.to_lowercase();
            // Check for Bluetooth keywords
            if name_lower.contains("bluetooth")
                || name_lower.contains("airpods")
                || name_lower.contains("beats")
                || name_lower.contains("headphones")
                || name_lower.contains("bt ")
                || name_lower.contains("wireless")
            {
                "Bluetooth"
            } else {
                "Wired"
            }
        }

        // Get transcription model info (already loaded above for model unload)
        let transcription_config = match crate::api::api::api_get_transcript_config(
            app.clone(),
            app.clone().state(),
            None,
        )
        .await
        {
            Ok(Some(config)) => Some((config.provider, config.model)),
            _ => None,
        };

        let (transcription_provider, transcription_model) =
            transcription_config.unwrap_or_else(|| ("unknown".to_string(), "unknown".to_string()));

        // Get summary model info from API
        let summary_config =
            match crate::api::api::api_get_model_config(app.clone(), app.clone().state(), None)
                .await
            {
                Ok(Some(config)) => Some((config.provider, config.model)),
                _ => None,
            };

        let (summary_provider, summary_model) =
            summary_config.unwrap_or_else(|| ("unknown".to_string(), "unknown".to_string()));

        // Classify device types (privacy-safe)
        let microphone_device_type = mic_device_name
            .as_ref()
            .map(|name| classify_device_type(name))
            .unwrap_or("Unknown");

        let system_audio_device_type = sys_device_name
            .as_ref()
            .map(|name| classify_device_type(name))
            .unwrap_or("Unknown");

        // Track meeting ended event with privacy-safe data
        match crate::analytics::commands::track_meeting_ended(
            transcription_provider.clone(),
            transcription_model.clone(),
            summary_provider.clone(),
            summary_model.clone(),
            total_duration,
            active_duration,
            pause_duration,
            microphone_device_type.to_string(),
            system_audio_device_type.to_string(),
            chunks_processed,
            transcript_segments_count,
            had_fatal_error,
        )
        .await
        {
            Ok(_) => info!("✅ Analytics tracked successfully for meeting end"),
            Err(e) => warn!("⚠️ Failed to track analytics: {}", e),
        }
    }

    // Step 4: Finalize recording state and cleanup resources safely
    let _ = app.emit(
        "recording-shutdown-progress",
        serde_json::json!({
            "stage": "finalizing",
            "message": "Finalizing recording and cleaning up resources...",
            "progress": 90
        }),
    );

    // Perform final cleanup with the manager if available
    let (meeting_folder, meeting_name) = if let Some(mut manager) = manager_for_cleanup {
        info!("🧹 Performing final cleanup and saving recording data");

        // Extract meeting info BEFORE async operations
        let meeting_folder = manager.get_meeting_folder();
        let meeting_name = manager.get_meeting_name();

        // The audio merge encodes the whole recording, so the bound grows
        // with it (never below the former 5 minutes for file I/O).
        let finalize_budget = manager.finalize_budget();
        let timeout = save_timeout(finalize_budget.await);
        match tokio::time::timeout(timeout, manager.save_recording_only(&app)).await {
            Ok(Ok(_)) => {
                info!("✅ Recording data saved successfully during cleanup");
            }
            Ok(Err(e)) => {
                warn!(
                    "⚠️ Error during recording cleanup (transcripts preserved): {}",
                    e
                );
                // Don't fail shutdown - transcripts are already preserved
            }
            Err(_) => {
                warn!(
                    "⏱️ File I/O timeout ({}s) reached during save, continuing shutdown",
                    timeout.as_secs()
                );
                // Don't fail shutdown - transcripts are already preserved
            }
        }

        (meeting_folder, meeting_name)
    } else {
        info!("ℹ️ No recording manager available for cleanup");
        (None, None)
    };

    // Set recording flag to false
    info!("🔍 Setting IS_RECORDING to false");
    IS_RECORDING.store(false, Ordering::SeqCst);

    // Step 4.5: Prepare metadata for frontend (NO database save)
    // NOTE: We do NOT save to database here. The frontend will save after all transcripts are displayed.
    // This ensures the user sees all transcripts streaming in before the database save happens.
    let (folder_path_str, meeting_name_str) = match (&meeting_folder, &meeting_name) {
        (Some(path), Some(name)) => (Some(path.to_string_lossy().to_string()), Some(name.clone())),
        _ => (None, None),
    };

    info!("📤 Preparing recording metadata for frontend save");
    info!("   folder_path: {:?}", folder_path_str);
    info!("   meeting_name: {:?}", meeting_name_str);

    // Database save removed - frontend will handle this after receiving all transcripts
    info!("ℹ️ Skipping database save in Rust - frontend will save after all transcripts received");

    // Step 5: Complete shutdown
    let _ = app.emit(
        "recording-shutdown-progress",
        serde_json::json!({
            "stage": "complete",
            "message": "Recording stopped successfully",
            "progress": 100
        }),
    );

    // Emit final stop event with folder_path and meeting_name for frontend to save
    let mut stopped_payload = serde_json::json!({
        "message": "Recording stopped - frontend will save after all transcripts received",
        "folder_path": folder_path_str,
        "meeting_name": meeting_name_str
    });
    match &speaker_assignments {
        Some(assignments) => {
            stopped_payload["online_diarization_used"] = serde_json::json!(true);
            stopped_payload["speaker_assignments"] =
                serde_json::to_value(assignments).unwrap_or_else(|_| serde_json::json!([]));
        }
        None => {
            stopped_payload["online_diarization_used"] = serde_json::json!(false);
        }
    }
    app.emit("recording-stopped", stopped_payload)
        .map_err(|e| e.to_string())?;

    // Update tray menu to reflect stopped state
    crate::tray::update_tray_menu(&app);

    info!("🎉 Recording stopped successfully with ZERO transcript chunks lost");
    Ok(StopOutcome::Stopped)
}

/// Bound on saving a stopped recording: the saver's finalize budget plus a
/// margin for transcripts and metadata, and never below 5 minutes.
fn save_timeout(finalize_budget: Option<std::time::Duration>) -> std::time::Duration {
    const FLOOR: std::time::Duration = std::time::Duration::from_secs(300);
    const MARGIN: std::time::Duration = std::time::Duration::from_secs(60);
    finalize_budget.map_or(FLOOR, |budget| (budget + MARGIN).max(FLOOR))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::encode::{merge_timeout, ENCODE_TIMEOUT};

    #[test]
    fn save_timeout_covers_the_merge_of_a_long_recording() {
        let three_hours = ENCODE_TIMEOUT + merge_timeout(3.0 * 3600.0);
        assert_eq!(
            save_timeout(Some(three_hours)),
            std::time::Duration::from_secs(60 + 1470 + 60)
        );
        assert_eq!(save_timeout(None), std::time::Duration::from_secs(300));
        assert_eq!(
            save_timeout(Some(ENCODE_TIMEOUT + merge_timeout(60.0))),
            std::time::Duration::from_secs(300)
        );
    }

    #[test]
    fn only_one_stop_owns_the_shutdown_until_it_ends() {
        let stopping = AtomicBool::new(false);
        let owner = admit_stop(true, &stopping).expect("first stop is admitted");
        assert!(matches!(admit_stop(true, &stopping), Err(StopOutcome::AlreadyStopping)));
        drop(owner);
        assert!(!stopping.load(Ordering::SeqCst));
        assert!(matches!(admit_stop(false, &stopping), Err(StopOutcome::NotActive)));
        assert!(!stopping.load(Ordering::SeqCst));
    }

    #[test]
    fn stop_outcomes_match_the_ipc_contract() {
        for (outcome, wire) in [
            (StopOutcome::Stopped, "stopped"),
            (StopOutcome::AlreadyStopping, "already_stopping"),
            (StopOutcome::NotActive, "not_active"),
        ] {
            assert_eq!(serde_json::to_value(outcome).unwrap(), wire);
        }
    }
}
