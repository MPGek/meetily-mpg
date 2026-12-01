use super::encode::{
    hide_console_window, merge_timeout, probe_audio_duration, remux_streams,
    run_ffmpeg_with_timeout, sanitize_non_finite, AAC_OUTPUT_ARGS, AAC_STREAM_ARGS,
    ENCODE_TIMEOUT, MERGE_TIMEOUT, STREAM_WRITE_TIMEOUT,
};
use super::recording_state::AudioChunk;
use super::sync_ext::LockRecover;
use anyhow::{anyhow, Result};
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

use super::ffmpeg::find_ffmpeg_path;

/// Chunks the encoder may fall behind by before `add_chunk` waits.
const STREAM_CHANNEL_CAPACITY: usize = 16;
/// Failures in a row (spawn or write, with no successful write between) after
/// which the session stops restarting the encoder.
const MAX_FAILURES_IN_ROW: u32 = 3;

/// Starts the encoder process that writes one stream file.
type SpawnEncoder = fn(&Path, u32) -> std::io::Result<Child>;

/// Saves a recording while it is recorded. One ffmpeg process encodes the
/// mixed stereo audio into a fragmented MP4 in `.checkpoints/`
/// (`stream_NNN.mp4`), which stays readable up to its last fragment if the
/// app dies. Finalize only closes the encoder and remuxes into `audio.mp4`.
pub struct IncrementalAudioSaver {
    sender: Option<mpsc::Sender<Vec<f32>>>,
    writer: Option<std::thread::JoinHandle<()>>,
    state: Arc<StreamState>,
    /// Frames per channel handed to the encoder writer.
    frames_sent: u64,
    checkpoints_dir: PathBuf,
    meeting_folder: PathBuf,
    sample_rate: u32,
}

/// State shared by the saver, its writer thread and the watchdog.
struct StreamState {
    /// The running encoder, shared so the watchdog can kill a hung one.
    encoder: Mutex<Option<Child>>,
    /// Stream files started, one per encoder process.
    streams_started: AtomicU32,
    /// Encoder exits, hangs and spawn failures this session.
    encoder_failures: AtomicU32,
    /// Frames per channel that never reached a working encoder.
    dropped_frames: AtomicU64,
    /// When the write in progress started (ms since `epoch`, plus 1), or 0.
    write_started_ms: AtomicU64,
    epoch: Instant,
    /// Set when the writer thread ends, which stops the watchdog.
    writer_done: AtomicBool,
}

impl StreamState {
    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64 + 1
    }
}

impl IncrementalAudioSaver {
    /// Create a saver for `meeting_folder`, whose `.checkpoints/` must exist.
    /// The encoder starts with the first chunk.
    pub fn new(meeting_folder: PathBuf, sample_rate: u32) -> Result<Self> {
        Self::with_encoder(meeting_folder, sample_rate, spawn_encoder)
    }

    fn with_encoder(meeting_folder: PathBuf, sample_rate: u32, spawn: SpawnEncoder) -> Result<Self> {
        let checkpoints_dir = meeting_folder.join(".checkpoints");

        // Verify checkpoints directory exists
        if !checkpoints_dir.exists() {
            return Err(anyhow!(
                "Checkpoints directory does not exist: {}",
                checkpoints_dir.display()
            ));
        }

        let state = Arc::new(StreamState {
            encoder: Mutex::new(None),
            streams_started: AtomicU32::new(0),
            encoder_failures: AtomicU32::new(0),
            dropped_frames: AtomicU64::new(0),
            write_started_ms: AtomicU64::new(0),
            epoch: Instant::now(),
            writer_done: AtomicBool::new(false),
        });
        let (sender, receiver) = mpsc::channel(STREAM_CHANNEL_CAPACITY);

        let writer = {
            let state = state.clone();
            let dir = checkpoints_dir.clone();
            std::thread::Builder::new()
                .name("recording-encoder".into())
                .spawn(move || write_stream(receiver, &state, &dir, sample_rate, spawn))?
        };
        {
            let state = state.clone();
            std::thread::Builder::new()
                .name("recording-encoder-watchdog".into())
                .spawn(move || watch_stream(&state))?;
        }

        Ok(Self {
            sender: Some(sender),
            writer: Some(writer),
            state,
            frames_sent: 0,
            checkpoints_dir,
            meeting_folder,
            sample_rate,
        })
    }

    /// Hand a chunk of interleaved stereo audio to the encoder. Waits while
    /// the encoder is behind, so backpressure reaches the saver channel.
    pub async fn add_chunk(&mut self, chunk: AudioChunk) -> Result<()> {
        let frames = chunk.data.len() as u64 / 2;
        let sender = self
            .sender
            .as_ref()
            .ok_or_else(|| anyhow!("Recording audio was already finalized"))?;
        sender
            .send(chunk.data)
            .await
            .map_err(|_| anyhow!("Recording encoder writer has stopped"))?;
        self.frames_sent += frames;
        Ok(())
    }

    /// Finalize the recording: close the encoder, remux its stream file(s)
    /// into `audio.mp4`, and remove `.checkpoints/`. On failure the stream
    /// files are kept so the audio can still be recovered.
    pub async fn finalize(&mut self) -> Result<PathBuf> {
        info!("Finalizing streamed recording...");
        self.close_encoder().await?;

        if self.frames_sent == 0 {
            return Err(anyhow!("No audio was recorded - recording may have failed"));
        }
        let dropped = self.state.dropped_frames.load(Ordering::Relaxed);
        if dropped > 0 {
            warn!(
                "{:.1}s of audio never reached a working encoder",
                dropped as f64 / self.sample_rate as f64
            );
        }

        let streams = list_checkpoints(&self.checkpoints_dir)?;
        if streams.is_empty() {
            return Err(anyhow!("No audio stream files were written"));
        }

        let final_audio_path = self.meeting_folder.join("audio.mp4");
        let (dir, output) = (self.checkpoints_dir.clone(), final_audio_path.clone());
        let stream_count = streams.len();
        tokio::task::spawn_blocking(move || remux_stream_files(&dir, &streams, &output))
            .await
            .map_err(|e| anyhow!("Remux task panicked: {:?}", e))??;

        info!("Cleaning up {} stream file(s)", stream_count);
        if let Err(e) = std::fs::remove_dir_all(&self.checkpoints_dir) {
            warn!("Failed to clean up checkpoints directory: {}", e);
            // Non-fatal - user can manually delete
        }

        info!("Finalized recording: {}", final_audio_path.display());

        Ok(final_audio_path)
    }

    /// Close the encoder's input and wait until it has written its last
    /// fragment and exited (bounded by `ENCODE_TIMEOUT`).
    async fn close_encoder(&mut self) -> Result<()> {
        drop(self.sender.take());
        if let Some(writer) = self.writer.take() {
            tokio::task::spawn_blocking(move || writer.join())
                .await
                .map_err(|e| anyhow!("Encoder shutdown task panicked: {:?}", e))?
                .map_err(|_| anyhow!("Recording encoder writer panicked"))?;
        }
        Ok(())
    }

    /// Get the meeting folder path
    pub fn get_meeting_folder(&self) -> &PathBuf {
        &self.meeting_folder
    }

    /// Seconds of audio handed to the encoder.
    pub fn audio_secs(&self) -> f64 {
        self.frames_sent as f64 / self.sample_rate as f64
    }

    /// Upper bound on `finalize`: the encoder's exit plus the remux, which
    /// copies the stream and so does not grow with encoder speed.
    pub fn finalize_budget(&self) -> std::time::Duration {
        ENCODE_TIMEOUT + MERGE_TIMEOUT
    }

    /// Number of encoder failures (exits, hangs, failed starts) this session.
    /// Kept under its checkpoint-era name for the stop flow and the frontend.
    pub fn get_failed_checkpoints(&self) -> u32 {
        self.state.encoder_failures.load(Ordering::Relaxed)
    }

    /// Statistics for the consuming (stop) flow.
    /// Returns (stream_files_started, sample_rate, encoder_failures).
    pub fn get_stats(&self) -> (u32, u32, u32) {
        (
            self.state.streams_started.load(Ordering::Relaxed),
            self.sample_rate,
            self.get_failed_checkpoints(),
        )
    }

    /// Kill the running encoder as a crash or failure would.
    #[cfg(test)]
    fn kill_encoder(&self) -> bool {
        self.state
            .encoder
            .lock_or_recover()
            .as_mut()
            .is_some_and(|child| child.kill().is_ok())
    }
}

/// Start ffmpeg encoding f32le stereo from stdin into a fragmented MP4.
fn spawn_encoder(output: &Path, sample_rate: u32) -> std::io::Result<Child> {
    let ffmpeg_path = find_ffmpeg_path().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "FFmpeg not found. Please install FFmpeg to save recordings.",
        )
    })?;
    let mut command = Command::new(ffmpeg_path);
    command
        .args(["-f", "f32le", "-ar", &sample_rate.to_string(), "-ac", "2"])
        .args(["-i", "pipe:0"])
        .args(AAC_STREAM_ARGS)
        .arg("-y")
        .arg(output)
        .stdin(Stdio::piped())
        // Not piped: an unread pipe would fill up over hours and stall ffmpeg.
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hide_console_window(&mut command);
    command.spawn()
}

/// Sets `writer_done` when the writer thread ends, even by panic.
struct WriterDone<'a>(&'a AtomicBool);

impl Drop for WriterDone<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Writer thread: feed every chunk to the encoder, starting the next stream
/// file after an encoder failure. Ends when the saver closes the channel.
fn write_stream(
    mut receiver: mpsc::Receiver<Vec<f32>>,
    state: &StreamState,
    dir: &Path,
    sample_rate: u32,
    spawn: SpawnEncoder,
) {
    let _done = WriterDone(&state.writer_done);
    let mut stdin: Option<ChildStdin> = None;
    let mut failures_in_row = 0;

    while let Some(mut samples) = receiver.blocking_recv() {
        let frames = samples.len() as u64 / 2;
        if stdin.is_none() {
            if failures_in_row >= MAX_FAILURES_IN_ROW {
                state.dropped_frames.fetch_add(frames, Ordering::Relaxed);
                continue;
            }
            let index = state.streams_started.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!("stream_{:03}.mp4", index));
            match spawn(&path, sample_rate) {
                Ok(mut child) => {
                    info!("Recording encoder started: {}", path.display());
                    stdin = child.stdin.take();
                    *state.encoder.lock_or_recover() = Some(child);
                }
                Err(e) => {
                    error!("Failed to start the recording encoder: {}", e);
                    record_failure(state, &mut failures_in_row, frames);
                    continue;
                }
            }
        }

        sanitize_non_finite(&mut samples);
        state
            .write_started_ms
            .store(state.now_ms(), Ordering::SeqCst);
        let written = match stdin.as_mut() {
            Some(pipe) => pipe.write_all(bytemuck::cast_slice(&samples)),
            None => Err(std::io::Error::other("encoder has no stdin")),
        };
        state.write_started_ms.store(0, Ordering::SeqCst);

        match written {
            Ok(()) => failures_in_row = 0,
            Err(e) => {
                error!(
                    "Recording encoder stopped accepting audio ({}); continuing in a new stream file",
                    e
                );
                stdin = None;
                stop_encoder(state, Duration::ZERO);
                record_failure(state, &mut failures_in_row, frames);
            }
        }
    }

    // EOF lets ffmpeg write its last fragment and exit.
    drop(stdin);
    stop_encoder(state, ENCODE_TIMEOUT);
}

fn record_failure(state: &StreamState, failures_in_row: &mut u32, dropped_frames: u64) {
    state.encoder_failures.fetch_add(1, Ordering::Relaxed);
    state
        .dropped_frames
        .fetch_add(dropped_frames, Ordering::Relaxed);
    *failures_in_row += 1;
    if *failures_in_row == MAX_FAILURES_IN_ROW {
        error!(
            "Recording encoder failed {} times in a row; no more audio will be saved this session",
            MAX_FAILURES_IN_ROW
        );
    }
}

/// Wait up to `grace` for the running encoder to exit, then kill it.
fn stop_encoder(state: &StreamState, grace: Duration) {
    let Some(mut child) = state.encoder.lock_or_recover().take() else {
        return;
    };
    let deadline = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    warn!("Recording encoder exited with {}", status);
                }
                return;
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                warn!("Recording encoder did not exit in time; killing it");
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
    }
}

/// Watchdog thread: kill the encoder when one write has been blocked longer
/// than `STREAM_WRITE_TIMEOUT`, so the writer's failure path restarts it.
fn watch_stream(state: &StreamState) {
    let timeout_ms = STREAM_WRITE_TIMEOUT.as_millis() as u64;
    while !state.writer_done.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(250));
        let started = state.write_started_ms.load(Ordering::SeqCst);
        if started != 0 && state.now_ms().saturating_sub(started) > timeout_ms {
            if let Some(child) = state.encoder.lock_or_recover().as_mut() {
                error!(
                    "Recording encoder accepted no audio for {}s; killing it",
                    STREAM_WRITE_TIMEOUT.as_secs()
                );
                let _ = child.kill();
            }
        }
    }
}

/// Remux `streams` (in order) into `output` through an ffmpeg concat list
/// written next to them.
fn remux_stream_files(dir: &Path, streams: &[PathBuf], output: &Path) -> Result<()> {
    let list_file = dir.join("stream_list.txt");
    let mut list = String::new();
    for path in streams {
        // concat list quoting: a ' inside the quoted path is written as '\''
        let abs = path.canonicalize()?.display().to_string();
        list.push_str(&format!("file '{}'\n", abs.replace('\'', "'\\''")));
    }
    std::fs::write(&list_file, list)?;
    remux_streams(&list_file, output)
}

fn is_stream_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("stream_"))
}

/// Audio recovery status for transcript recovery feature
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioRecoveryStatus {
    pub status: String, // "success" | "partial" | "failed" | "none"
    pub chunk_count: u32,
    pub estimated_duration_seconds: f64,
    pub audio_file_path: Option<String>,
    pub message: String,
}

/// Recover audio from checkpoint files
/// This is called by the transcript recovery system to merge audio chunks after a crash
#[tauri::command]
pub async fn recover_audio_from_checkpoints(
    meeting_folder: String,
    _sample_rate: u32,
) -> Result<AudioRecoveryStatus, String> {
    info!("Starting audio recovery for folder: {}", meeting_folder);

    let folder_path = PathBuf::from(&meeting_folder);
    let checkpoints_dir = folder_path.join(".checkpoints");

    // Check if checkpoints directory exists
    if !checkpoints_dir.exists() {
        info!(
            "No checkpoints directory found at: {}",
            checkpoints_dir.display()
        );
        return Ok(AudioRecoveryStatus {
            status: "none".to_string(),
            chunk_count: 0,
            estimated_duration_seconds: 0.0,
            audio_file_path: None,
            message: "No audio checkpoints found".to_string(),
        });
    }

    // Scan for checkpoint files
    let checkpoint_files = list_checkpoints(&checkpoints_dir)
        .map_err(|e| format!("Failed to read checkpoints directory: {}", e))?;

    if checkpoint_files.is_empty() {
        info!(
            "No checkpoint files found in: {}",
            checkpoints_dir.display()
        );
        return Ok(AudioRecoveryStatus {
            status: "none".to_string(),
            chunk_count: 0,
            estimated_duration_seconds: 0.0,
            audio_file_path: None,
            message: "No audio checkpoint files found".to_string(),
        });
    }

    let output_path = folder_path.join("audio.mp4");

    // Stream files are remuxed the way finalize does it; the last fragment
    // before the crash may be cut short and is dropped by the remux.
    if is_stream_file(&checkpoint_files[0]) {
        let chunk_count = checkpoint_files.len() as u32;
        let (dir, output) = (checkpoints_dir.clone(), output_path.clone());
        let result = tokio::task::spawn_blocking(move || {
            remux_stream_files(&dir, &checkpoint_files, &output)
        })
        .await
        .map_err(|e| anyhow!("Remux task panicked: {:?}", e))
        .and_then(|result| result);

        return Ok(match result {
            Ok(()) => {
                let duration = probe_audio_duration(&output_path).unwrap_or(0.0);
                info!(
                    "Recovered {:.1}s of audio from {} stream file(s): {}",
                    duration,
                    chunk_count,
                    output_path.display()
                );
                AudioRecoveryStatus {
                    status: "success".to_string(),
                    chunk_count,
                    estimated_duration_seconds: duration,
                    audio_file_path: Some(output_path.to_string_lossy().to_string()),
                    message: format!("Successfully recovered {:.0}s of audio", duration),
                }
            }
            Err(e) => {
                error!("Audio recovery from stream files failed: {}", e);
                AudioRecoveryStatus {
                    status: "failed".to_string(),
                    chunk_count,
                    estimated_duration_seconds: 0.0,
                    audio_file_path: None,
                    message: format!("FFmpeg remux failed: {}", e),
                }
            }
        });
    }

    // Lossless checkpoints are encoded once; AAC checkpoints left by older
    // versions are stream-copied as before.
    let lossless = checkpoint_files
        .iter()
        .any(|path| path.extension().and_then(|s| s.to_str()) == Some("flac"));

    let chunk_count = checkpoint_files.len() as u32;
    let estimated_duration = (chunk_count as f64) * 30.0; // 30 seconds per chunk

    info!(
        "Found {} checkpoint files, estimated duration: {:.2}s",
        chunk_count, estimated_duration
    );

    // Create FFmpeg concat file
    let concat_file_path = checkpoints_dir.join("concat_list.txt");
    let mut concat_content = String::new();

    for entry in &checkpoint_files {
        let path = entry
            .canonicalize()
            .map_err(|e| format!("Failed to canonicalize path: {}", e))?;
        concat_content.push_str(&format!("file '{}'\n", path.display()));
    }

    std::fs::write(&concat_file_path, concat_content)
        .map_err(|e| format!("Failed to write concat file: {}", e))?;

    // Run FFmpeg to merge chunks
    let output_path_str = output_path
        .to_str()
        .ok_or("Invalid output path")?
        .to_string();

    let ffmpeg_path = find_ffmpeg_path()
        .ok_or_else(|| "FFmpeg not found. Please install FFmpeg to recover audio.".to_string())?;
    info!("Using FFmpeg at: {:?}", ffmpeg_path);

    let mut command = std::process::Command::new(ffmpeg_path);

    command
        .args([
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
            concat_file_path.to_str().unwrap(),
        ])
        .args(if lossless {
            &AAC_OUTPUT_ARGS[..]
        } else {
            &["-c", "copy"][..]
        })
        .args([
            "-y", // Overwrite if exists
            &output_path_str,
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    // Hide console window on Windows
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    // Bound the recovery merge so a hung FFmpeg cannot hang recovery
    let timeout = if lossless {
        merge_timeout(estimated_duration)
    } else {
        MERGE_TIMEOUT
    };
    let ffmpeg_result =
        tokio::task::spawn_blocking(move || run_ffmpeg_with_timeout(command, None, timeout))
            .await
            .map_err(|e| format!("FFmpeg recovery task panicked: {:?}", e));

    match ffmpeg_result {
        Ok(Ok(output)) if output.status.success() => {
            // Clean up concat file
            let _ = std::fs::remove_file(concat_file_path);

            info!("Successfully recovered audio: {}", output_path_str);

            Ok(AudioRecoveryStatus {
                status: "success".to_string(),
                chunk_count,
                estimated_duration_seconds: estimated_duration,
                audio_file_path: Some(output_path_str),
                message: format!("Successfully recovered {} audio chunks", chunk_count),
            })
        }
        Ok(Ok(output)) => {
            let error = String::from_utf8_lossy(&output.stderr);
            error!("FFmpeg recovery failed: {}", error);
            Ok(AudioRecoveryStatus {
                status: "failed".to_string(),
                chunk_count,
                estimated_duration_seconds: estimated_duration,
                audio_file_path: None,
                message: format!("FFmpeg failed: {}", error),
            })
        }
        Ok(Err(e)) => {
            error!("Failed to run FFmpeg: {}", e);
            Ok(AudioRecoveryStatus {
                status: "failed".to_string(),
                chunk_count,
                estimated_duration_seconds: estimated_duration,
                audio_file_path: None,
                message: format!("Failed to run FFmpeg: {}", e),
            })
        }
        Err(e) => {
            error!("FFmpeg recovery task failed: {}", e);
            Ok(AudioRecoveryStatus {
                status: "failed".to_string(),
                chunk_count,
                estimated_duration_seconds: estimated_duration,
                audio_file_path: None,
                message: format!("FFmpeg recovery failed: {}", e),
            })
        }
    }
}

/// Clean up checkpoint files after successful recording or recovery
/// This command is called by the frontend after successful save to clean up checkpoint files
#[tauri::command]
pub async fn cleanup_checkpoints(meeting_folder: String) -> Result<(), String> {
    info!("Cleaning up checkpoints for folder: {}", meeting_folder);

    let folder_path = PathBuf::from(&meeting_folder);
    let checkpoints_dir = folder_path.join(".checkpoints");

    if checkpoints_dir.exists() {
        std::fs::remove_dir_all(&checkpoints_dir)
            .map_err(|e| format!("Failed to remove checkpoints directory: {}", e))?;
        info!("Successfully cleaned up checkpoints directory");
    } else {
        info!("No checkpoints directory to clean up");
    }

    Ok(())
}

/// Check if a meeting folder has audio checkpoint files
/// Returns true if .checkpoints/ directory exists and contains checkpoint files
#[tauri::command]
pub async fn has_audio_checkpoints(meeting_folder: String) -> Result<bool, String> {
    let folder_path = PathBuf::from(&meeting_folder);
    let checkpoints_dir = folder_path.join(".checkpoints");

    // Check if checkpoints directory exists
    if !checkpoints_dir.exists() {
        return Ok(false);
    }

    let checkpoints = list_checkpoints(&checkpoints_dir)
        .map_err(|e| format!("Failed to read checkpoints directory: {}", e))?;

    Ok(!checkpoints.is_empty())
}

/// The audio files in `dir`, ordered by index `n`: `stream_<n>.mp4` stream
/// files when there are any, otherwise `audio_chunk_<n>.flac` checkpoints,
/// otherwise AAC `audio_chunk_<n>.mp4` ones. Both checkpoint kinds come from
/// earlier versions.
fn list_checkpoints(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let paths = std::fs::read_dir(dir)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .collect();
    Ok(select_checkpoints(paths))
}

fn select_checkpoints(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let index = |path: &PathBuf, prefix: &str, ext: &str| -> Option<u64> {
        if path.extension()?.to_str()? != ext {
            return None;
        }
        path.file_stem()?
            .to_str()?
            .strip_prefix(prefix)?
            .parse()
            .ok()
    };
    for (prefix, ext) in [
        ("stream_", "mp4"),
        ("audio_chunk_", "flac"),
        ("audio_chunk_", "mp4"),
    ] {
        let mut found: Vec<(u64, PathBuf)> = paths
            .iter()
            .filter_map(|path| Some((index(path, prefix, ext)?, path.clone())))
            .collect();
        if !found.is_empty() {
            found.sort_by_key(|(n, _)| *n);
            return found.into_iter().map(|(_, path)| path).collect();
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::super::recording_state::DeviceType;
    use super::*;
    use tempfile::tempdir;

    /// A meeting folder with its `.checkpoints/` inside a temp dir.
    fn meeting_folder(temp_dir: &tempfile::TempDir, name: &str) -> PathBuf {
        let folder = temp_dir.path().join(name);
        std::fs::create_dir_all(folder.join(".checkpoints")).unwrap();
        folder
    }

    /// Decode `path` to interleaved stereo f32 with the ffmpeg in use.
    /// None when ffmpeg is unavailable.
    fn decode_stereo(path: &Path) -> Option<Vec<f32>> {
        let out = std::process::Command::new(find_ffmpeg_path()?)
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-f", "f32le", "-ac", "2", "-ar", "48000", "-"])
            .output()
            .ok()?;
        out.status.success().then(|| {
            out.stdout
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect()
        })
    }

    /// First frame of each click (left channel above 0.15), at most one per
    /// half second.
    fn click_frames(stereo: &[f32]) -> Vec<usize> {
        let mut clicks = Vec::new();
        let mut frame = 0;
        while frame * 2 < stereo.len() {
            if stereo[frame * 2].abs() > 0.15 {
                clicks.push(frame);
                frame += 24_000;
            } else {
                frame += 1;
            }
        }
        clicks
    }

    /// 0.25 s stereo chunks of `secs` seconds: quiet noise with a 1 ms click
    /// at the start of every second on both channels.
    fn clicked_chunks(secs: usize) -> Vec<AudioChunk> {
        let mut state = 7u32;
        (0..secs * 4)
            .map(|i| {
                let mut data = Vec::with_capacity(24_000);
                for f in 0..12_000 {
                    let frame = i * 12_000 + f;
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let noise = (state >> 8) as f32 / (1u32 << 24) as f32 * 0.02 - 0.01;
                    let v = if frame % 48_000 < 48 { 0.3 } else { noise };
                    data.push(v);
                    data.push(v);
                }
                AudioChunk {
                    data,
                    sample_rate: 48000,
                    timestamp: (i + 1) as f64 * 0.25,
                    chunk_id: i as u64,
                    device_type: DeviceType::Microphone,
                    channels: 2,
                }
            })
            .collect()
    }

    /// Clicks fed at every second must play within `tolerance` frames of that
    /// second, and the file must be as long as what was fed, give or take the
    /// padding of the last AAC frame.
    fn assert_clicks_on_time(path: &Path, fed_secs: usize, tolerance: usize) {
        let Some(stereo) = decode_stereo(path) else {
            eprintln!("ffmpeg unavailable: skipping click timing check");
            return;
        };
        let frames = stereo.len() / 2;
        assert!(
            frames.abs_diff(fed_secs * 48_000) <= 1024,
            "decoded {frames} frames for {} fed",
            fed_secs * 48_000
        );
        let clicks = click_frames(&stereo);
        assert_eq!(clicks.len(), fed_secs);
        assert_leading_clicks_on_time(&clicks, tolerance);
    }

    fn assert_leading_clicks_on_time(clicks: &[usize], tolerance: usize) {
        for (k, &at) in clicks.iter().enumerate() {
            assert!(
                at.abs_diff(k * 48_000) <= tolerance,
                "click {k} at frame {at}, fed at {}",
                k * 48_000
            );
        }
    }

    async fn feed(saver: &mut IncrementalAudioSaver, chunks: &[AudioChunk]) {
        for chunk in chunks {
            saver.add_chunk(chunk.clone()).await.unwrap();
        }
    }

    #[tokio::test]
    async fn test_streamed_recording_keeps_the_recorded_timing() {
        if find_ffmpeg_path().is_none() {
            return;
        }
        let temp_dir = tempdir().unwrap();
        let folder = meeting_folder(&temp_dir, "Timing_Test");
        let mut saver = IncrementalAudioSaver::new(folder.clone(), 48000).unwrap();

        feed(&mut saver, &clicked_chunks(70)).await;
        assert_eq!(saver.audio_secs(), 70.0);

        let final_path = saver.finalize().await.unwrap();
        assert_eq!(saver.get_stats().0, 1, "one stream file for the session");
        assert_eq!(saver.get_failed_checkpoints(), 0);
        // Sample-exact: no encoder priming before the first click.
        assert_clicks_on_time(&final_path, 70, 64);
        assert!(!folder.join(".checkpoints").exists());

        let ffprobe = find_ffmpeg_path().map(|p| {
            p.with_file_name(if cfg!(windows) {
                "ffprobe.exe"
            } else {
                "ffprobe"
            })
        });
        if let Some(Ok(out)) = ffprobe.map(|p| {
            std::process::Command::new(p)
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=codec_name,profile,sample_rate,channels",
                    "-of",
                    "csv=p=0",
                ])
                .arg(&final_path)
                .output()
        }) {
            assert_eq!(
                String::from_utf8_lossy(&out.stdout).trim(),
                "aac,LC,48000,2"
            );
        }
    }

    #[tokio::test]
    async fn test_non_finite_samples_do_not_stop_the_encoder() {
        if find_ffmpeg_path().is_none() {
            return;
        }
        let temp_dir = tempdir().unwrap();
        let folder = meeting_folder(&temp_dir, "NaN_Test");
        let mut saver = IncrementalAudioSaver::new(folder, 48000).unwrap();

        let mut chunks = clicked_chunks(3);
        chunks[4].data[100] = f32::NAN;
        chunks[5].data[200] = f32::INFINITY;
        chunks[6].data[300] = f32::NEG_INFINITY;
        feed(&mut saver, &chunks).await;

        let final_path = saver.finalize().await.unwrap();
        assert_eq!(saver.get_failed_checkpoints(), 0);
        assert_clicks_on_time(&final_path, 3, 64);
    }

    #[tokio::test]
    async fn test_stream_file_is_readable_while_recording() {
        if find_ffmpeg_path().is_none() {
            return;
        }
        let temp_dir = tempdir().unwrap();
        let folder = meeting_folder(&temp_dir, "Live_Test");
        let mut saver = IncrementalAudioSaver::new(folder.clone(), 48000).unwrap();

        feed(&mut saver, &clicked_chunks(10)).await;
        tokio::time::sleep(Duration::from_secs(3)).await;

        // The encoder is still running: only flushed fragments are on disk.
        let live = decode_stereo(&folder.join(".checkpoints").join("stream_000.mp4")).unwrap();
        assert!(
            live.len() / 2 >= 6 * 48_000,
            "only {:.2}s readable while recording",
            live.len() as f64 / 2.0 / 48_000.0
        );

        saver.finalize().await.unwrap();
    }

    #[tokio::test]
    async fn test_killed_encoder_continues_in_a_new_stream_file() {
        if find_ffmpeg_path().is_none() {
            return;
        }
        let temp_dir = tempdir().unwrap();
        let folder = meeting_folder(&temp_dir, "Kill_Test");
        let mut saver = IncrementalAudioSaver::new(folder, 48000).unwrap();
        let chunks = clicked_chunks(40);

        feed(&mut saver, &chunks[..80]).await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(saver.kill_encoder(), "an encoder should be running");
        feed(&mut saver, &chunks[80..]).await;

        let final_path = saver.finalize().await.unwrap();
        assert_eq!(saver.get_failed_checkpoints(), 1);
        assert_eq!(saver.get_stats().0, 2, "a second stream file after the kill");

        // At most the unflushed fragment and one chunk are lost at the kill.
        let stereo = decode_stereo(&final_path).unwrap();
        assert!(
            stereo.len() / 2 >= 37 * 48_000,
            "only {:.2}s saved",
            stereo.len() as f64 / 2.0 / 48_000.0
        );
        let clicks = click_frames(&stereo);
        assert!(clicks.len() >= 37, "{} clicks", clicks.len());
        assert_leading_clicks_on_time(&clicks[..18], 64);
    }

    static STALLED_SPAWNS: AtomicU32 = AtomicU32::new(0);

    /// First encoder never reads its stdin; later ones are real.
    fn spawn_stalled_then_real(output: &Path, sample_rate: u32) -> std::io::Result<Child> {
        if STALLED_SPAWNS.fetch_add(1, Ordering::SeqCst) > 0 {
            return spawn_encoder(output, sample_rate);
        }
        #[cfg(target_os = "windows")]
        let mut command = {
            let mut cmd = Command::new("ping");
            cmd.args(["-n", "60", "127.0.0.1"]);
            cmd
        };
        #[cfg(not(target_os = "windows"))]
        let mut command = {
            let mut cmd = Command::new("sleep");
            cmd.arg("60");
            cmd
        };
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    }

    #[tokio::test]
    async fn test_hung_encoder_is_killed_and_replaced() {
        if find_ffmpeg_path().is_none() {
            return;
        }
        let temp_dir = tempdir().unwrap();
        let folder = meeting_folder(&temp_dir, "Hang_Test");
        let mut saver =
            IncrementalAudioSaver::with_encoder(folder, 48000, spawn_stalled_then_real).unwrap();

        let started = Instant::now();
        feed(&mut saver, &clicked_chunks(20)).await;
        let final_path = saver.finalize().await.unwrap();
        let elapsed = started.elapsed();

        assert_eq!(saver.get_failed_checkpoints(), 1);
        assert_eq!(saver.get_stats().0, 2);
        assert!(
            elapsed < STREAM_WRITE_TIMEOUT + Duration::from_secs(8),
            "hung encoder replaced after {:?}",
            elapsed
        );
        assert!(final_path.exists());
    }

    #[tokio::test]
    async fn test_recovery_of_a_killed_stream_keeps_the_audio_before_the_crash() {
        if find_ffmpeg_path().is_none() {
            return;
        }
        let temp_dir = tempdir().unwrap();
        let folder = meeting_folder(&temp_dir, "Crashed_Stream");
        let mut saver = IncrementalAudioSaver::new(folder.clone(), 48000).unwrap();

        // 40 s, then the process dies without finalize.
        feed(&mut saver, &clicked_chunks(40)).await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(saver.kill_encoder());
        drop(saver);

        let folder_str = folder.to_string_lossy().to_string();
        assert!(has_audio_checkpoints(folder_str.clone()).await.unwrap());
        let status = recover_audio_from_checkpoints(folder_str, 48000)
            .await
            .unwrap();
        assert_eq!(status.status, "success", "{}", status.message);
        assert_eq!(status.chunk_count, 1);
        assert!(status.estimated_duration_seconds >= 37.0);

        let stereo = decode_stereo(&folder.join("audio.mp4")).unwrap();
        assert!(stereo.len() / 2 >= 37 * 48_000);
        let clicks = click_frames(&stereo);
        assert!(clicks.len() >= 37);
        assert_leading_clicks_on_time(&clicks, 64);
    }

    #[tokio::test]
    async fn test_recovery_of_flac_checkpoints_keeps_the_recorded_timing() {
        let temp_dir = tempdir().unwrap();
        let folder = meeting_folder(&temp_dir, "Crashed_Meeting");

        // Two 30 s FLAC checkpoints as the previous version wrote them.
        let audio: Vec<f32> = clicked_chunks(60)
            .into_iter()
            .flat_map(|c| c.data)
            .collect();
        for (i, half) in audio.chunks(30 * 48_000 * 2).enumerate() {
            let path = folder
                .join(".checkpoints")
                .join(format!("audio_chunk_{:03}.flac", i));
            if super::super::encode::encode_checkpoint_flac(half, 48000, 2, &path).is_err() {
                return; // ffmpeg unavailable
            }
        }

        let folder_str = folder.to_string_lossy().to_string();
        assert!(has_audio_checkpoints(folder_str.clone()).await.unwrap());
        let status = recover_audio_from_checkpoints(folder_str, 48000)
            .await
            .unwrap();
        assert_eq!(status.status, "success", "{}", status.message);
        assert_eq!(status.chunk_count, 2);

        assert_clicks_on_time(&folder.join("audio.mp4"), 60, 1024);
    }

    #[tokio::test]
    async fn test_recovery_of_legacy_aac_checkpoints() {
        let temp_dir = tempdir().unwrap();
        let meeting_folder = temp_dir.path().join("Legacy_Meeting");
        let checkpoints_dir = meeting_folder.join(".checkpoints");
        std::fs::create_dir_all(&checkpoints_dir).unwrap();

        // Checkpoints as earlier versions wrote them: AAC in MP4.
        let audio = vec![0.25f32; 48_000 * 2];
        for i in 0..2 {
            let path = checkpoints_dir.join(format!("audio_chunk_{:03}.mp4", i));
            if super::super::encode::encode_single_audio(&audio, 48000, 2, &path).is_err() {
                return; // ffmpeg unavailable
            }
        }

        let folder = meeting_folder.to_string_lossy().to_string();
        assert!(has_audio_checkpoints(folder.clone()).await.unwrap());
        let status = recover_audio_from_checkpoints(folder, 48000).await.unwrap();
        assert_eq!(status.status, "success", "{}", status.message);
        assert_eq!(status.chunk_count, 2);
        assert!(meeting_folder.join("audio.mp4").exists());
    }

    #[test]
    fn test_checkpoints_are_ordered_by_index_and_streams_win() {
        let names = |selected: Vec<PathBuf>| -> Vec<String> {
            selected
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect()
        };
        let all = [
            "stream_010.mp4",
            "stream_002.mp4",
            "stream_list.txt",
            "audio_chunk_000.flac",
            "audio_chunk_000.mp4",
        ];
        assert_eq!(
            names(select_checkpoints(all.iter().map(PathBuf::from).collect())),
            ["stream_002.mp4", "stream_010.mp4"]
        );

        let checkpoints = [
            "audio_chunk_1000.flac",
            "audio_chunk_101.flac",
            "audio_chunk_099.flac",
            "audio_chunk_000.mp4",
            "concat_list.txt",
            "other_1.flac",
        ];
        assert_eq!(
            names(select_checkpoints(
                checkpoints.iter().map(PathBuf::from).collect()
            )),
            [
                "audio_chunk_099.flac",
                "audio_chunk_101.flac",
                "audio_chunk_1000.flac"
            ]
        );

        let legacy = select_checkpoints(
            ["audio_chunk_002.mp4", "audio_chunk_010.mp4"]
                .iter()
                .map(PathBuf::from)
                .collect(),
        );
        assert_eq!(legacy.len(), 2);
        assert!(select_checkpoints(vec![PathBuf::from("concat_list.txt")]).is_empty());
    }

    #[tokio::test]
    async fn test_has_audio_checkpoints_accepts_every_format() {
        let temp_dir = tempdir().unwrap();
        let checkpoints_dir = temp_dir.path().join(".checkpoints");
        std::fs::create_dir_all(&checkpoints_dir).unwrap();
        let folder = temp_dir.path().to_string_lossy().to_string();

        assert!(!has_audio_checkpoints(folder.clone()).await.unwrap());
        for name in ["audio_chunk_000.mp4", "audio_chunk_000.flac", "stream_000.mp4"] {
            std::fs::write(checkpoints_dir.join(name), b"x").unwrap();
            assert!(has_audio_checkpoints(folder.clone()).await.unwrap(), "{name}");
            std::fs::remove_file(checkpoints_dir.join(name)).unwrap();
        }
    }

    #[tokio::test]
    async fn test_empty_recording() {
        let temp_dir = tempdir().unwrap();
        let folder = meeting_folder(&temp_dir, "Empty_Test");
        let mut saver = IncrementalAudioSaver::new(folder, 48000).unwrap();

        // Finalize without adding any chunks: no encoder was ever started.
        let result = saver.finalize().await;
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("No audio was recorded"));
        assert_eq!(saver.get_stats().0, 0);
    }
}
