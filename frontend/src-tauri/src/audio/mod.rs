// src/audio/mod.rs
pub mod audio_processing;
pub mod decoder;
pub mod encode;
pub mod ffmpeg;
pub mod vad;

// Modularized device management
pub mod capture;
pub mod devices;
pub mod permissions;

// NEW: Device detection and diagnostics for adaptive buffering
pub mod device_detection;
pub mod diagnostics;
pub mod ffmpeg_mixer; // NEW: FFmpeg-style adaptive audio mixer

// New simplified audio system
pub mod async_logger;
pub mod batch_processor;
pub mod buffer_pool;
pub mod device_monitor; // NEW: Device disconnect/reconnect monitoring
pub mod hardware_detector;
pub mod incremental_saver; // NEW: Incremental audio saving with checkpoints
pub mod level_monitor;
pub mod pipeline;
pub mod playback_monitor;
pub mod post_processor;
pub mod recording;
pub mod recording_commands;
pub mod recording_manager;
pub mod recording_preferences;
pub mod recording_saver;
pub mod recording_state;
pub mod simple_level_monitor;
pub mod stream;
pub mod sync_ext;
pub mod system_audio_commands;
pub mod system_detector; // NEW: Playback device detection for BT warnings

// Transcription module (provider abstraction, engine management, worker pool)
pub mod transcription;

// Shared utilities for import and retranscription
pub(crate) mod common;

// Shared audio file discovery and playback preparation
pub mod audio_file;

// Shared constants
pub mod constants;

// Retranscription module (re-process stored audio with different settings)
pub mod retranscription;

// Import module (import external audio files as new meetings)
pub mod import;

// Model-aware embedder abstraction (diarization-accuracy-upgrade)
pub mod embedder;

// Token-level speaker assignment helpers
pub mod token_assignment;

// Segmentation-3.0 offline loader (enhanced set)
pub mod segmentation;

// Diarization module (speaker identification on recorded meetings)
pub mod diarization;

// Online diarization module (speaker identification during recording via polyvoice)
// Moved into the diarization tree by 05-unified-diarization-engine; the alias
// keeps every existing `audio::online_diarization::*` path resolving.
pub use diarization::streaming as online_diarization;

// Speaker recognition core (cosine matching against enrolled voiceprints).
// Moved into the diarization tree by 05-unified-diarization-engine; this alias
// keeps every existing `audio::speaker_recognition::*` path resolving, so the
// move stays behavior-preserving.
pub use diarization::identity::matching as speaker_recognition;

// Post-ASR CTC word-level forced alignment (word-level-diarization-alignment)
pub mod word_alignment;

// Live token-level speaker attribution + display splitting
// (live-word-level-diarization). Moved into the diarization tree by
// 05-unified-diarization-engine; the alias keeps existing
// `audio::live_diarization_reconcile::*` paths resolving.
pub use diarization::streaming::reconcile as live_diarization_reconcile;

// Self-contained voiceprint audio clips (voiceprint-audio-clips-and-verification)
pub mod voiceprint_clips;

// Speaker names read from meeting apps' own UI (teams-ui-speaker-names)
pub mod meeting_ui;

// Live recording telemetry: gated buffer fills + model activity
// (online-diarization-telemetry)
pub mod telemetry;

pub use devices::{
    default_input_device, default_output_device, get_device_and_config, list_audio_devices,
    parse_audio_device, trigger_audio_permission, AudioDevice, AudioTranscriptionEngine,
    DeviceControl, DeviceType, LAST_AUDIO_CAPTURE,
};

// Export system audio capture functionality
pub use capture::{
    check_system_audio_permissions, list_system_audio_devices, start_system_audio_capture,
    SystemAudioCapture, SystemAudioStream,
};

// Export system audio detection functionality
pub use system_detector::{
    new_system_audio_callback, SystemAudioCallback, SystemAudioDetector, SystemAudioEvent,
};

// Export system audio commands
pub use system_audio_commands::{
    check_system_audio_permissions_command, get_system_audio_monitoring_status,
    init_system_audio_state, list_system_audio_devices_command, start_system_audio_capture_command,
    start_system_audio_monitoring, stop_system_audio_monitoring,
};

// Export new simplified components
pub use buffer_pool::{AudioBufferPool, PooledBuffer};
pub use device_monitor::{AudioDeviceMonitor, DeviceEvent, DeviceMonitorType};
pub use encode::{encode_single_audio, AudioInput};
pub use hardware_detector::{AdaptiveWhisperConfig, GpuType, HardwareProfile, PerformanceTier};
pub use level_monitor::{AudioLevelData, AudioLevelMonitor, AudioLevelUpdate};
pub use pipeline::AudioPipelineManager;
pub use post_processor::{PostProcessRequest, PostProcessResponse, PostProcessor};
pub use recording_commands::{
    get_transcription_status, is_recording, start_recording, start_recording_with_devices,
    stop_recording, RecordingArgs, TranscriptUpdate, TranscriptionStatus,
};
pub use recording_manager::RecordingManager;
pub use recording_preferences::{get_default_recordings_folder, RecordingPreferences};
pub use recording_saver::RecordingSaver;
pub use recording_state::{
    AudioChunk, AudioError, DeviceType as RecordingDeviceType, ProcessedAudioChunk, RecordingState,
};
pub use stream::AudioStreamManager;

// Export device detection and diagnostics
pub use device_detection::{calculate_buffer_timeout, InputDeviceKind};
pub use diagnostics::{
    log_buffer_health, log_detection_summary, log_device_capabilities, log_mixer_status,
    log_performance_summary,
};

// Export FFmpeg mixer
pub use ffmpeg_mixer::{BufferStats, FFmpegAudioMixer};

pub use vad::extract_speech_16k;

// Export decoder for retranscription
pub use decoder::{decode_audio_file, DecodedAudio};

// Export audio constants
pub use constants::AUDIO_EXTENSIONS;

// Export shared audio file helpers
pub use audio_file::{find_audio_file, prepare_audio_for_playback};

// Export diarization
pub use diarization::{
    cancel_diarization, check_diarization_models, get_diarization_status,
    is_diarization_in_progress, rematch_meeting_speakers, set_clustering_overrides,
    start_diarization, update_speaker_label_command, DiarizationModelStatus, DiarizationProgress,
    DiarizationResult,
};

// Export online diarization
pub use online_diarization::{
    is_online_diarization_active, DiarizationMode, OnlineDiarizationProcessor, SpeakerAssignment,
};
