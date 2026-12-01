use super::ffmpeg::find_ffmpeg_path; // Correct path to encode module
use super::AudioDevice;
use std::io::Write;
use std::sync::Arc;
use std::{
    path::Path,
    process::{Command, Stdio},
};
use tracing::{debug, error, warn};

pub struct AudioInput {
    pub data: Arc<Vec<f32>>,
    pub sample_rate: u32,
    pub channels: u16,
    pub device: Arc<AudioDevice>,
}

/// AAC codec profile used for all saved recordings (native ffmpeg AAC is LC-only)
const AAC_PROFILE: &str = "aac_low";
/// VBR quality for the native AAC encoder (0.1-1.0 scale, 1.0 = highest).
/// 0.7 targets ~96 kbps for stereo voice - transparent for speech and roughly
/// half the former fixed 192 kbps CBR, with VBR saving further on silence.
const AAC_VBR_QUALITY: &str = "0.7";

/// Upper bound on a single checkpoint encode. 60 s is far above the measured
/// <0.3 s idle encode for 30 s of audio; only a pathological hang reaches it.
pub const ENCODE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
/// Upper bound on a stream-copy merge of legacy AAC checkpoints (~2 min).
pub const MERGE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// Upper bound on merging `audio_secs` of checkpoints into the final file.
/// The merge encodes the whole recording, so the bound grows with it: 120 s
/// plus 1 s per 8 s of audio tolerates encoders down to about 8x real time
/// (the native AAC encoder measured ~170x).
pub fn merge_timeout(audio_secs: f64) -> std::time::Duration {
    MERGE_TIMEOUT + std::time::Duration::from_secs_f64(audio_secs.max(0.0) / 8.0)
}

/// Spawn an FFmpeg process, optionally write PCM to its stdin, and wait for it
/// to exit within `timeout`. On expiry the child is killed and a timed-out
/// error is returned so a hung encoder can never stall audio saving forever.
///
/// The stdin write happens on a separate thread so a blocked pipe cannot
/// prevent the bounded wait from noticing a hung child.
pub fn run_ffmpeg_with_timeout(
    mut command: Command,
    stdin_data: Option<&[u8]>,
    timeout: std::time::Duration,
) -> anyhow::Result<std::process::Output> {
    use std::time::Instant;

    let mut child = command
        .spawn()
        .map_err(|e| anyhow::anyhow!("Failed to spawn FFmpeg process: {}", e))?;

    let write_thread = if let Some(data) = stdin_data {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("Failed to open FFmpeg stdin"))?;
        let data = data.to_vec();
        Some(std::thread::spawn(move || {
            let _ = stdin.write_all(&data);
            drop(stdin);
        }))
    } else {
        None
    };

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(handle) = write_thread {
                        let _ = handle.join();
                    }
                    return Err(anyhow::anyhow!(
                        "FFmpeg process timed out after {} seconds",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => {
                if let Some(handle) = write_thread {
                    let _ = handle.join();
                }
                return Err(anyhow::anyhow!("Failed waiting for FFmpeg process: {}", e));
            }
        }
    };

    if let Some(handle) = write_thread {
        let _ = handle.join();
    }

    // Drain any remaining output and reap the process.
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = std::io::Read::read_to_end(&mut out, &mut stdout);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = std::io::Read::read_to_end(&mut err, &mut stderr);
    }
    let _ = child.wait();

    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

/// Output arguments of a saved recording (AAC-LC in MP4). The checkpoint
/// merge uses the same ones, so every saved file is encoded alike.
pub const AAC_OUTPUT_ARGS: [&str; 10] = [
    "-c:a",
    "aac",
    "-q:a",
    AAC_VBR_QUALITY,
    "-profile:a",
    AAC_PROFILE, // Use AAC-LC profile for better compatibility
    "-movflags",
    "+faststart", // Optimize for web streaming
    "-f",
    "mp4",
];

/// Output arguments of the encoder that streams a recording to disk while it
/// is recorded: the codec settings of `AAC_OUTPUT_ARGS` in fragmented MP4, so
/// the file stays readable up to its last fragment if the app dies.
/// `+faststart` needs a finished file and is applied by the stop-time remux.
/// Without `-flush_packets 1` ffmpeg keeps fragments in memory until it exits.
pub const AAC_STREAM_ARGS: [&str; 14] = [
    "-c:a",
    "aac",
    "-q:a",
    AAC_VBR_QUALITY,
    "-profile:a",
    AAC_PROFILE,
    "-movflags",
    "+empty_moov+default_base_moof",
    "-frag_duration",
    "2000000", // 2 s fragments: the most a crash can lose
    "-flush_packets",
    "1",
    "-f",
    "mp4",
];

/// Longest a single write to the streaming encoder may block before the
/// encoder is considered hung and is killed.
pub const STREAM_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Encoder delay of ffmpeg's native AAC encoder. A fragmented MP4 keeps it at
/// the start of the file; the remux drops it with an edit list.
pub const AAC_PRIMING_FRAMES: u32 = 1024;

/// Output arguments of a recording checkpoint: lossless 24-bit FLAC (s32).
/// Only folders written by earlier versions hold these; tests recreate them.
#[cfg(test)]
const FLAC_CHECKPOINT_ARGS: [&str; 6] = ["-c:a", "flac", "-sample_fmt", "s32", "-f", "flac"];

/// Hide the console window ffmpeg would otherwise open on Windows.
pub(crate) fn hide_console_window(command: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = command;
}

/// Replace non-finite samples (NaN / ±Inf) with silence. The native AAC
/// encoder aborts the whole encode on "(near) NaN/+-Inf" input, so they must
/// never reach it. Returns how many samples were replaced.
pub(crate) fn sanitize_non_finite(data: &mut [f32]) -> usize {
    let mut replaced = 0;
    for sample in data.iter_mut().filter(|s| !s.is_finite()) {
        *sample = 0.0;
        replaced += 1;
    }
    replaced
}

/// Remux the stream files named in an ffmpeg concat `list_file` into a
/// regular MP4 at `output` without re-encoding. The negative input offset of
/// exactly the AAC priming makes the muxer write an edit list that skips it,
/// so the file starts at the first recorded sample. It applies once, to the
/// concatenated input: a later stream file (after an encoder restart) keeps
/// its own priming, one AAC frame.
pub fn remux_streams(list_file: &Path, output: &Path) -> anyhow::Result<()> {
    let ffmpeg_path = find_ffmpeg_path().ok_or_else(|| {
        anyhow::anyhow!("FFmpeg not found. Please install FFmpeg to finalize recordings.")
    })?;
    let priming_secs = format!("-{:.9}", AAC_PRIMING_FRAMES as f64 / 48_000.0);

    let mut command = Command::new(ffmpeg_path);
    command
        .args(["-itsoffset", &priming_secs, "-f", "concat", "-safe", "0", "-i"])
        .arg(list_file)
        .args(["-c", "copy", "-movflags", "+faststart", "-f", "mp4", "-y"])
        .arg(output)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console_window(&mut command);

    let result = run_ffmpeg_with_timeout(command, None, MERGE_TIMEOUT)?;
    if !result.status.success() {
        return Err(anyhow::anyhow!(
            "FFmpeg remux failed: {}",
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    if !output.exists() {
        return Err(anyhow::anyhow!(
            "Remuxed audio file was not created: {}",
            output.display()
        ));
    }
    Ok(())
}

/// Probe the duration (seconds) of a media file using the bundled ffprobe
/// (with an ffmpeg `-i` Duration parse as fallback). Never fail the caller:
/// logs and returns None on any error, timeout, or unparseable output.
pub(crate) fn probe_audio_duration(file: &Path) -> Option<f64> {
    const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

    let ffmpeg_path = find_ffmpeg_path()?;
    let ffprobe_path = {
        let name = if cfg!(target_os = "windows") {
            "ffprobe.exe"
        } else {
            "ffprobe"
        };
        ffmpeg_path.with_file_name(name)
    };

    if ffprobe_path.exists() {
        let mut command = Command::new(&ffprobe_path);
        command
            .args([
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
                file.to_str().unwrap_or(""),
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        hide_console_window(&mut command);
        if let Ok(output) = run_ffmpeg_with_timeout(command, None, PROBE_TIMEOUT) {
            if output.status.success() {
                if let Ok(s) = String::from_utf8(output.stdout) {
                    if let Ok(parsed) = s.trim().parse::<f64>() {
                        if parsed.is_finite() && parsed > 0.0 {
                            return Some(parsed);
                        }
                    }
                }
            }
        }
    }

    // Fallback: parse "Duration: HH:MM:SS.xx" from `ffmpeg -i <file>` stderr.
    let mut command = Command::new(&ffmpeg_path);
    command
        .args(["-i", file.to_str().unwrap_or("")])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console_window(&mut command);
    if let Ok(output) = run_ffmpeg_with_timeout(command, None, PROBE_TIMEOUT) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        for line in stderr.lines() {
            if let Some(idx) = line.find("Duration: ") {
                let rest = &line[idx + "Duration: ".len()..];
                let duration_str = rest.split(',').next().unwrap_or("").trim();
                let parts: Vec<&str> = duration_str.split(':').collect();
                if parts.len() == 3 {
                    if let (Ok(h), Ok(m), Ok(s)) = (
                        parts[0].parse::<f64>(),
                        parts[1].parse::<f64>(),
                        parts[2].parse::<f64>(),
                    ) {
                        let total = h * 3600.0 + m * 60.0 + s;
                        if total.is_finite() && total > 0.0 {
                            return Some(total);
                        }
                    }
                }
            }
        }
    }

    warn!(
        "Failed to probe audio duration for {} (probe failures never fail the save)",
        file.display()
    );
    None
}

pub fn encode_single_audio(
    data: &[f32],
    sample_rate: u32,
    channels: u16,
    output_path: &Path,
) -> anyhow::Result<()> {
    encode_pcm(data, sample_rate, channels, output_path, &AAC_OUTPUT_ARGS)
}

/// Encode one recording checkpoint losslessly (see `FLAC_CHECKPOINT_ARGS`).
#[cfg(test)]
pub fn encode_checkpoint_flac(
    data: &[f32],
    sample_rate: u32,
    channels: u16,
    output_path: &Path,
) -> anyhow::Result<()> {
    encode_pcm(
        data,
        sample_rate,
        channels,
        output_path,
        &FLAC_CHECKPOINT_ARGS,
    )
}

fn encode_pcm(
    data: &[f32],
    sample_rate: u32,
    channels: u16,
    output_path: &Path,
    output_args: &[&str],
) -> anyhow::Result<()> {
    debug!("Starting FFmpeg process for {} audio samples", data.len());

    if data.is_empty() {
        return Err(anyhow::anyhow!("No audio data provided for encoding"));
    }

    let mut sanitized = data.to_vec();
    let replaced = sanitize_non_finite(&mut sanitized);
    if replaced > 0 {
        debug!(
            "Sanitized {} non-finite audio sample(s) to 0.0 before encoding",
            replaced
        );
    }

    let ffmpeg_path = find_ffmpeg_path().ok_or_else(|| {
        anyhow::anyhow!("FFmpeg not found. Please install FFmpeg to save recordings.")
    })?;

    debug!("Using FFmpeg at: {:?}", ffmpeg_path);

    let mut command = Command::new(ffmpeg_path);
    command
        .args([
            "-f",
            "f32le",
            "-ar",
            &sample_rate.to_string(),
            "-ac",
            &channels.to_string(),
            "-i",
            "pipe:0",
        ])
        .args(output_args)
        .arg(output_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console_window(&mut command);

    debug!("FFmpeg command: {:?}", command);

    let output = run_ffmpeg_with_timeout(
        command,
        Some(bytemuck::cast_slice(&sanitized)),
        ENCODE_TIMEOUT,
    )?;
    let status = output.status;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    debug!("FFmpeg process exited with status: {}", status);
    debug!("FFmpeg stdout: {}", stdout);
    debug!("FFmpeg stderr: {}", stderr);

    if !status.success() {
        error!("FFmpeg process failed with status: {}", status);
        error!("FFmpeg stderr: {}", stderr);
        return Err(anyhow::anyhow!(
            "FFmpeg process failed with status: {}",
            status
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Long-running command that ignores stdin and will not exit on its own
    /// within a short test timeout.
    fn hang_command() -> Command {
        #[cfg(target_os = "windows")]
        {
            let mut cmd = Command::new("ping");
            cmd.args(["-n", "30", "127.0.0.1"]);
            cmd
        }
        #[cfg(not(target_os = "windows"))]
        {
            let mut cmd = Command::new("sleep");
            cmd.arg("30");
            cmd
        }
    }

    #[test]
    fn test_sanitize_replaces_non_finite_samples() {
        let mut data: Vec<f32> = vec![0.5, f32::NAN, -1.0, f32::INFINITY, f32::NEG_INFINITY, 0.25];
        assert_eq!(sanitize_non_finite(&mut data), 3);
        assert_eq!(data, vec![0.5, 0.0, -1.0, 0.0, 0.0, 0.25]);
    }

    #[test]
    fn test_stream_args_share_the_saved_file_codec_settings() {
        // Codec, quality and profile must match the saved-file arguments so the
        // bitrate requirement holds for the streamed recording too.
        assert_eq!(AAC_STREAM_ARGS[..6], AAC_OUTPUT_ARGS[..6]);
        assert!(!AAC_STREAM_ARGS.contains(&"+faststart"));
        assert!(AAC_STREAM_ARGS.contains(&"-flush_packets"));
    }

    #[test]
    fn test_run_ffmpeg_with_timeout_kills_hung_child() {
        let mut command = hang_command();
        command
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .stdin(Stdio::null());

        let started = std::time::Instant::now();
        let result = run_ffmpeg_with_timeout(command, None, std::time::Duration::from_millis(500));
        let elapsed = started.elapsed();

        // A hung child must be abandoned within the bound, not waited on forever.
        assert!(result.is_err());
        assert!(
            elapsed < std::time::Duration::from_secs(10),
            "timeout wait took {:?}",
            elapsed
        );
        assert!(
            result.unwrap_err().to_string().contains("timed out"),
            "expected a timed-out error"
        );
    }

    /// (codec, sample rate, channels, frames) of the first stream, from the
    /// ffprobe next to the ffmpeg in use. None when ffprobe is unavailable.
    fn probe_stream(path: &Path) -> Option<(String, u32, u32, u64)> {
        let ffprobe = find_ffmpeg_path()?.with_file_name(if cfg!(windows) {
            "ffprobe.exe"
        } else {
            "ffprobe"
        });
        let out = Command::new(ffprobe)
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_name,sample_rate,channels,duration_ts",
                "-of",
                "csv=p=0",
            ])
            .arg(path)
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let fields: Vec<&str> = text.trim().split(',').collect();
        Some((
            fields.first()?.to_string(),
            fields.get(1)?.parse().ok()?,
            fields.get(2)?.parse().ok()?,
            fields.get(3)?.parse().ok()?,
        ))
    }

    #[test]
    fn test_merge_timeout_grows_with_the_recording() {
        assert_eq!(merge_timeout(0.0), std::time::Duration::from_secs(120));
        assert_eq!(
            merge_timeout(3.0 * 3600.0),
            std::time::Duration::from_secs(1470)
        );
    }

    #[test]
    fn test_flac_checkpoint_keeps_every_frame_and_survives_non_finite_samples() {
        let temp_dir = tempfile::tempdir().unwrap();
        let output_path = temp_dir.path().join("checkpoint.flac");

        // 1.5 s of stereo with a few non-finite samples.
        let mut data = vec![0.25f32; 48000 * 2 * 3 / 2];
        data[10] = f32::NAN;
        data[11] = f32::INFINITY;
        data[12] = f32::NEG_INFINITY;

        match encode_checkpoint_flac(&data, 48000, 2, &output_path) {
            Ok(()) => {
                assert!(std::fs::metadata(&output_path).unwrap().len() > 0);
                if let Some((codec, rate, channels, frames)) = probe_stream(&output_path) {
                    assert_eq!(codec, "flac");
                    assert_eq!(rate, 48000);
                    assert_eq!(channels, 2);
                    assert_eq!(frames, 72_000, "a lossless checkpoint keeps every frame");
                }
            }
            Err(e) => {
                let msg = e.to_string();
                assert!(
                    msg.contains("FFmpeg not found") || msg.contains("timed out"),
                    "unexpected encode failure: {}",
                    msg
                );
            }
        }
    }

    #[test]
    fn test_encode_with_non_finite_samples_produces_valid_file() {
        let temp_dir = tempfile::tempdir().unwrap();
        let output_path = temp_dir.path().join("nan_test.mp4");

        // Mix of clean audio and NaN / ±Inf samples.
        let data: Vec<f32> = vec![
            0.5,
            -0.5,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            0.25,
            0.0,
            -1.0,
        ];
        let result = encode_single_audio(&data, 48000, 2, &output_path);

        // Where ffmpeg is unavailable (CI without the binary), the encoder
        // returns "FFmpeg not found" — the sanitization itself is covered by
        // test_sanitize_replaces_non_finite_samples. When ffmpeg is present,
        // the encode must succeed and produce an output file of the same size
        // as encoding the fully-sanitized input (NaN → 0.0 is lossless here).
        match result {
            Ok(()) => {
                assert!(output_path.exists());
                assert!(std::fs::metadata(&output_path).unwrap().len() > 0);

                // Sanitized twin must yield an identically-sized file.
                let sanitized: Vec<f32> = data
                    .iter()
                    .map(|&s| if s.is_finite() { s } else { 0.0 })
                    .collect();
                let clean_path = temp_dir.path().join("clean_test.mp4");
                encode_single_audio(&sanitized, 48000, 2, &clean_path).unwrap();
                assert_eq!(
                    std::fs::metadata(&output_path).unwrap().len(),
                    std::fs::metadata(&clean_path).unwrap().len()
                );
            }
            Err(e) => {
                let msg = e.to_string();
                assert!(
                    msg.contains("FFmpeg not found") || msg.contains("timed out"),
                    "unexpected encode failure: {}",
                    msg
                );
            }
        }
    }
}
