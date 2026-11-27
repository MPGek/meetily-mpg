//! `DiarizationEngine`: the entry point every other module uses for speaker
//! diarization (05 D2). It owns the live session's process-wide state and
//! wraps the offline pass, so no caller reaches into the tree's internals.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use log::{info, warn};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use sqlx::SqlitePool;
use tokio::sync::mpsc::Sender;
use tokio::task::JoinHandle;

use super::identity::prototypes::PrototypeStore;
use super::telemetry::{
    begin_stats, clear_stats, current_stats, ChannelStatusLine, DiarChannel, DiarChannelState,
    DiarizationMode, OnlineDiarizationStatus,
};
use crate::audio::recording_state::AudioChunk;
use super::streaming::units::{OnlineClusterEmbeddings, SpeakerAssignment, SpeakerTurn};
use crate::audio::embedder::{
    ENHANCED_EMBEDDING_DIM, ENHANCED_MODEL_TAG, TITANET_RECOGNITION_THRESHOLD,
};
use crate::audio::recording_saver::TranscriptSegment;
use crate::database::repositories::speaker::SpeakerRepository;
use super::streaming::processor::OnlineDiarizationProcessor;
use crate::audio::sync_ext::LockRecover;

/// The diarization capability's public surface.
pub struct DiarizationEngine;

// Online diarization worker: consumes embedding chunks and returns the
// processor (for finalize) when the channel closes
static ONLINE_DIARIZATION_TASK: Mutex<
    Option<JoinHandle<Result<Option<OnlineDiarizationProcessor>, String>>>,
> = Mutex::new(None);

// Shared prototype store for live Fast-mode recognition (design D6).
// Created at recording start, shared between the processor task and the
// assign_live_speaker command. Cleared at recording stop.
static ONLINE_DIARIZATION_STORE: Mutex<Option<Arc<RwLock<PrototypeStore>>>> =
    Mutex::new(None);

// Session data retained between recording stop and the frontend-initiated
// finalize_online_session call (which needs the meeting_id created by the
// frontend save). Holds cluster embeddings for persistence + enrollment,
// the raw per-channel chunk buffers for ground-truth block enrollment, and
// the expected-speaker list for the meeting row.
pub(crate) struct OnlineSessionData {
    pub cluster_embeddings: OnlineClusterEmbeddings,
    pub live_bindings: std::collections::HashMap<String, String>,
    pub expected_speaker_ids: Vec<String>,
    /// Raw timestamped mic-channel chunk embeddings (`(start, end, embedding)`),
    /// for enrolling user-assigned blocks as ground truth.
    pub mic_embeddings: Vec<(f32, f32, Vec<f32>)>,
    /// Raw timestamped system-channel chunk embeddings.
    pub sys_embeddings: Vec<(f32, f32, Vec<f32>)>,
    /// Teams call activity observed during the session (teams-ui-speaker-names);
    /// empty when observation was off or saw nothing.
    pub teams_activity: Vec<crate::database::repositories::speaker::TeamsActivityRow>,
    /// The same activity as change events, for the meeting folder's
    /// `teams-activity.json` (teams-speaker-turns D6).
    pub teams_file: Option<crate::audio::meeting_ui::teams::activity_file::ActivityFile>,
}

pub(crate) static ONLINE_SESSION_DATA: Mutex<Option<OnlineSessionData>> = Mutex::new(None);

// Teams call observer of the running recording (teams-ui-speaker-names D1).
static ONLINE_TEAMS_OBSERVER: Mutex<Option<crate::audio::meeting_ui::teams::observer::TeamsObserver>> =
    Mutex::new(None);

/// The running session's Teams activity, for live turn naming. Non-blocking:
/// None while no observer runs or the slot is momentarily busy.
pub(crate) fn live_teams_activity(
) -> Option<Arc<Mutex<crate::audio::meeting_ui::teams::activity::TeamsActivity>>> {
    ONLINE_TEAMS_OBSERVER.try_lock().ok()?.as_ref().map(|o| o.activity())
}

// Expected speaker IDs passed at recording start, stored so stop_recording
// can include them in the session data for finalize_online_session.
static ONLINE_EXPECTED_SPEAKER_IDS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A single-turn (single-block) speaker override recorded during Fast-mode
/// recording (design D10): relabels the transcript(s) overlapping
/// [start_secs, end_secs] of the given cluster to a registry speaker.
/// Display-only during recording; applied at stop-time finalize.
#[derive(Debug, Clone)]
pub(crate) struct TurnOverride {
    pub cluster_label: String,
    pub start_secs: f64,
    pub end_secs: f64,
    pub speaker_id: String,
}

// Per-turn overrides recorded mid-recording (scope='block' in
// assign_live_speaker). Consumed and cleared by finalize_online_session, which
// applies them to the meeting's transcripts after the meeting row exists.
pub(crate) static ONLINE_TURN_OVERRIDES: Mutex<Vec<TurnOverride>> = Mutex::new(Vec::new());

/// The per-turn overrides recorded so far, as display-side protected windows
/// (05b 3.3). Read-only: `finalize_online_session` remains the one place that
/// consumes and clears them.
pub(crate) fn live_turn_override_windows(
    saw_system_audio: bool,
) -> Vec<super::streaming::reconcile::ProtectedWindow> {
    ONLINE_TURN_OVERRIDES
        .lock_or_recover()
        .iter()
        .map(|o| super::streaming::reconcile::ProtectedWindow {
            // Same channel rule the binding path uses: `MIC_SPEAKER_` is
            // always the microphone, and a bare `SPEAKER_` is the system
            // channel only in a session that captured one.
            source_device: if !o.cluster_label.starts_with("MIC_SPEAKER_") && saw_system_audio {
                "System".to_string()
            } else {
                "Microphone".to_string()
            },
            start: o.start_secs,
            end: o.end_secs,
        })
        .collect()
}

/// What a live session needs to start. Fixed for the whole session: a
/// mid-recording settings change must not split it (05 D4).
pub struct LiveSessionConfig {
    /// Parsed from the frontend's `diarizationMode` string.
    pub mode: DiarizationMode,
    /// The user's speaker maximum; `None` means the configured ceiling.
    pub max_speakers: Option<i32>,
    /// True when a system-audio device was selected, which fixes the session's
    /// microphone label prefix.
    pub has_system_device: bool,
    pub expected_speaker_ids: Vec<String>,
}

impl DiarizationEngine {
    /// Read access to the live prototype store while a session runs, for the
    /// speaker commands that clear or inspect it. Non-blocking: a speaker
    /// command must never wait on a live session, so a contended lock reports
    /// "no store" rather than blocking (05 task 5.7).
    pub fn live_prototype_store() -> Option<Arc<RwLock<PrototypeStore>>> {
        ONLINE_DIARIZATION_STORE
            .try_lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// Start a live diarization session: clear state from any previous run,
    /// load the prototype store for live recognition, construct the processor
    /// and spawn the task that drains speech chunks until the channel closes.
    ///
    /// Returns the sender the recording pipeline should feed, or `None` when
    /// diarization is off for this session or its models are unavailable (the
    /// frontend is told through `online-diarization-unavailable`, as before).
    pub async fn start_live_session<R: Runtime>(
        app: &AppHandle<R>,
        cfg: LiveSessionConfig,
    ) -> Option<Sender<AudioChunk>> {
        // Every new session starts from zero diarization activity: drop any
        // counters left behind by a previous run (including one that never
        // reached stop), so a crashed or diarization-off session can never
        // show stale values.
        clear_stats();
        let mut chunk_sender: Option<Sender<AudioChunk>> = None;

        // Store expected speaker IDs so stop_recording can include them in session data.
        {
            let mut stored_ids = ONLINE_EXPECTED_SPEAKER_IDS.lock_or_recover();
            *stored_ids = cfg.expected_speaker_ids.clone();
        }

        // Fresh live word-diarization session: clear live turns + the provisional
        // block set so no state from a previous recording leaks in
        // (live-word-level-diarization).
        super::streaming::reconcile::reset_session();

        if cfg.mode.is_online() {
            // Bounded: same reasoning as `transcription_sender` (already-coalesced
            // segments, so 32 pending is a large multi-minute backlog).
            let (embedding_sender, embedding_receiver) =
                tokio::sync::mpsc::channel::<AudioChunk>(32);

            // The microphone label prefix is fixed for the whole session by the
            // caller's device choice: a stereo session namespaces mic clusters
            // as MIC_SPEAKER_NN, a mono one uses SPEAKER_NN.
            let has_system_device = cfg.has_system_device;

            // Live status counters for this session (online-diarization-telemetry).
            // Installed before the processor starts, so the status lines report
            // unavailable (not stale values) if model initialization fails.
            let stats = begin_stats(cfg.mode, has_system_device);

            // Channel carrying live speaker turns (Fast mode) from the blocking
            // processor back to the async side for emission to the frontend.
            let (turn_sender, mut turn_receiver) =
                tokio::sync::mpsc::unbounded_channel::<SpeakerTurn>();
            let app_for_turns = app.clone();
            let _turn_forwarder = tokio::spawn(async move {
                while let Some(turn) = turn_receiver.recv().await {
                    if let Err(e) = app_for_turns.emit("online-speaker-turn", turn) {
                        warn!("Failed to emit online speaker turn: {}", e);
                    }
                }
            });

            // Load prototype store for live recognition (Fast mode) and store
            // it in a static so the assign_live_speaker command can access it.
            let candidate_ids = if cfg.expected_speaker_ids.is_empty() {
                None
            } else {
                Some(cfg.expected_speaker_ids.clone())
            };
            // Fresh session: clear any stale per-turn overrides from a previous run.
            ONLINE_TURN_OVERRIDES.lock_or_recover().clear();
            let pool = {
                let state = app.state::<crate::state::AppState>();
                state.db_manager.pool().clone()
            };
            let store_model_tag = crate::audio::embedder::ENHANCED_MODEL_TAG;
            let prototype_store = match PrototypeStore::load_with_model(
                &pool,
                candidate_ids,
                has_system_device,
                store_model_tag,
            )
            .await
            {
                Ok(store) => {
                    let arc = Arc::new(RwLock::new(store));
                    {
                        let mut global_store = ONLINE_DIARIZATION_STORE.lock_or_recover();
                        *global_store = Some(arc.clone());
                    }
                    Some(arc)
                }
                Err(e) => {
                    warn!("Failed to load prototype store: {}", e);
                    None
                }
            };

            let app_for_processor = app.clone();
            let app_for_event = app.clone();
            let task = tokio::task::spawn_blocking(
                move || -> Result<Option<OnlineDiarizationProcessor>, String> {
                    let max_speakers_usize = cfg.max_speakers.filter(|m| *m > 0).unwrap_or(0) as usize;
                    let mut processor = match OnlineDiarizationProcessor::new_with_app(
                        &app_for_processor,
                        cfg.mode,
                        max_speakers_usize,
                        has_system_device,
                        Some(turn_sender),
                        prototype_store,
                    ) {
                        Ok(processor) => processor,
                        Err(e) => {
                            warn!("Online diarization unavailable: {}", e);
                            let _ = app_for_event.emit(
                                "online-diarization-unavailable",
                                serde_json::json!({ "error": e }),
                            );
                            return Err(e);
                        }
                    };
                    // Attach the live status counters so the two status lines can
                    // report this channel's progress while the recording runs.
                    processor.attach_stats(stats);
                    let mut receiver = embedding_receiver;
                    while let Some(chunk) = receiver.blocking_recv() {
                        processor.process_chunk(chunk);
                    }
                    Ok(Some(processor))
                },
            );
            {
                let mut global_task = ONLINE_DIARIZATION_TASK.lock_or_recover();
                *global_task = Some(task);
            }
            info!(
                "🎙️ Online diarization processor spawned (mode: {:?})",
                cfg.mode
            );
            chunk_sender = Some(embedding_sender);
        } else {
            info!("ℹ️ Online diarization disabled (mode: {:?})", cfg.mode);
        }

        chunk_sender
    }
}

impl DiarizationEngine {
    /// Start observing the Teams call window for this recording when the
    /// opt-in setting is on (teams-ui-speaker-names). `clock` returns
    /// recording-relative seconds, the same clock transcript times use.
    /// Called after the recording started, for a live-diarized session with a
    /// system device.
    pub fn start_teams_observer(clock: crate::audio::meeting_ui::teams::observer::Clock, rooms: Vec<String>) {
        if !super::config::teams_speaker_names_enabled() {
            crate::audio::meeting_ui::teams::observer::session_log(
                "Recording started: Teams speaker names are off in settings",
            );
            return;
        }
        let previous = ONLINE_TEAMS_OBSERVER
            .lock_or_recover()
            .replace(crate::audio::meeting_ui::teams::observer::TeamsObserver::start(clock, rooms));
        if let Some(stale) = previous {
            let _ = stale.stop();
        }
    }

    /// Stop the Teams observer, if one runs, and return its activity
    /// intervals.
    fn stop_teams_observer() -> (
        Vec<crate::database::repositories::speaker::TeamsActivityRow>,
        Option<crate::audio::meeting_ui::teams::activity_file::ActivityFile>,
    ) {
        let Some(observer) = ONLINE_TEAMS_OBSERVER.lock_or_recover().take() else {
            return (Vec::new(), None);
        };
        let activity = observer.stop();
        let activity = activity.lock_or_recover();
        let file = crate::audio::meeting_ui::teams::activity_file::ActivityFile::from_activity(
            &activity,
            crate::audio::meeting_ui::teams::observer::TICK_S,
        );
        (activity.rows(), Some(file))
    }
}

impl DiarizationEngine {
    /// Finish a live session at recording stop: join the drain task, run the
    /// stop-time token repair against the saved meeting audio, and produce the
    /// per-transcript speaker assignments. The cluster embeddings and live
    /// bindings are held for `persist_session`, which runs once the frontend
    /// has created the meeting row.
    ///
    /// `transcripts` and `meeting_folder` are read from the recording manager
    /// by the caller: the manager is `!Sync` (it owns cpal streams), so no
    /// reference to it may be held across this await.
    ///
    /// `None` when no session was active or the processor never became
    /// available; every failure mode is logged, never surfaced as an error,
    /// exactly as at the call site this came from.
    pub async fn finalize_session<R: Runtime>(
        app: &tauri::AppHandle<R>,
        transcripts: Option<Vec<TranscriptSegment>>,
        meeting_folder: Option<PathBuf>,
    ) -> Option<Vec<SpeakerAssignment>> {
        // The embedding channel was closed when the pipeline stopped, so the consumer
        // task has drained all speech chunks and returned the processor.
        let online_task = {
            let mut global_task = ONLINE_DIARIZATION_TASK.lock_or_recover();
            global_task.take()
        };

        // The recording is over: stop serving this session's live counters so
        // a stopped session's values are never presented as live
        // (online-diarization-telemetry). The caller clears the pipeline, ASR
        // and alignment telemetry it owns.
        clear_stats();

        // The recording is over, so is the Teams observation.
        let (teams_activity, teams_file) = Self::stop_teams_observer();

        if let Some(task_handle) = online_task {
            info!("⏳ Finalizing online diarization...");
            let processor = match task_handle.await {
                Ok(Ok(Some(processor))) => Some(processor),
                Ok(Ok(None)) => None,
                Ok(Err(e)) => {
                    warn!("⚠️ Online diarization unavailable: {}", e);
                    None
                }
                Err(e) => {
                    warn!("⚠️ Online diarization task panicked: {:?}", e);
                    None
                }
            };

            if let (Some(mut processor), Some(mut transcripts)) = (processor, transcripts) {
                // Stop-time repair (word-level-diarization-alignment 5.6): before
                // the N-way split, refine any segment still lacking refined tokens
                // (alignment off/missing during recording, or a block dropped by
                // queue overflow) against the saved post-flush meeting file.
                let align_settings = crate::audio::word_alignment::settings::current();
                match tokio::task::spawn_blocking(move || {
                    if align_settings.enabled {
                        if let Some(folder) = &meeting_folder {
                            if let Some(source) = meeting_span_source(folder) {
                                let n = crate::audio::word_alignment::refine::refine_segment_tokens(
                                    &mut transcripts,
                                    source.as_ref(),
                                    &align_settings,
                                );
                                if n > 0 {
                                    info!(
                                        "Stop-time alignment repair: refined {} segment(s) before split",
                                        n
                                    );
                                }
                            }
                        }
                    }
                    processor.finalize(&transcripts)
                })
                .await
                {
                    Ok(Ok((assignments, cluster_embeddings, live_bindings, display_pass))) => {
                        info!(
                            "✅ Online diarization finalized: {} speaker assignments, {} live bindings",
                            assignments.len(),
                            live_bindings.len()
                        );
                        // Promote the live rendering to its final revision
                        // (05b D2) before the cascade closes: display-only,
                        // and a no-op when nothing was displayed.
                        super::streaming::reconcile::finalize_session(app, &display_pass);
                        // Store cluster embeddings + live bindings for the
                        // frontend-initiated finalize_online_session call, which
                        // persists them once the meeting row exists.
                        let stored_expected = ONLINE_EXPECTED_SPEAKER_IDS.lock_or_recover().clone();
                        {
                            let mut session_data = ONLINE_SESSION_DATA.lock_or_recover();
                            // Move the raw buffers out of the cluster embeddings so
                            // the full chunk set is held exactly once between stop
                            // and finalize_online_session (no double-buffer clone).
                            let OnlineClusterEmbeddings {
                                mic,
                                sys,
                                saw_system_audio,
                                model_tag,
                                mic_raw,
                                sys_raw,
                            } = cluster_embeddings;
                            *session_data = Some(OnlineSessionData {
                                mic_embeddings: mic_raw,
                                sys_embeddings: sys_raw,
                                cluster_embeddings: OnlineClusterEmbeddings {
                                    mic,
                                    sys,
                                    saw_system_audio,
                                    model_tag,
                                    mic_raw: Vec::new(),
                                    sys_raw: Vec::new(),
                                },
                                live_bindings,
                                expected_speaker_ids: stored_expected,
                                teams_activity,
                                teams_file,
                            });
                        }
                        Some(assignments)
                    }
                    Ok(Err(e)) => {
                        warn!("⚠️ Online diarization finalize failed: {}", e);
                        None
                    }
                    Err(e) => {
                        warn!("⚠️ Online diarization finalize panicked: {:?}", e);
                        None
                    }
                }
            } else {
                info!("ℹ️ Online diarization processor not available");
                None
            }
        } else {
            info!("ℹ️ No online diarization task was active");
            None
        }
    }
}

/// Resolve a repair-path span source over a meeting's saved audio file
/// (word-level-diarization-alignment 5.6). The mic/system channel mapping is
/// baked into the returned source. `None` when the file/ffmpeg is unavailable.
fn meeting_span_source(
    folder: &std::path::Path,
) -> Option<Box<dyn crate::audio::word_alignment::refine::AudioSpanSource>> {
    use crate::audio::word_alignment::refine::FileSpanSource;
    let audio_path = match crate::audio::audio_file::find_audio_file(folder) {
        Ok(p) => p,
        Err(e) => {
            warn!("Alignment repair: no audio file in meeting folder: {}", e);
            return None;
        }
    };
    // Resolve the layout from the decoded audio (first-packet fallback when the
    // container omits the channel count) so spans are read from the same channel
    // the segment was transcribed from.
    let layout = match crate::audio::decoder::detect_channel_layout(&audio_path) {
        Ok(layout) => layout,
        Err(e) => {
            warn!(
                "Alignment repair: channel layout detection failed for {}: {}",
                audio_path.display(),
                e
            );
            crate::audio::decoder::ChannelLayout::Unknown
        }
    };
    if layout.channels().is_none() {
        warn!(
            "Alignment repair: channel layout unknown for {}; treating spans as mono",
            audio_path.display()
        );
    }
    let stereo = layout.is_stereo();
    match FileSpanSource::new(audio_path, stereo) {
        Ok(s) => Some(Box::new(s)),
        Err(e) => {
            warn!("Alignment repair: span source init failed: {}", e);
            None
        }
    }
}

/// One live speaker correction, as the command receives it.
pub struct LiveSpeakerAssignment {
    pub cluster_label: String,
    pub speaker_id: Option<String>,
    pub new_name: Option<String>,
    /// `"block"` records a single-turn override; anything else binds the
    /// whole cluster for the rest of the session.
    pub scope: Option<String>,
    pub start_time: Option<f64>,
    pub end_time: Option<f64>,
}

impl DiarizationEngine {
    /// Persist a finalized live session once the meeting row exists: cluster
    /// centroids and exemplar caches, auto-recognition, enrollment of the
    /// session's embeddings, the user's live bindings and per-turn overrides,
    /// and the expected-speaker allowlist.
    ///
    /// No-op (all-zero summary) when no session is pending, so the frontend
    /// may finalize unconditionally.
    pub async fn persist_session(
        pool: &SqlitePool,
        meeting_id: String,
    ) -> Result<serde_json::Value, String> {

        // Take the pending session data. When none is present (e.g. a non-online
        // recording that still navigates through finalize), no-op gracefully so the
        // frontend may finalize unconditionally and never drop live bindings.
        let Some(session_data) = ONLINE_SESSION_DATA.lock_or_recover().take() else {
            return Ok(serde_json::json!({
                "meeting_id": meeting_id,
                "live_bindings": 0,
                "enrolled": 0,
            }));
        };

        // Persist the expected-speaker allowlist FIRST (empty list = match all),
        // so the stop-time auto-recognition below is restricted to the session's
        // expected speakers instead of falling back to all registry speakers.
        if !session_data.expected_speaker_ids.is_empty() {
            SpeakerRepository::set_expected_speakers(
                pool,
                &meeting_id,
                &session_data.expected_speaker_ids,
            )
            .await
            .map_err(|e| format!("Failed to persist expected speakers: {}", e))?;
        }

        // Persist cluster centroids + exemplar caches and auto-assign recognized speakers.
        // Matching is enhanced-only; the session tag is informational.
        if !session_data.cluster_embeddings.mic.is_empty()
            || !session_data.cluster_embeddings.sys.is_empty()
        {
            super::persist_and_recognize_session(
                pool,
                &meeting_id,
                &session_data.cluster_embeddings.mic,
                &session_data.cluster_embeddings.sys,
                session_data.cluster_embeddings.saw_system_audio,
            )
            .await?;
        }

        // Teams activity first (teams-speaker-turns D2): store it and cut system
        // rows at Teams speaker changes, so the pieces are recognized below
        // from their own audio. Naming from Teams follows recognition.
        let teams_stored = !session_data.teams_activity.is_empty()
            && match SpeakerRepository::write_teams_activity(pool, &meeting_id, &session_data.teams_activity).await {
                Ok(()) => true,
                Err(e) => {
                    crate::audio::meeting_ui::teams::observer::session_log(&format!(
                        "Failed to store Teams activity for {}: {}",
                        meeting_id, e
                    ));
                    false
                }
            };
        if teams_stored {
            if let Some(file) = &session_data.teams_file {
                if let Err(e) = super::persist::teams::write_activity_file(pool, &meeting_id, file).await {
                    crate::audio::meeting_ui::teams::observer::session_log(&format!(
                        "Could not save teams-activity.json for {}; the database keeps the activity: {}",
                        meeting_id, e
                    ));
                }
            }
            if let Err(e) = super::persist::teams::split_rows_at_teams_turns(pool, &meeting_id).await {
                crate::audio::meeting_ui::teams::observer::session_log(&format!(
                    "Teams split failed for {}; rows stay whole: {}",
                    meeting_id, e
                ));
            }
            // Solo Teams speech becomes voiceprints before rows are named from
            // their own audio, so this meeting's rows can match it (teams-solo-voiceprints D4).
            if let Err(e) = super::persist::teams::enroll_teams_solo(pool, &meeting_id, &session_data.sys_embeddings).await {
                crate::audio::meeting_ui::teams::observer::session_log(&format!(
                    "Teams voiceprints not enrolled for {}: {}",
                    meeting_id, e
                ));
            }
        }

        // Then name each row from its own audio, so a cluster that merged
        // several voices cannot rename the rows whose own embeddings identify
        // somebody else (per-row-speaker-recognition). This reads the raw
        // per-chunk buffers the session retained, which cover the whole
        // recording; a later re-match recomputes the same thing from the
        // persisted exemplar cache.
        let rows_named = super::persist::clusters::recognize_transcript_rows(
            pool,
            &meeting_id,
            &session_data.mic_embeddings,
            &session_data.sys_embeddings,
            session_data.cluster_embeddings.saw_system_audio,
        )
        .await?;

        // Teams names (teams-ui-speaker-names D7): name system rows and
        // clusters from the stored activity. Before the user's live bindings
        // and overrides below, so their decisions land last.
        if teams_stored {
            super::persist::teams::attribute_from_teams_logged(pool, &meeting_id, Some(&session_data.sys_embeddings)).await;
        }

        // Enroll session embeddings for user-assigned clusters (best-8 reparenting,
        // per-person cap). This covers live renames and post-stop manual bindings.
        let mut enrolled = 0usize;
        for (cluster_label, speaker_id) in &session_data.live_bindings {
            // Re-binding (demote a previous speaker's prototypes, then enroll the
            // best-K) is shared with the offline commands so both behave the same.
            let channel = if cluster_label.starts_with("MIC_SPEAKER_") {
                Some("mic")
            } else if cluster_label.starts_with("SPEAKER_") {
                if session_data.cluster_embeddings.saw_system_audio {
                    Some("system")
                } else {
                    Some("mic")
                }
            } else {
                None
            };
            match SpeakerRepository::rebind_cluster(
                pool,
                &meeting_id,
                cluster_label,
                channel,
                speaker_id,
            )
            .await
            {
                Ok(n) => enrolled += n,
                Err(e) => warn!(
                    "Failed to enroll session cluster {} → {}: {}",
                    cluster_label, speaker_id, e
                ),
            }
        }

        // Persist live user bindings as matched_by='user' so a cluster renamed
        // mid-recording is NEVER overwritten later by auto-recognition or
        // re-match (design D8: user bindings always win). Only binding rows are
        // written here; enrollment above already reparented the embeddings.
        for (cluster_label, speaker_id) in &session_data.live_bindings {
            if let Err(e) =
                SpeakerRepository::set_user_binding(pool, &meeting_id, cluster_label, speaker_id).await
            {
                warn!(
                    "Failed to persist live user binding {label} → {speaker_id}: {e}",
                    label = cluster_label
                );
            }
            // Also write the user's identity onto the stored transcript rows of the
            // cluster, so each row resolves to the user via the override join even
            // if the meeting_speakers render-time join is unavailable.
            if let Err(e) = SpeakerRepository::apply_cluster_binding_overrides(
                pool,
                &meeting_id,
                cluster_label,
                speaker_id,
            )
            .await
            {
                warn!("Failed to persist cluster binding overrides for {cluster_label}: {e}");
            }
        }

        // Apply live per-turn overrides (single-block relabels recorded during
        // Fast-mode recording) to the meeting's transcripts. Applied after
        // auto-recognition so the user's explicit choice always wins.
        let turn_overrides: Vec<(String, f64, f64, String)> = ONLINE_TURN_OVERRIDES
            .lock()
            .unwrap()
            .drain(..)
            .map(|o| (o.cluster_label, o.start_secs, o.end_secs, o.speaker_id))
            .collect();

        enrolled += enroll_override_ground_truth(
            pool,
            &meeting_id,
            &turn_overrides,
            &session_data.mic_embeddings,
            &session_data.sys_embeddings,
            session_data.cluster_embeddings.saw_system_audio,
        )
        .await;

        if !turn_overrides.is_empty() {
            SpeakerRepository::apply_turn_overrides(pool, &meeting_id, &turn_overrides)
                .await
                .map_err(|e| format!("Failed to apply turn overrides: {}", e))?;
        }

        // Clear the global prototype store (session ended).
        {
            let mut store = ONLINE_DIARIZATION_STORE.lock_or_recover();
            *store = None;
        }

        info!(
            "✅ Online session finalized for {}: {} live bindings, {} enrolled embeddings, {} rows named from their own audio, {} expected speakers",
            meeting_id,
            session_data.live_bindings.len(),
            enrolled,
            rows_named,
            session_data.expected_speaker_ids.len()
        );

        Ok(serde_json::json!({
            "meeting_id": meeting_id,
            "live_bindings": session_data.live_bindings.len(),
            "enrolled": enrolled,
        }))
    }

    /// Read-only snapshot of the running session's per-channel counters, or
    /// an inactive shape when nothing is running.
    pub async fn telemetry_snapshot() -> Result<OnlineDiarizationStatus, String> {
        let stats = current_stats();
        let registry = super::streaming::reconcile::registry();

        let (prototypes, bindings) = {
            let store = ONLINE_DIARIZATION_STORE.lock_or_recover();
            let read = store.as_ref().and_then(|s| s.read().ok());
            match read {
                Some(read) => (
                    Some(read.prototypes.len()),
                    Some(read.bindings().len()),
                ),
                None => (None, None),
            }
        };

        let (active, mode, available, mic, sys) = match stats.as_deref() {
            Some(stats) => (
                stats.mode().is_online(),
                stats.mode(),
                stats.is_available(),
                stats.line(DiarChannel::Microphone, &registry),
                stats.line(DiarChannel::System, &registry),
            ),
            None => {
                let unavailable = |channel| ChannelStatusLine {
                    channel,
                    state: DiarChannelState::Unavailable,
                    chunks: 0,
                    embed_ok: 0,
                    embed_failed: 0,
                    buffered: 0,
                    buffered_secs: 0.0,
                    turns: 0,
                    ordered: true,
                    last_turn: None,
                };
                (
                    false,
                    DiarizationMode::Off,
                    false,
                    unavailable(DiarChannel::Microphone),
                    unavailable(DiarChannel::System),
                )
            }
        };

        let (blocks_sent, blocks_completed, blocks_in_flight) = match stats.as_deref() {
            Some(stats) => (
                stats.blocks_sent_total(),
                stats.blocks_completed_total(),
                stats.blocks_in_flight_now(),
            ),
            None => (0, 0, false),
        };

        Ok(OnlineDiarizationStatus {
            active,
            mode,
            available,
            model_tag: ENHANCED_MODEL_TAG.to_string(),
            embedding_dim: ENHANCED_EMBEDDING_DIM,
            recognition_threshold: TITANET_RECOGNITION_THRESHOLD,
            prototypes,
            bindings,
            pending_blocks: blocks_sent.saturating_sub(blocks_completed),
            blocks_sent,
            blocks_processed: blocks_completed,
            blocks_in_flight,
            mic,
            sys,
        })
    }

    /// Apply a live speaker correction: bind the whole cluster, or record a
    /// single-turn override when `scope == "block"`. Fails loudly when no live
    /// prototype store is active, so a correction is never silently dropped.
    pub async fn assign_live_speaker(
        pool: &SqlitePool,
        req: LiveSpeakerAssignment,
    ) -> Result<crate::database::speaker_commands::AssignedSpeaker, String> {
        let LiveSpeakerAssignment {
            cluster_label,
            speaker_id,
            new_name,
            scope,
            start_time,
            end_time,
        } = req;

        // Find or create the registry speaker.
        let speaker = match (speaker_id.as_ref(), new_name.as_ref()) {
            (Some(id), _) => SpeakerRepository::get_speaker(pool, id)
                .await
                .map_err(|e| format!("Failed to load speaker: {}", e))?
                .ok_or_else(|| format!("Speaker {} not found", id))?,
            (None, Some(name)) => SpeakerRepository::find_or_create_by_name(pool, name)
                .await
                .map_err(|e| format!("Failed to find-or-create speaker: {}", e))?,
            (None, None) => {
                return Err("Either speaker_id or new_name must be provided".to_string());
            }
        };

        let is_block_scope = scope.as_deref() == Some("block") && start_time.is_some();

        if is_block_scope {
            // Single-turn override: record only (no cluster binding). Applied to
            // the matched transcript at stop-time finalize.
            let start = start_time.unwrap_or(0.0);
            let end = end_time.filter(|e| *e > start).unwrap_or(start + 1.0);
            ONLINE_TURN_OVERRIDES.lock_or_recover().push(TurnOverride {
                cluster_label: cluster_label.clone(),
                start_secs: start,
                end_secs: end,
                speaker_id: speaker.id.clone(),
            });
            info!(
                "Live per-turn override: {} [{:.1}s-{:.1}s] -> {}",
                cluster_label, start, end, speaker.name
            );
        } else {
            // Cluster-wide binding: update the in-memory prototype store so
            // subsequent chunks of this cluster match. Fail loudly when no live
            // prototype store is active so a correction cannot silently disappear
            // and later revert to a predicted label at stop.
            let store_guard = ONLINE_DIARIZATION_STORE.lock_or_recover();
            let store_arc = store_guard.as_ref().ok_or_else(|| {
                "No live diarization session active; cannot assign a live speaker".to_string()
            })?;
            store_arc
                .write()
                .map_err(|_| "Live prototype store is locked".to_string())?
                .bind(&cluster_label, &speaker.id, &speaker.name);
            drop(store_guard);
            // The turns already published carry the label this cluster had
            // when they were emitted, so rows the user can already see would
            // otherwise keep the old name until this speaker talks again
            // (05b 3.4). Display-only; persistence still runs at stop.
            super::streaming::reconcile::rebind_cluster(&cluster_label, &speaker.name);
        }

        // The actual DB persistence (meeting_speakers + enrollment / transcript
        // overrides) happens at stop-time via finalize_online_session.

        Ok(crate::database::speaker_commands::AssignedSpeaker {
            meeting_id: String::new(), // No meeting_id yet during live recording
            cluster_label,
            speaker_id: speaker.id,
            name: speaker.name,
        })
    }
}

/// Ground-truth enrollment for the single-block overrides of a stopped session:
/// the chunk embeddings overlapping each relabeled window become prototypes of
/// the chosen speaker. A user pick is ground truth - it should strengthen the
/// person's identity. Sub-rows are much shorter than a chunk, so many overrides
/// share a chunk; each person/channel/window is enrolled once, and the
/// repository skips a chunk the person already holds, so a chunk is never
/// stored twice however many overrides cover it.
async fn enroll_override_ground_truth(
    pool: &SqlitePool,
    meeting_id: &str,
    turn_overrides: &[(String, f64, f64, String)],
    mic_embeddings: &[(f32, f32, Vec<f32>)],
    sys_embeddings: &[(f32, f32, Vec<f32>)],
    saw_system_audio: bool,
) -> usize {
    let mut enrolled = 0;
    let mut seen: std::collections::HashSet<(&str, &str, u64, u64)> = std::collections::HashSet::new();
    for (cluster_label, start, end, speaker_id) in turn_overrides {
        let channel = if cluster_label.starts_with("MIC_SPEAKER_") {
            "mic"
        } else if cluster_label.starts_with("SPEAKER_") {
            if saw_system_audio {
                "system"
            } else {
                "mic"
            }
        } else {
            continue;
        };
        // A repeated edit or confirm of the same window adds nothing.
        if !seen.insert((speaker_id.as_str(), channel, start.to_bits(), end.to_bits())) {
            continue;
        }
        let buffer = if channel == "mic" { mic_embeddings } else { sys_embeddings };
        match SpeakerRepository::enroll_embeddings_from_buffer(
            pool,
            speaker_id,
            channel,
            buffer,
            (*start as f32, *end as f32),
            meeting_id,
            cluster_label,
        )
        .await
        {
            Ok(n) => {
                if n > 0 {
                    enrolled += n;
                    info!(
                        "Ground-truth enrollment: {} embeddings for {} from override {} [{:.1}s-{:.1}s]",
                        n, speaker_id, cluster_label, start, end
                    );
                }
            }
            Err(e) => warn!(
                "Failed to enroll ground-truth embeddings for {} from {}: {}",
                speaker_id, cluster_label, e
            ),
        }
    }
    enrolled
}

/// One offline batch run over a saved meeting.
pub struct BatchRequest {
    pub meeting_id: String,
    /// The user's speaker maximum; `None` means the configured ceiling.
    pub max_speakers: Option<i32>,
}

impl DiarizationEngine {
    /// Run the offline pass over a saved meeting's audio (05 task 5.8): the
    /// one symbol a caller outside this tree needs for batch diarization.
    pub async fn start_batch<R: Runtime>(
        app: AppHandle<R>,
        req: BatchRequest,
        state: tauri::State<'_, crate::state::AppState>,
    ) -> Result<super::DiarizationResult, String> {
        super::batch::orchestrator::run_offline_diarization(
            app,
            req.meeting_id,
            req.max_speakers,
            state,
        )
        .await
    }

    /// Ask a running batch pass to stop at its next cancellation point.
    pub fn cancel_batch() {
        super::commands::cancel_diarization();
    }

    /// Whether a batch pass is running (only one runs at a time).
    pub fn is_batch_running() -> bool {
        super::commands::is_diarization_in_progress()
    }

    /// Override the stored clustering parameters for subsequent runs. A live
    /// session keeps the values it resolved at its start (D4).
    pub fn set_clustering_settings(
        cluster_threshold: Option<f32>,
        cluster_ceiling: Option<usize>,
        gap_merge_secs: Option<f32>,
        clusterer: Option<super::ClustererKindSetting>,
        final_recluster: Option<bool>,
        final_relabel_all: Option<bool>,
    ) {
        super::config::set_clustering_overrides(
            cluster_threshold,
            cluster_ceiling,
            gap_merge_secs,
            clusterer,
            final_recluster,
            final_relabel_all,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn setup_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("connect in-memory sqlite");
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .expect("run migrations");
        pool
    }

    /// teams-ui-speaker-names 5.1: persisting a session stores its Teams
    /// activity and names system rows from it, while a cluster the user bound
    /// live keeps the user's name. One test, because both halves go through
    /// the process-wide session slot.
    #[tokio::test]
    async fn persist_session_applies_teams_below_live_user_bindings() {
        use crate::database::repositories::speaker::{TeamsActivityKind, TeamsActivityRow};
        let lag = super::super::config::TEAMS_DISPLAY_LAG_S;
        let pool = setup_pool().await;
        for (m, cluster) in [("m-teams", "SPEAKER_30"), ("m-user", "SPEAKER_30")] {
            sqlx::query("INSERT INTO meetings (id, title, created_at, updated_at) VALUES (?, 'M', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')")
                .bind(m)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO transcripts (id, meeting_id, transcript, timestamp, speaker, audio_start_time, audio_end_time, source_device)
                 VALUES (?, ?, 'text', '2026-01-01T00:00:00Z', ?, 0.0, 10.0, 'System')",
            )
            .bind(format!("{m}-r1"))
            .bind(m)
            .bind(cluster)
            .execute(&pool)
            .await
            .unwrap();
        }
        let greg = SpeakerRepository::find_or_create_by_name(&pool, "Greg").await.unwrap();
        let session = |live_bindings: std::collections::HashMap<String, String>| OnlineSessionData {
            cluster_embeddings: OnlineClusterEmbeddings { saw_system_audio: true, ..Default::default() },
            live_bindings,
            expected_speaker_ids: Vec::new(),
            mic_embeddings: Vec::new(),
            sys_embeddings: Vec::new(),
            teams_activity: vec![TeamsActivityRow {
                participant: "Ivan".into(),
                kind: TeamsActivityKind::Speaking,
                start_s: lag,
                end_s: 10.0 + lag,
            }],
            teams_file: None,
        };
        let shown = |id: String| {
            let pool = pool.clone();
            async move {
                let t: crate::database::models::Transcript = sqlx::query_as(&format!(
                    "{} WHERE t.id = ?",
                    crate::database::repositories::meeting::TRANSCRIPT_DISPLAY_SELECT
                ))
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
                (t.speaker_label, t.speaker_matched_by)
            }
        };

        *ONLINE_SESSION_DATA.lock_or_recover() = Some(session(Default::default()));
        DiarizationEngine::persist_session(&pool, "m-teams".into()).await.unwrap();
        assert_eq!(shown("m-teams-r1".into()).await, (Some("Ivan".into()), Some("teams".into())));
        assert_eq!(SpeakerRepository::load_teams_activity(&pool, "m-teams").await.unwrap().len(), 1, "activity is stored");

        *ONLINE_SESSION_DATA.lock_or_recover() =
            Some(session([("SPEAKER_30".to_string(), greg.id.clone())].into_iter().collect()));
        DiarizationEngine::persist_session(&pool, "m-user".into()).await.unwrap();
        assert_eq!(shown("m-user-r1".into()).await, (Some("Greg".into()), Some("user".into())));

        // teams-speaker-turns 2.3: a worded row across a Teams speaker change
        // is cut at persist and each piece gets its own Teams name.
        sqlx::query("INSERT INTO meetings (id, title, created_at, updated_at) VALUES ('m-split', 'M', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')")
            .execute(&pool)
            .await
            .unwrap();
        let words: Vec<serde_json::Value> =
            (0..12).map(|i| serde_json::json!({"text": format!(" w{i}"), "start": i as f64, "end": i as f64 + 0.9})).collect();
        sqlx::query(
            "INSERT INTO transcripts (id, meeting_id, transcript, timestamp, speaker, audio_start_time, audio_end_time, source_device, tokens)
             VALUES ('m-split-r1', 'm-split', 'text', '2026-01-01T00:00:00Z', 'SPEAKER_00', 0.0, 11.9, 'System', ?)",
        )
        .bind(serde_json::to_string(&words).unwrap())
        .execute(&pool)
        .await
        .unwrap();
        let speak = |p: &str, a: f64, b: f64| TeamsActivityRow { participant: p.into(), kind: TeamsActivityKind::Speaking, start_s: a + lag, end_s: b + lag };
        let mut split_session = session(Default::default());
        split_session.teams_activity = vec![speak("Ivan", 0.0, 6.0), speak("Marina", 6.0, 12.0)];
        *ONLINE_SESSION_DATA.lock_or_recover() = Some(split_session);
        DiarizationEngine::persist_session(&pool, "m-split".into()).await.unwrap();
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM transcripts WHERE meeting_id = 'm-split' ORDER BY audio_start_time").fetch_all(&pool).await.unwrap();
        // teams-speaker-turns 6.2: the observed activity is saved to the
        // meeting folder, and it derives the same intervals as the database.
        let dir = std::env::temp_dir().join(format!("teams-persist-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        sqlx::query("INSERT INTO meetings (id, title, created_at, updated_at, folder_path) VALUES ('m-file', 'M', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', ?)")
            .bind(dir.to_string_lossy().to_string())
            .execute(&pool)
            .await
            .unwrap();
        let mut observed = crate::audio::meeting_ui::teams::activity::TeamsActivity::new();
        for i in 0..40 {
            let t = i as f64 * 0.5;
            observed.push(t, vec![("Ivan".into(), true, t < 8.0), ("Marina".into(), t >= 6.0, t >= 10.0)]);
        }
        let mut file_session = session(Default::default());
        file_session.teams_activity = observed.rows();
        file_session.teams_file = Some(crate::audio::meeting_ui::teams::activity_file::ActivityFile::from_activity(&observed, 0.5));
        *ONLINE_SESSION_DATA.lock_or_recover() = Some(file_session);
        DiarizationEngine::persist_session(&pool, "m-file".into()).await.unwrap();
        let on_disk = crate::audio::meeting_ui::teams::activity_file::read(&dir).unwrap().expect("teams-activity.json written");
        assert_eq!(on_disk.source, "observer");
        let key = |mut v: Vec<TeamsActivityRow>| {
            v.sort_by(|a, b| a.participant.cmp(&b.participant).then(a.start_s.total_cmp(&b.start_s)));
            v.into_iter().map(|r| (r.participant, format!("{:?}", r.kind), r.start_s, r.end_s)).collect::<Vec<_>>()
        };
        assert_eq!(key(on_disk.rows()), key(SpeakerRepository::load_teams_activity(&pool, "m-file").await.unwrap()));
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(ids.len(), 2, "the row was cut in two");
        assert_eq!(shown(ids[0].clone()).await, (Some("Ivan".into()), Some("teams".into())));
        assert_eq!(shown(ids[1].clone()).await, (Some("Marina".into()), Some("teams".into())));

        // teams-solo-voiceprints 2.3: Ivan speaks alone over 0-20 s, then the
        // call window is gone. His solo audio is enrolled before rows are
        // named by voice, so his later row in another cluster is named Ivan.
        let voice = |x: f32| -> Vec<f32> { (0..192).map(|i| if i == 0 { 1.0 } else if i == 1 { x } else { 0.0 }).collect() };
        let voiced = |m: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query("INSERT INTO meetings (id, title, created_at, updated_at) VALUES (?, 'M', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')")
                    .bind(m)
                    .execute(&pool)
                    .await
                    .unwrap();
                for (id, cluster, a, b) in [("solo", "SPEAKER_00", 0.0, 20.0), ("gone", "SPEAKER_01", 40.0, 50.0)] {
                    sqlx::query(
                        "INSERT INTO transcripts (id, meeting_id, transcript, timestamp, speaker, audio_start_time, audio_end_time, source_device)
                         VALUES (?, ?, 'text', '2026-01-01T00:00:00Z', ?, ?, ?, 'System')",
                    )
                    .bind(format!("{m}-{id}"))
                    .bind(m)
                    .bind(cluster)
                    .bind(a)
                    .bind(b)
                    .execute(&pool)
                    .await
                    .unwrap();
                }
            }
        };
        let voiced_session = |live_bindings: std::collections::HashMap<String, String>| {
            let mut s = session(live_bindings);
            s.teams_activity = vec![speak("Ivan", 0.0, 20.0)];
            s.sys_embeddings = vec![(2.0, 5.0, voice(0.0)), (8.0, 11.0, voice(0.05)), (12.0, 15.0, voice(0.1)), (41.0, 44.0, voice(0.02))];
            s
        };
        voiced("m-voice").await;
        *ONLINE_SESSION_DATA.lock_or_recover() = Some(voiced_session(Default::default()));
        DiarizationEngine::persist_session(&pool, "m-voice".into()).await.unwrap();
        assert_eq!(shown("m-voice-gone".into()).await, (Some("Ivan".into()), Some("auto".into())));
        let ivan_teams: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM speaker_embeddings se JOIN speakers s ON s.id = se.speaker_id
             WHERE s.name = 'Ivan' AND se.from_teams = 1 AND se.meeting_id = 'm-voice'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(ivan_teams, 3, "the three solo chunks, not the one at 41 s");

        // A live rename of the solo cluster wins: Ivan keeps no voiceprint from it.
        voiced("m-rename").await;
        *ONLINE_SESSION_DATA.lock_or_recover() =
            Some(voiced_session([("SPEAKER_00".to_string(), greg.id.clone())].into_iter().collect()));
        DiarizationEngine::persist_session(&pool, "m-rename".into()).await.unwrap();
        let ivan_from_renamed: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM speaker_embeddings se JOIN speakers s ON s.id = se.speaker_id
             WHERE s.name = 'Ivan' AND se.meeting_id = 'm-rename' AND se.cluster_label = 'SPEAKER_00'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(ivan_from_renamed, 0);
    }

    /// A live correction must never be silently dropped: with no session
    /// running there is no prototype store to bind into, so the command has to
    /// fail rather than report success and let the label revert at stop.
    #[tokio::test]
    async fn assign_live_speaker_without_a_session_is_an_error() {
        let pool = setup_pool().await;
        {
            // No live session: the store slot is empty.
            let mut store = ONLINE_DIARIZATION_STORE.lock_or_recover();
            *store = None;
        }

        let result = DiarizationEngine::assign_live_speaker(
            &pool,
            LiveSpeakerAssignment {
                cluster_label: "SPEAKER_00".to_string(),
                speaker_id: None,
                new_name: Some("Someone".to_string()),
                scope: None,
                start_time: None,
                end_time: None,
            },
        )
        .await;

        let err = match result {
            Err(err) => err,
            Ok(_) => panic!("a cluster binding with no live session must fail"),
        };
        assert!(
            err.contains("No live diarization session active"),
            "error must name the missing session, got: {err}"
        );
    }

    /// Three sub-row overrides (one repeated) inside one ~20 s chunk must
    /// enroll that chunk once (fix-live-subrow-assignment-scope).
    #[tokio::test]
    async fn overrides_sharing_a_chunk_enroll_it_once() {
        let pool = setup_pool().await;
        sqlx::query("INSERT INTO meetings (id, title, created_at, updated_at) VALUES ('m-ov', 'M', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')")
            .execute(&pool)
            .await
            .unwrap();
        let bob = SpeakerRepository::find_or_create_by_name(&pool, "Bob").await.unwrap();
        let sys = vec![(1473.4f32, 1493.2f32, vec![1.0f32, 0.0, 0.0, 0.0])];
        let overrides = vec![
            ("SPEAKER_03".to_string(), 1475.0, 1476.0, bob.id.clone()),
            ("SPEAKER_26".to_string(), 1480.0, 1481.5, bob.id.clone()),
            ("SPEAKER_26".to_string(), 1480.0, 1481.5, bob.id.clone()),
            ("SPEAKER_25".to_string(), 1490.0, 1491.0, bob.id.clone()),
        ];

        let enrolled = enroll_override_ground_truth(&pool, "m-ov", &overrides, &[], &sys, true).await;

        assert_eq!(enrolled, 1);
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM speaker_embeddings WHERE speaker_id = ?")
            .bind(&bob.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rows, 1, "one prototype for the shared chunk");
    }
}
