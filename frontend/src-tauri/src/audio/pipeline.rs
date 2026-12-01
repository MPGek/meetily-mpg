use super::batch_processor::AudioMetricsBatcher;
use crate::batch_audio_metric;
use anyhow::Result;
use log::{debug, error, info, warn};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::audio_processing::{audio_to_mono, HighPassFilter};
use super::devices::AudioDevice;
use super::recording_state::{AudioChunk, AudioError, DeviceType, RecordingState};
use super::vad::{merge_segments, ContinuousVadProcessor, SpeechSegment, VadConfig};

/// Reserved chunk id of the mic discontinuity marker: an empty Microphone
/// chunk sent when a mid-recording mic switch detaches the old stream. It sits
/// outside the flush-signal range (`>= u64::MAX - 10`).
pub const MIC_DISCONTINUITY_CHUNK_ID: u64 = u64::MAX - 20;

/// Upper bound on the silence inserted for one mic gap. The real gap is
/// detection plus at most three switch attempts (about 4-20 s); a longer one
/// means the recording was paused during the gap, and chunk timestamps
/// include pause time.
const MIC_GAP_FILL_CAP_SECS: f64 = 30.0;

/// Zero samples to add to the mic side when the first chunk from a
/// replacement mic arrives, so the saved mic track stays on the recording
/// timeline: the gap's length in samples minus the zeros the ring buffer
/// already padded onto the mic side while system audio drove extraction.
/// Saturates at 0 (also for a negative gap) and is capped at `cap_secs`.
/// A remainder below `min_samples` is timestamp jitter, not time without
/// windows, and is dropped.
fn mic_gap_fill_samples(
    gap_start: f64,
    first_chunk_start: f64,
    padded: usize,
    sample_rate: u32,
    cap_secs: f64,
    min_samples: usize,
) -> usize {
    let gap_secs = first_chunk_start - gap_start;
    if gap_secs <= 0.0 {
        return 0;
    }
    let gap_samples = (gap_secs * sample_rate as f64).round() as usize;
    let cap_samples = (cap_secs * sample_rate as f64).round() as usize;
    let remainder = gap_samples.saturating_sub(padded);
    if remainder < min_samples {
        return 0;
    }
    remainder.min(cap_samples)
}

/// Ring buffer for synchronized audio mixing
/// Accumulates samples from mic and system streams until we have aligned windows
struct AudioMixerRingBuffer {
    mic_buffer: VecDeque<f32>,
    system_buffer: VecDeque<f32>,
    window_size_samples: usize, // Fixed mixing window (e.g., 50ms)
    max_buffer_size: usize,     // Safety limit (e.g., 100ms)
    // While a mic gap is open: zeros padded onto the mic side since it began.
    mic_pad_since_gap: Option<usize>,
    // Zeros padded onto the mic side since its last real chunk. A gap starts
    // at that chunk, which can be seconds before the switch marker.
    mic_pad_since_chunk: usize,
    // How far beyond a full window one side must be before the other counts
    // as starved and is padded with silence.
    starve_slack_samples: usize,
    // Set when a side was padded at a cut; its next chunk is lined up.
    mic_starved: bool,
    system_starved: bool,
    sample_rate: u32,
    last_starvation_log: Option<std::time::Instant>,
}

impl AudioMixerRingBuffer {
    fn new(sample_rate: u32) -> Self {
        // Use 50ms windows for mixing
        let window_ms = 600.0;
        let window_size_samples = (sample_rate as f32 * window_ms / 1000.0) as usize;

        // CRITICAL FIX: Increase max buffer to 400ms for system audio stability
        // System audio (especially Core Audio on macOS) can have significant jitter
        // due to sample-by-sample streaming → batching → channel transmission
        // Accounts for: Core Audio jitter + processing delays
        let max_buffer_size = window_size_samples * 8; // 400ms (was 200ms)

        info!(
            "🔊 Ring buffer initialized: window={}ms ({} samples), max={}ms ({} samples)",
            window_ms,
            window_size_samples,
            window_ms * 8.0,
            max_buffer_size
        );

        Self {
            mic_buffer: VecDeque::with_capacity(max_buffer_size),
            system_buffer: VecDeque::with_capacity(max_buffer_size),
            window_size_samples,
            max_buffer_size,
            mic_pad_since_gap: None,
            mic_pad_since_chunk: 0,
            starve_slack_samples: window_size_samples,
            mic_starved: false,
            system_starved: false,
            sample_rate,
            last_starvation_log: None,
        }
    }

    /// Start counting mic-side zero padding for a mic gap, from the zeros
    /// already padded since the last mic chunk (where the gap starts). A gap
    /// that is already open keeps its count.
    fn begin_mic_gap(&mut self) {
        if self.mic_pad_since_gap.is_none() {
            self.mic_pad_since_gap = Some(self.mic_pad_since_chunk);
        }
    }

    /// Close the mic gap and return the zeros padded onto the mic side since
    /// it began (0 when no gap was open).
    fn take_mic_gap_padding(&mut self) -> usize {
        self.mic_pad_since_gap.take().unwrap_or(0)
    }

    fn count_mic_padding(&mut self, zeros: usize) {
        self.mic_pad_since_chunk += zeros;
        if let Some(count) = self.mic_pad_since_gap.as_mut() {
            *count += zeros;
        }
    }

    /// Before a chunk of `incoming` samples is added to a side that was
    /// starved, pad that side so the chunk ends where the other side's
    /// buffered tail ends: those buffered samples are the real time not yet
    /// written, and the chunk is its last `incoming` samples. Returns the
    /// zeros added.
    fn align_resumed(&mut self, device_type: &DeviceType, incoming: usize) -> usize {
        let (starved, own, other) = match device_type {
            DeviceType::Microphone => (
                std::mem::take(&mut self.mic_starved),
                self.mic_buffer.len(),
                self.system_buffer.len(),
            ),
            DeviceType::System => (
                std::mem::take(&mut self.system_starved),
                self.system_buffer.len(),
                self.mic_buffer.len(),
            ),
        };
        if !starved {
            return 0;
        }
        let pad = other.saturating_sub(own + incoming);
        let zeros = std::iter::repeat(0.0).take(pad);
        match device_type {
            DeviceType::Microphone => {
                self.mic_buffer.extend(zeros);
                self.count_mic_padding(pad);
            }
            DeviceType::System => self.system_buffer.extend(zeros),
        }
        pad
    }

    fn add_samples(&mut self, device_type: DeviceType, samples: Vec<f32>) {
        static SAMPLE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let count = SAMPLE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if count % 200 == 0 {
            debug!(
                "📊 Ring buffer status: mic={} samples, sys={} samples (max={})",
                self.mic_buffer.len(),
                self.system_buffer.len(),
                self.max_buffer_size
            );
        }

        // Data is now mono — bulk extend directly into the correct buffer
        match device_type {
            DeviceType::Microphone => {
                if !samples.is_empty() {
                    self.mic_pad_since_chunk = 0;
                }
                self.mic_buffer.extend(samples)
            }
            DeviceType::System => self.system_buffer.extend(samples),
        }

        // CRITICAL FIX: Add warnings before dropping samples
        // This helps diagnose timing issues in production
        if self.mic_buffer.len() > self.max_buffer_size {
            warn!(
                "⚠️ Microphone buffer overflow: {} > {} samples, dropping oldest {} samples",
                self.mic_buffer.len(),
                self.max_buffer_size,
                self.mic_buffer.len() - self.max_buffer_size
            );
        }
        if self.system_buffer.len() > self.max_buffer_size {
            error!("🔴 SYSTEM AUDIO BUFFER OVERFLOW: {} > {} samples, dropping {} samples - THIS CAUSES DISTORTION!",
                  self.system_buffer.len(), self.max_buffer_size,
                  self.system_buffer.len() - self.max_buffer_size);
        }

        // Safety: prevent buffer overflow (keep only last 200ms)
        while self.mic_buffer.len() > self.max_buffer_size {
            self.mic_buffer.pop_front();
        }
        while self.system_buffer.len() > self.max_buffer_size {
            self.system_buffer.pop_front();
        }
    }

    /// A window is cut when both sides hold a full window, so neither is
    /// padded and a short side keeps its samples for its next window. A side
    /// that falls a full window plus the slack behind is starved (it delivers
    /// nothing: WASAPI loopback while output is silent, a mic during a switch)
    /// and is padded so the live side keeps recording.
    fn can_mix(&self) -> bool {
        let mic = self.mic_buffer.len();
        let sys = self.system_buffer.len();
        let window = self.window_size_samples;
        (mic >= window && sys >= window) || mic.max(sys) >= window + self.starve_slack_samples
    }

    fn log_starvation(&mut self, mic_short: bool) {
        let now = std::time::Instant::now();
        if self
            .last_starvation_log
            .is_some_and(|last| now.duration_since(last).as_secs() < 10)
        {
            return;
        }
        self.last_starvation_log = Some(now);
        let (side, own, other) = if mic_short {
            (
                "microphone",
                self.mic_buffer.len(),
                self.system_buffer.len(),
            )
        } else {
            ("system", self.system_buffer.len(), self.mic_buffer.len())
        };
        let behind_ms = other.saturating_sub(own) as f64 * 1000.0 / self.sample_rate as f64;
        info!(
            "🔇 Mixer: {} side delivers nothing ({:.0} ms behind), padding it with silence",
            side, behind_ms
        );
    }

    fn extract_window(&mut self) -> Option<(Vec<f32>, Vec<f32>)> {
        if !self.can_mix() {
            return None;
        }

        // Only a starved side can be short here (see can_mix).
        let mic_short = self.mic_buffer.len() < self.window_size_samples;
        let sys_short = self.system_buffer.len() < self.window_size_samples;
        if mic_short || sys_short {
            self.log_starvation(mic_short);
        }
        self.mic_starved |= mic_short;
        self.system_starved |= sys_short;

        // Extract mic window with zero-padding for incomplete buffers
        // Zero-padding (silence) is preferred over last-sample-hold to prevent artifacts

        // Extract mic window (or pad with zeros if insufficient data)
        let mic_window = if self.mic_buffer.len() >= self.window_size_samples {
            // Enough mic data - drain window
            self.mic_buffer.drain(0..self.window_size_samples).collect()
        } else if !self.mic_buffer.is_empty() {
            // Some mic data but not enough - consume all + pad with zeros
            let available: Vec<f32> = self.mic_buffer.drain(..).collect();
            let mut padded = Vec::with_capacity(self.window_size_samples);
            padded.extend_from_slice(&available);

            // Use zero-padding (silence) to prevent repetition artifacts
            // Zero-padding is inaudible at 48kHz sample rate
            padded.resize(self.window_size_samples, 0.0);
            self.count_mic_padding(self.window_size_samples - available.len());

            padded
        } else {
            // No mic data - return silence
            self.count_mic_padding(self.window_size_samples);
            vec![0.0; self.window_size_samples]
        };

        // Extract system window (or pad with zeros if insufficient data)
        let sys_window = if self.system_buffer.len() >= self.window_size_samples {
            // Enough system data - drain window
            self.system_buffer
                .drain(0..self.window_size_samples)
                .collect()
        } else if !self.system_buffer.is_empty() {
            // Some system data but not enough - consume all + pad with zeros
            let available: Vec<f32> = self.system_buffer.drain(..).collect();
            let mut padded = Vec::with_capacity(self.window_size_samples);
            padded.extend_from_slice(&available);

            // Use zero-padding (silence) to prevent repetition artifacts
            // Zero-padding is inaudible at 48kHz sample rate
            padded.resize(self.window_size_samples, 0.0);

            padded
        } else {
            // No system data - return silence
            vec![0.0; self.window_size_samples]
        };

        Some((mic_window, sys_window))
    }
}

/// Interleave mic and system audio into stereo: [mic₀, sys₀, mic₁, sys₁, ...]
/// Replace mic samples with silence while the call is muted (mic-mute-gate).
/// The length is kept: the mic/sys alignment counts samples.
fn silence_if_muted(device_type: &DeviceType, muted: bool, data: &mut [f32]) {
    if muted && *device_type == DeviceType::Microphone {
        data.fill(0.0);
    }
}

fn interleave_stereo(mic: &[f32], sys: &[f32]) -> Vec<f32> {
    let max_len = mic.len().max(sys.len());
    let mut stereo = Vec::with_capacity(max_len * 2);
    for i in 0..max_len {
        stereo.push(mic.get(i).copied().unwrap_or(0.0));
        stereo.push(sys.get(i).copied().unwrap_or(0.0));
    }
    stereo
}

/// Simplified audio capture without broadcast channels
#[derive(Clone)]
pub struct AudioCapture {
    device: Arc<AudioDevice>,
    state: Arc<RecordingState>,
    sample_rate: u32, // Original device sample rate
    channels: u16,
    chunk_counter: Arc<std::sync::atomic::AtomicU64>,
    device_type: DeviceType,
    recording_sender: Option<mpsc::UnboundedSender<AudioChunk>>,
    needs_resampling: bool, // Flag if resampling is required
    // CRITICAL FIX: Persistent resampler to preserve energy across chunks
    resampler: Arc<std::sync::Mutex<Option<SincFixedIn<f32>>>>,
    // Buffering for variable-size chunks → fixed-size resampler input
    resampler_input_buffer: Arc<std::sync::Mutex<Vec<f32>>>,
    resampler_chunk_size: usize, // Fixed chunk size for resampler (512 samples)
    // Audio enhancement processor (microphone only)
    high_pass_filter: Arc<std::sync::Mutex<Option<HighPassFilter>>>,
    // Note: Using global recording timestamp for synchronization
}

impl AudioCapture {
    pub fn new(
        device: Arc<AudioDevice>,
        state: Arc<RecordingState>,
        sample_rate: u32,
        channels: u16,
        device_type: DeviceType,
        recording_sender: Option<mpsc::UnboundedSender<AudioChunk>>,
    ) -> Self {
        // CRITICAL FIX: Detect if resampling is needed
        // Pipeline expects 48kHz, but Bluetooth devices often report 8kHz, 16kHz, or 44.1kHz
        const TARGET_SAMPLE_RATE: u32 = 48000;
        let needs_resampling = sample_rate != TARGET_SAMPLE_RATE;

        // Detect device kind (Bluetooth vs Wired) for adaptive processing
        // Use reasonable defaults for buffer size (512 samples is typical)
        let device_kind =
            super::device_detection::InputDeviceKind::detect(&device.name, 512, sample_rate);

        if needs_resampling {
            warn!("⚠️ SAMPLE RATE MISMATCH DETECTED ⚠️");
            warn!(
                "🔄 [{:?}] Audio device '{}' ({:?}) reports {} Hz (pipeline expects {} Hz)",
                device_type, device.name, device_kind, sample_rate, TARGET_SAMPLE_RATE
            );
            warn!(
                "🔄 Automatic resampling will be applied: {} Hz → {} Hz",
                sample_rate, TARGET_SAMPLE_RATE
            );

            // Log which resampling strategy will be used
            let ratio = TARGET_SAMPLE_RATE as f64 / sample_rate as f64;
            let strategy = if ratio >= 2.0 {
                "High-quality upsampling (sinc_len=512, Cubic interpolation)"
            } else if ratio >= 1.5 {
                "Moderate upsampling (sinc_len=384, Cubic)"
            } else if ratio > 1.0 {
                "Small upsampling (sinc_len=256, Linear)"
            } else if ratio <= 0.5 {
                "Anti-aliased downsampling (sinc_len=512, Cubic)"
            } else {
                "Moderate downsampling (sinc_len=384, Linear)"
            };
            info!("   Resampling strategy: {}", strategy);
        } else {
            info!(
                "✅ [{:?}] Audio device '{}' ({:?}) uses {} Hz (matches pipeline)",
                device_type, device.name, device_kind, sample_rate
            );
        }

        // Initialize audio enhancement for MICROPHONE ONLY
        // System audio doesn't need enhancement (already clean)
        let high_pass_filter = if matches!(device_type, DeviceType::Microphone) {
            // Initialize high-pass filter (removes rumble below 80 Hz)
            let filter = HighPassFilter::new(TARGET_SAMPLE_RATE, 80.0);
            info!(
                "✅ High-pass filter initialized for microphone '{}' (cutoff: 80 Hz)",
                device.name
            );
            Some(filter)
        } else {
            // System audio: no enhancement needed
            info!(
                "ℹ️ System audio '{}' captured raw (no enhancement)",
                device.name
            );
            None
        };

        // CRITICAL FIX: Initialize persistent resampler to preserve energy across chunks
        // Creating a new resampler per chunk causes energy amplification and incorrect output sizes
        // Use fixed chunk size of 512 samples with buffering for variable-size input
        const RESAMPLER_CHUNK_SIZE: usize = 512;

        let resampler = if needs_resampling {
            let ratio = TARGET_SAMPLE_RATE as f64 / sample_rate as f64;

            // Adaptive parameters based on sample rate ratio (same logic as resample_audio)
            let (sinc_len, interpolation_type, oversampling) = if ratio >= 2.0 {
                (512, SincInterpolationType::Cubic, 512)
            } else if ratio >= 1.5 {
                (384, SincInterpolationType::Cubic, 384)
            } else if ratio > 1.0 {
                (256, SincInterpolationType::Linear, 256)
            } else if ratio <= 0.5 {
                (512, SincInterpolationType::Cubic, 512)
            } else {
                (384, SincInterpolationType::Linear, 384)
            };

            let params = SincInterpolationParameters {
                sinc_len,
                f_cutoff: 0.95,
                interpolation: interpolation_type,
                oversampling_factor: oversampling,
                window: WindowFunction::BlackmanHarris2,
            };

            match SincFixedIn::<f32>::new(
                ratio,
                2.0, // Maximum relative deviation
                params,
                RESAMPLER_CHUNK_SIZE,
                1, // Mono
            ) {
                Ok(resampler) => {
                    info!(
                        "✅ Persistent resampler initialized for '{}' ({}Hz → {}Hz, chunk_size={})",
                        device.name, sample_rate, TARGET_SAMPLE_RATE, RESAMPLER_CHUNK_SIZE
                    );
                    info!("   Buffering enabled for variable-size chunks (e.g., 320, 512, 1024, etc.)");
                    Some(resampler)
                }
                Err(e) => {
                    warn!(
                        "⚠️ Failed to create persistent resampler: {}, will use fallback",
                        e
                    );
                    None
                }
            }
        } else {
            None
        };

        Self {
            device,
            state,
            sample_rate,
            channels,
            chunk_counter: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            device_type,
            recording_sender,
            needs_resampling,
            resampler: Arc::new(std::sync::Mutex::new(resampler)),
            resampler_input_buffer: Arc::new(std::sync::Mutex::new(Vec::with_capacity(
                RESAMPLER_CHUNK_SIZE * 2,
            ))),
            resampler_chunk_size: RESAMPLER_CHUNK_SIZE,
            high_pass_filter: Arc::new(std::sync::Mutex::new(high_pass_filter)),
            // Using global recording time for sync
        }
    }

    /// Process audio data directly from callback
    pub fn process_audio_data(&self, data: &[f32]) {
        // Check if still recording
        if !self.state.is_recording() {
            return;
        }

        // Convert to mono if needed
        let mut mono_data = if self.channels > 1 {
            audio_to_mono(data, self.channels)
        } else {
            data.to_vec()
        };

        // CRITICAL FIX: Resample to 48kHz if device uses different sample rate
        // This fixes Bluetooth devices (like Sony WH-1000XM4) that report 16kHz or 44.1kHz
        // Without this, audio is sped up 3x and VAD fails
        //
        // IMPORTANT: Uses PERSISTENT resampler with BUFFERING to preserve energy across chunks
        // Creating a new resampler per chunk causes energy amplification (173.5% RMS)
        // Buffering handles variable chunk sizes (320, 512, 1024, etc.) by accumulating to fixed 512-sample chunks
        const TARGET_SAMPLE_RATE: u32 = 48000;
        if self.needs_resampling {
            let before_len = mono_data.len();
            let before_rms = if !mono_data.is_empty() {
                (mono_data.iter().map(|&x| x * x).sum::<f32>() / mono_data.len() as f32).sqrt()
            } else {
                0.0
            };

            // Use persistent resampler with buffering to handle variable chunk sizes
            let mut resampled_output = Vec::new();
            let mut used_persistent_resampler = false;

            if let Ok(mut buffer_lock) = self.resampler_input_buffer.lock() {
                // Add new samples to buffer
                buffer_lock.extend_from_slice(&mono_data);

                // Process complete chunks through the resampler
                if let Ok(mut resampler_lock) = self.resampler.lock() {
                    if let Some(ref mut resampler) = *resampler_lock {
                        used_persistent_resampler = true;

                        // Process as many complete chunks as we have
                        while buffer_lock.len() >= self.resampler_chunk_size {
                            // Extract exactly chunk_size samples
                            let chunk: Vec<f32> =
                                buffer_lock.drain(0..self.resampler_chunk_size).collect();

                            // Rubato expects input as Vec<Vec<f32>> (one Vec per channel)
                            let waves_in = vec![chunk];

                            match resampler.process(&waves_in, None) {
                                Ok(mut waves_out) => {
                                    if let Some(output) = waves_out.pop() {
                                        resampled_output.extend_from_slice(&output);
                                    }
                                }
                                Err(e) => {
                                    warn!("⚠️ Persistent resampler processing failed: {}", e);
                                    used_persistent_resampler = false;
                                    break;
                                }
                            }
                        }
                        // Remaining samples in buffer will be processed in next iteration
                    }
                }
            }

            // CRITICAL: Only update mono_data if we got output from persistent resampler
            // If buffer is accumulating (< 512 samples), skip this chunk - data is safely buffered
            // and will be processed in next iteration with proper resampling
            let has_resampled_output = !resampled_output.is_empty();

            if has_resampled_output {
                mono_data = resampled_output;
            } else if !used_persistent_resampler {
                // Only fallback if persistent resampler is not available at all
                mono_data = super::audio_processing::resample_audio(
                    &mono_data,
                    self.sample_rate,
                    TARGET_SAMPLE_RATE,
                );
            } else {
                // Buffering: samples are accumulating in buffer, waiting for 512-sample chunk
                // Don't send partial/unprocessed data - return early
                // Audio is NOT lost - it's in the buffer and will be processed next iteration
                return;
            }

            // Log resampling only occasionally to avoid spam
            let chunk_id = self.chunk_counter.load(std::sync::atomic::Ordering::SeqCst);
            if chunk_id % 100 == 0 && has_resampled_output {
                let after_len = mono_data.len();
                let after_rms = if !mono_data.is_empty() {
                    (mono_data.iter().map(|&x| x * x).sum::<f32>() / mono_data.len() as f32).sqrt()
                } else {
                    0.0
                };
                let ratio = TARGET_SAMPLE_RATE as f64 / self.sample_rate as f64;
                let rms_preservation = if before_rms > 0.0 {
                    (after_rms / before_rms) * 100.0
                } else {
                    100.0
                };

                let buffer_size = if let Ok(buf) = self.resampler_input_buffer.lock() {
                    buf.len()
                } else {
                    0
                };

                info!(
                    "🔄 [{:?}] Persistent buffered resampler: {}Hz → {}Hz (ratio: {:.2}x)",
                    self.device_type, self.sample_rate, TARGET_SAMPLE_RATE, ratio
                );
                info!(
                    "   Chunk {}: {} → {} samples, RMS preservation: {:.1}%, buffer: {}",
                    chunk_id, before_len, after_len, rms_preservation, buffer_size
                );
            }
        }

        // AUDIO ENHANCEMENT PIPELINE (Microphone Only)
        // High-pass filter only; no noise suppression and no automatic gain.
        // The mic signal stays at unity gain so quiet/non-speech content is
        // never amplified toward a loudness target
        if matches!(self.device_type, DeviceType::Microphone) {
            // Apply high-pass filter to remove low-frequency rumble (< 80 Hz)
            if let Ok(mut hpf_lock) = self.high_pass_filter.lock() {
                if let Some(ref mut filter) = *hpf_lock {
                    mono_data = filter.process(&mono_data);
                }
            }
        }

        // Create audio chunk with stream-specific timestamp (get ID first for logging)
        let chunk_id = self
            .chunk_counter
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

        // RAW AUDIO: No gain applied here - will be applied AFTER mixing
        // This prevents amplifying system audio bleed-through in the microphone

        // DIAGNOSTIC: Log audio levels for debugging (especially mic issues)
        // if chunk_id % 100 == 0 && !mono_data.is_empty() {
        //     let raw_rms = (mono_data.iter().map(|&x| x * x).sum::<f32>() / mono_data.len() as f32).sqrt();
        //     let raw_peak = mono_data.iter().map(|&x| x.abs()).fold(0.0f32, f32::max);

        //         info!("🎙️ [{:?}] Chunk {} - Raw: RMS={:.6}, Peak={:.6}",
        //               self.device_type, chunk_id, raw_rms, raw_peak);

        //     // Warn if microphone is completely silent
        //     if matches!(self.device_type, DeviceType::Microphone) && raw_rms == 0.0 && raw_peak == 0.0 {
        //         warn!("⚠️ Microphone producing ZERO audio - check permissions or hardware!");
        //     }
        // }
        // else if chunk_id % 100 == 0 && matches!(self.device_type, DeviceType::System) {
        //     let raw_rms = (mono_data.iter().map(|&x| x * x).sum::<f32>() / mono_data.len() as f32).sqrt();
        //     let raw_peak = mono_data.iter().map(|&x| x.abs()).fold(0.0f32, f32::max);
        //     info!("🔊 [{:?}] Chunk {} - Raw: RMS={:.6}, Peak={:.6}",
        //       self.device_type, chunk_id, raw_rms, raw_peak);

        //     // Warn if system audio is completely silent
        //     if raw_rms == 0.0 && raw_peak == 0.0 {
        //         warn!("⚠️ System audio producing ZERO audio - check permissions or hardware!");
        //     }
        // }

        // Use global recording timestamp for proper synchronization
        let timestamp = self.state.get_recording_duration().unwrap_or(0.0);

        // RAW AUDIO CHUNK: No gain applied - will be mixed and gained downstream
        // Use 48kHz if we resampled, otherwise use original rate
        // Interleave into stereo: mic on left channel, system on right channel
        let audio_chunk = AudioChunk {
            data: mono_data,
            sample_rate: if self.needs_resampling {
                48000
            } else {
                self.sample_rate
            },
            timestamp,
            chunk_id,
            device_type: self.device_type.clone(),
            channels: 1,
        };

        // NOTE: Raw audio is NOT sent to recording saver to prevent echo
        // Only the mixed audio (from AudioPipeline) is saved to file (see pipeline.rs:726-736)
        // This ensures we only record once: mic + system properly mixed
        // Individual raw streams go only to the transcription pipeline below

        // Send to processing pipeline for transcription
        if let Err(e) = self.state.send_audio_chunk(audio_chunk) {
            // Check if this is the "pipeline not ready" error
            if e.to_string().contains("Audio pipeline not ready") {
                // This is expected during initialization, just log it as debug
                debug!("Audio pipeline not ready yet, skipping chunk {}", chunk_id);
                return;
            }

            warn!("Failed to send audio chunk: {}", e);
            // More specific error handling based on failure reason
            let error = if e.to_string().contains("channel closed") {
                AudioError::ChannelClosed
            } else if e.to_string().contains("full") {
                AudioError::BufferOverflow
            } else {
                AudioError::ProcessingFailed
            };
            self.state.report_error(error);
        } else {
            debug!("Sent audio chunk {} ({} samples)", chunk_id, data.len());
        }
    }

    /// Handle stream errors with enhanced disconnect detection
    pub fn handle_stream_error(&self, error: cpal::StreamError) {
        error!("Audio stream error for {}: {}", self.device.name, error);

        let error_str = error.to_string().to_lowercase();

        // Enhanced error detection for device disconnection
        let audio_error = if error_str.contains("device is no longer available")
            || error_str.contains("device not found")
            || error_str.contains("device disconnected")
            || error_str.contains("no such device")
            || error_str.contains("device unavailable")
            || error_str.contains("device removed")
        {
            warn!("🔌 Device disconnect detected for: {}", self.device.name);
            AudioError::DeviceDisconnected
        } else if error_str.contains("permission") || error_str.contains("access denied") {
            AudioError::PermissionDenied
        } else if error_str.contains("channel closed") {
            AudioError::ChannelClosed
        } else if error_str.contains("stream") && error_str.contains("failed") {
            AudioError::StreamFailed
        } else {
            warn!("Unknown audio error: {}", error);
            AudioError::StreamFailed
        };

        self.state.report_error(audio_error);
    }
}

/// VAD-driven audio processing pipeline
/// Uses Voice Activity Detection to segment speech in real-time and send only speech to Whisper
pub struct AudioPipeline {
    receiver: mpsc::Receiver<AudioChunk>,
    transcription_sender: mpsc::Sender<AudioChunk>,
    embedding_sender: Option<mpsc::Sender<AudioChunk>>,
    state: Arc<RecordingState>,
    vad_processor_mic: ContinuousVadProcessor,
    vad_processor_sys: ContinuousVadProcessor,
    sample_rate: u32,
    chunk_id_counter: u64,
    // Performance optimization: reduce logging frequency
    last_summary_time: std::time::Instant,
    processed_chunks: u64,
    // Smart batching for audio metrics
    metrics_batcher: Option<AudioMetricsBatcher>,
    // Ring buffer for synchronized audio interleaving
    ring_buffer: AudioMixerRingBuffer,
    // Live telemetry: published buffer fills and voice-activity activity
    // (online-diarization-telemetry). None only if telemetry is not installed.
    telemetry: Option<Arc<super::telemetry::PipelineTelemetry>>,
    // Recording sender for stereo interleaved audio
    recording_sender_for_mixed: Option<mpsc::Sender<AudioChunk>>,
    // Throttle: only surface the first saver-delivery failure per run so a dead
    // channel is reported without spamming the recording error surface.
    recording_save_failure_reported: bool,
    // Per-source mono accumulation buffers for window-batched VAD dispatch
    vad_buffer_mic: Vec<f32>,
    vad_buffer_sys: Vec<f32>,
    vad_dispatch_threshold_samples: usize,
    // Segment accumulation buffers for merge-before-transcribe
    vad_pending_mic: Vec<SpeechSegment>,
    vad_pending_sys: Vec<SpeechSegment>,
    // Off only in tests that replay the earlier rule (dispatch when the next
    // segment arrives) to compare chunk contents.
    #[cfg(test)]
    dispatch_on_silence: bool,
    live_vad_config: VadConfig,
    // Real-time anchoring for live transcription timestamps. VAD segments are
    // timestamped in the per-source sample domain; a stream that starts late or
    // delivers nothing during silent periods (e.g. WASAPI loopback) shifts every
    // later segment into the past. These anchors map the VAD counter domain (ms)
    // to recording-relative seconds using the chunk capture timestamps, so
    // transcription timestamps stay aligned with the audio file.
    vad_mic_buffer_real_base: Option<f64>,
    vad_sys_buffer_real_base: Option<f64>,
    vad_mic_anchors: Vec<(f64, f64)>,
    vad_sys_anchors: Vec<(f64, f64)>,
    // Mic switch continuity (mic-disconnect-recovery D7): the timestamp of the
    // latest mic chunk, and the start of an open mic gap (set by the
    // discontinuity marker, closed by the first chunk from the new mic).
    last_mic_chunk_end: Option<f64>,
    mic_gap_start: Option<f64>,
}

/// Remap VAD sample-domain segment timestamps (per-source counter ms) to
/// recording-relative seconds using per-dispatch real-time anchors.
/// `anchors` maps VAD counter ms -> real recording seconds at the start of each
/// dispatched buffer; empty anchors leave the segment unchanged.
fn remap_segment_times_to_real(anchors: &[(f64, f64)], segments: &mut [SpeechSegment]) {
    for seg in segments.iter_mut() {
        if let Some(shift_ms) = anchor_shift_ms(anchors, seg.start_timestamp_ms) {
            seg.start_timestamp_ms = (seg.start_timestamp_ms + shift_ms).max(0.0);
            seg.end_timestamp_ms = (seg.end_timestamp_ms + shift_ms).max(0.0);
        }
    }
}

/// Shift (ms) from VAD-counter time to recording time at `counter_ms`: that of
/// the latest anchor at or before it; None without one.
fn anchor_shift_ms(anchors: &[(f64, f64)], counter_ms: f64) -> Option<f64> {
    let idx = anchors.partition_point(|(anchor_ms, _)| *anchor_ms <= counter_ms);
    (idx > 0).then(|| {
        let (anchor_ms, real_sec) = anchors[idx - 1];
        (real_sec - anchor_ms / 1000.0) * 1000.0
    })
}

/// How far a later anchor's shift can fall below the current one: the samples
/// the VAD holds back between frames, at most one 512-sample frame at 16 kHz.
const ANCHOR_JITTER_MS: f64 = 32.0;

/// The smallest gap (recording ms) between the pending tail and any speech
/// that could still join it: the start of the speech in progress, or, when the
/// channel is silent, the earliest start speech beginning now could get.
fn silence_gap_ms(tail_ms: f64, speech_start_ms: Option<f64>, earliest_start_ms: f64) -> f64 {
    speech_start_ms.unwrap_or(earliest_start_ms) - tail_ms
}

impl AudioPipeline {
    #[allow(clippy::too_many_arguments)] // 10 params; a params struct would change every call site; no owning change yet
    pub fn new(
        receiver: mpsc::Receiver<AudioChunk>,
        transcription_sender: mpsc::Sender<AudioChunk>,
        embedding_sender: Option<mpsc::Sender<AudioChunk>>,
        state: Arc<RecordingState>,
        target_chunk_duration_ms: u32,
        sample_rate: u32,
        mic_device_name: String,
        mic_device_kind: super::device_detection::InputDeviceKind,
        system_device_name: String,
        system_device_kind: super::device_detection::InputDeviceKind,
    ) -> Result<Self> {
        // Log device characteristics for adaptive buffering
        info!("🎛️ AudioPipeline initializing with device characteristics:");
        info!(
            "   Mic: '{}' ({:?}) - Buffer: {:?}",
            mic_device_name,
            mic_device_kind,
            mic_device_kind.buffer_timeout()
        );
        info!(
            "   System: '{}' ({:?}) - Buffer: {:?}",
            system_device_name,
            system_device_kind,
            system_device_kind.buffer_timeout()
        );

        // Device kind information can be used for adaptive buffering in the future
        // For now, we log it for monitoring and potential optimization
        let _ = (
            mic_device_name,
            mic_device_kind,
            system_device_name,
            system_device_kind,
        );

        // Create VAD processors with balanced redemption time for speech accumulation
        // The VAD processor handles 48kHz->16kHz resampling internally
        // Two independent instances: one for mic, one for system audio
        let vad_config = super::vad::VadConfig::live();

        let vad_processor_mic = match ContinuousVadProcessor::new(sample_rate, vad_config.clone()) {
            Ok(processor) => {
                info!("VAD Mic processor created");
                processor
            }
            Err(e) => {
                error!("Failed to create VAD processor for mic: {}", e);
                return Err(anyhow::anyhow!(
                    "Failed to initialize voice activity detection for microphone: {e}"
                ));
            }
        };

        let vad_config_clone = vad_config.clone();
        let vad_processor_sys = match ContinuousVadProcessor::new(sample_rate, vad_config) {
            Ok(processor) => {
                info!("VAD Sys processor created");
                processor
            }
            Err(e) => {
                error!("Failed to create VAD processor for system audio: {}", e);
                return Err(anyhow::anyhow!(
                    "Failed to initialize voice activity detection for system audio: {e}"
                ));
            }
        };

        // Initialize ring buffer for synchronized audio interleaving
        let ring_buffer = AudioMixerRingBuffer::new(sample_rate);

        // Window-batched VAD dispatch: accumulate samples until threshold
        // 200ms at 48kHz = 9600 samples (reduces VAD call rate from ~100/sec to ~5/sec)
        let vad_dispatch_threshold_samples = (sample_rate as f32 * 0.2) as usize;

        // Note: target_chunk_duration_ms is ignored - VAD controls segmentation now
        let _ = target_chunk_duration_ms;

        // Live telemetry for this session. Thresholds come from the same
        // constants that drive the operations they gate, so the reported fill
        // always matches what actually fires.
        let telemetry = super::telemetry::install_pipeline(sample_rate);
        for channel in [
            telemetry.channel(&DeviceType::Microphone),
            telemetry.channel(&DeviceType::System),
        ] {
            channel
                .vad_dispatch
                .set_threshold(vad_dispatch_threshold_samples as u64);
            channel
                .mix
                .set_threshold(ring_buffer.window_size_samples as u64);
            channel.set_pending_triggers(500, 25_000);
        }

        Ok(Self {
            receiver,
            transcription_sender,
            embedding_sender,
            state,
            vad_processor_mic,
            vad_processor_sys,
            sample_rate,
            chunk_id_counter: 0,
            // Performance optimization: reduce logging frequency
            last_summary_time: std::time::Instant::now(),
            processed_chunks: 0,
            // Initialize metrics batcher for smart batching
            metrics_batcher: Some(AudioMetricsBatcher::new()),
            // Initialize ring buffer
            ring_buffer,
            telemetry: Some(telemetry),
            recording_sender_for_mixed: None, // Will be set by manager
            recording_save_failure_reported: false,
            // Initialize VAD accumulation buffers
            vad_buffer_mic: Vec::with_capacity(vad_dispatch_threshold_samples * 2),
            vad_buffer_sys: Vec::with_capacity(vad_dispatch_threshold_samples * 2),
            vad_dispatch_threshold_samples,
            vad_pending_mic: Vec::new(),
            vad_pending_sys: Vec::new(),
            #[cfg(test)]
            dispatch_on_silence: true,
            live_vad_config: vad_config_clone,
            vad_mic_buffer_real_base: None,
            vad_sys_buffer_real_base: None,
            vad_mic_anchors: Vec::new(),
            vad_sys_anchors: Vec::new(),
            last_mic_chunk_end: None,
            mic_gap_start: None,
        })
    }

    /// Publish one channel's live telemetry: the fills of the buffers that gate
    /// this channel's operations, and its voice-activity activity. Called once
    /// per audio chunk; touches only atomics.
    fn publish_channel_telemetry(&self, device_type: &DeviceType) {
        let Some(telemetry) = self.telemetry.as_deref() else {
            return;
        };
        let channel = telemetry.channel(device_type);

        let (dispatch_fill, vad, pending, mix_fill) = match device_type {
            DeviceType::Microphone => (
                self.vad_buffer_mic.len(),
                &self.vad_processor_mic,
                &self.vad_pending_mic,
                self.ring_buffer.mic_buffer.len(),
            ),
            DeviceType::System => (
                self.vad_buffer_sys.len(),
                &self.vad_processor_sys,
                &self.vad_pending_sys,
                self.ring_buffer.system_buffer.len(),
            ),
        };

        channel.vad_dispatch.set_fill(dispatch_fill as u64);
        channel.set_vad_frames(
            super::telemetry::PipelineTelemetry::frames_from_processed_ms(vad.processed_ms()),
        );
        channel.set_vad_speaking(vad.is_in_speech());
        channel.set_pending(
            pending.len() as u64,
            pending
                .iter()
                .map(|segment| {
                    (segment.end_timestamp_ms - segment.start_timestamp_ms).max(0.0) as u64
                })
                .sum(),
        );
        // Silence only counts while nothing is being said: speech in progress
        // either joins the pending speech or has already triggered its flush.
        let silence_ms = if vad.is_in_speech() {
            0.0
        } else {
            self.pending_silence_gap_ms(device_type).unwrap_or(0.0).max(0.0)
        };
        channel.set_pending_progress(vad.current_speech_ms() as u64, silence_ms as u64);
        channel.mix.set_fill(mix_fill as u64);
    }

    /// Merge accumulated VAD segments and dispatch to transcription.
    /// Segments with gap < 500ms are merged into coherent chunks.
    fn flush_pending_segments(&mut self, device_type: DeviceType) {
        let pending = match device_type {
            DeviceType::Microphone => &mut self.vad_pending_mic,
            DeviceType::System => &mut self.vad_pending_sys,
        };
        if pending.is_empty() {
            return;
        }

        let merged = merge_segments(pending, 500.0, 25 * 16000);
        for segment in merged {
            if segment.samples.len() < self.live_vad_config.min_segment_samples {
                continue;
            }
            info!(
                "📤 Sending merged segment [{:?}]: {:.0}ms, {} samples",
                device_type,
                segment.end_timestamp_ms - segment.start_timestamp_ms,
                segment.samples.len()
            );

            let transcription_chunk = AudioChunk {
                data: segment.samples,
                sample_rate: 16000,
                timestamp: segment.start_timestamp_ms / 1000.0,
                chunk_id: self.chunk_id_counter,
                device_type: device_type.clone(),
                channels: 1,
            };

            match self.transcription_sender.try_send(transcription_chunk.clone()) {
                Ok(()) => {
                    self.chunk_id_counter += 1;
                    if let Some(ref embedding_sender) = self.embedding_sender {
                        match embedding_sender.try_send(transcription_chunk) {
                            Ok(()) => {
                                // Live status: count the block in the
                                // diarization queue now that it is actually
                                // enqueued (not on a dropped/failed send).
                                crate::audio::online_diarization::record_block_enqueued();
                            }
                            Err(mpsc::error::TrySendError::Full(_)) => {
                                warn!("embedding_sender channel full (32 capacity); dropping segment");
                            }
                            Err(mpsc::error::TrySendError::Closed(_)) => {
                                debug!("Failed to send segment to embedding channel: closed");
                            }
                        }
                    }
                }
                Err(mpsc::error::TrySendError::Full(_)) => {
                    warn!("transcription_sender channel full (32 capacity); dropping merged segment");
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    warn!("Failed to send merged segment: channel closed");
                }
            }
        }
        pending.clear();
    }

    /// Dispatch a channel's pending speech once no speech can join it any more:
    /// new speech has started >= 500 ms after the pending tail, or the channel
    /// has been silent long enough that speech starting now, with its
    /// pre-speech padding, would still begin >= 500 ms after the tail. The same
    /// 500 ms gap rule groups segments either way, so chunk contents do not
    /// change; only the speech no longer waits for the next segment to end.
    fn flush_pending_on_silence(&mut self, device_type: DeviceType) {
        #[cfg(test)]
        if !self.dispatch_on_silence {
            return;
        }
        if let Some(gap_ms) = self.pending_silence_gap_ms(&device_type) {
            if gap_ms >= 500.0 {
                self.flush_pending_segments(device_type);
            }
        }
    }

    /// `silence_gap_ms` for a channel, in recording time, the clock the gap
    /// rule compares segments in; None when nothing is pending. Speech that
    /// begins now starts `pre_pad_ms` before the current position at the
    /// earliest, and a later anchor may shift it back by up to one VAD frame.
    fn pending_silence_gap_ms(&self, device_type: &DeviceType) -> Option<f64> {
        let (vad, pending, anchors) = match device_type {
            DeviceType::Microphone => {
                (&self.vad_processor_mic, &self.vad_pending_mic, &self.vad_mic_anchors)
            }
            DeviceType::System => {
                (&self.vad_processor_sys, &self.vad_pending_sys, &self.vad_sys_anchors)
            }
        };
        let tail = pending.last()?.end_timestamp_ms;
        let to_recording =
            |counter_ms: f64| (counter_ms + anchor_shift_ms(anchors, counter_ms).unwrap_or(0.0)).max(0.0);
        let speech_start = vad.current_speech_start_ms().map(to_recording);
        let earliest = to_recording(vad.processed_ms() - self.live_vad_config.pre_pad_ms as f64)
            - ANCHOR_JITTER_MS;
        Some(silence_gap_ms(tail, speech_start, earliest))
    }

    /// Run the VAD-driven audio processing pipeline
    pub async fn run(mut self) -> Result<()> {
        info!("VAD-driven audio pipeline started - segments sent in real-time based on speech detection");

        // CRITICAL FIX: Continue processing until channel is closed, not based on recording state
        // This ensures ALL chunks are processed during shutdown, fixing premature meeting completion
        // Previous bug: Loop checked `while self.state.is_recording()` which caused early exit when
        // stop_recording() was called, losing flush signals and remaining chunks in the pipeline
        loop {
            // Receive audio chunks with timeout
            match tokio::time::timeout(
                std::time::Duration::from_millis(50), // Shorter timeout for responsiveness
                self.receiver.recv(),
            )
            .await
            {
                Ok(Some(mut chunk)) => {
                    // Mic switch: the old mic stream was detached. Close its
                    // speech and open a gap (before the flush range check).
                    if chunk.chunk_id == MIC_DISCONTINUITY_CHUNK_ID {
                        self.handle_mic_discontinuity(chunk.timestamp);
                        continue;
                    }

                    // PERFORMANCE: Check for flush signal (special chunk with ID >= u64::MAX - 10)
                    // Multiple flush signals may be sent to ensure processing
                    if chunk.chunk_id >= u64::MAX - 10 {
                        info!(
                            "📥 Received FLUSH signal #{} - flushing VAD processor",
                            u64::MAX - chunk.chunk_id
                        );
                        self.flush_remaining_audio()?;
                        // Continue processing to handle any remaining chunks
                        continue;
                    }

                    // PERFORMANCE OPTIMIZATION: Eliminate per-chunk logging overhead
                    // Logging in hot paths causes severe performance degradation
                    self.processed_chunks += 1;

                    // Smart batching: collect metrics instead of logging every chunk
                    if let Some(ref batcher) = self.metrics_batcher {
                        let avg_level = chunk.data.iter().map(|&x| x.abs()).sum::<f32>()
                            / chunk.data.len() as f32;
                        let duration_ms =
                            chunk.data.len() as f64 / chunk.sample_rate as f64 * 1000.0;

                        batch_audio_metric!(
                            Some(batcher),
                            chunk.chunk_id,
                            chunk.data.len(),
                            duration_ms,
                            avg_level
                        );
                    }

                    // CRITICAL: Log summary only every 200 chunks OR every 60 seconds (99.5% reduction)
                    // This eliminates I/O overhead in the audio processing hot path
                    // Use performance-optimized debug macro that compiles to nothing in release builds
                    if self.processed_chunks % 200 == 0
                        || self.last_summary_time.elapsed().as_secs() >= 60
                    {
                        perf_debug!(
                            "Pipeline processed {} chunks, current chunk: {} ({} samples)",
                            self.processed_chunks,
                            chunk.chunk_id,
                            chunk.data.len()
                        );
                        self.last_summary_time = std::time::Instant::now();
                    }

                    // A side that delivered nothing lines up with the other
                    // side's tail first; the mic gap fill below then only
                    // covers time no window was cut for.
                    self.ring_buffer
                        .align_resumed(&chunk.device_type, chunk.data.len());

                    if chunk.device_type == DeviceType::Microphone {
                        // First chunk from a replacement mic: fill the gap
                        // so the saved mic track stays on the timeline.
                        self.close_mic_gap(&chunk);
                        self.last_mic_chunk_end = Some(chunk.timestamp);
                    }

                    // STEP 0.5: live input level for the status lines, measured
                    // on the captured samples before the call mute gate, so the
                    // MIC bar still shows talking while muted (mic-mute-gate D3).
                    if let Some(telemetry) = self.telemetry.as_deref() {
                        telemetry
                            .channel(&chunk.device_type)
                            .set_level(&chunk.data);
                    }

                    // STEP 0.6: call mute gate. Silence keeps the sample count,
                    // so VAD, recording and diarization see a muted mic as quiet.
                    silence_if_muted(
                        &chunk.device_type,
                        crate::audio::meeting_ui::call_mute::is_muted(),
                        &mut chunk.data,
                    );

                    // STEP 1: Accumulate mono audio into per-source VAD buffer
                    let (vad_buffer, real_base) = match chunk.device_type {
                        DeviceType::Microphone => {
                            (&mut self.vad_buffer_mic, &mut self.vad_mic_buffer_real_base)
                        }
                        DeviceType::System => {
                            (&mut self.vad_buffer_sys, &mut self.vad_sys_buffer_real_base)
                        }
                    };
                    if vad_buffer.is_empty() {
                        // The oldest sample of a fresh buffer anchors the source's
                        // VAD counter timeline to real recording time.
                        *real_base = Some(chunk.timestamp);
                    }
                    vad_buffer.extend_from_slice(&chunk.data);

                    // STEP 2: Dispatch to VAD only when buffer reaches threshold (window-batched)
                    let threshold = self.vad_dispatch_threshold_samples;
                    let should_dispatch = match chunk.device_type {
                        DeviceType::Microphone => self.vad_buffer_mic.len() >= threshold,
                        DeviceType::System => self.vad_buffer_sys.len() >= threshold,
                    };

                    if should_dispatch {
                        let (vad, buffer) = match chunk.device_type {
                            DeviceType::Microphone => {
                                (&mut self.vad_processor_mic, &mut self.vad_buffer_mic)
                            }
                            DeviceType::System => {
                                (&mut self.vad_processor_sys, &mut self.vad_buffer_sys)
                            }
                        };

                        // Take accumulated samples and clear buffer
                        let counter_base_ms = vad.processed_ms();
                        let accumulated: Vec<f32> = std::mem::take(buffer);

                        // Record the real-time anchor for this dispatch batch
                        {
                            let (base_ref, anchors) = match chunk.device_type {
                                DeviceType::Microphone => (
                                    &mut self.vad_mic_buffer_real_base,
                                    &mut self.vad_mic_anchors,
                                ),
                                DeviceType::System => (
                                    &mut self.vad_sys_buffer_real_base,
                                    &mut self.vad_sys_anchors,
                                ),
                            };
                            if let Some(real_base) = base_ref.take() {
                                anchors.push((counter_base_ms, real_base));
                            }
                        }

                        match vad.process_audio(&accumulated) {
                            Ok(mut speech_segments) => {
                                // Convert sample-domain times to recording-relative
                                // seconds so transcription stays aligned to the audio.
                                let anchors = match chunk.device_type {
                                    DeviceType::Microphone => &self.vad_mic_anchors,
                                    DeviceType::System => &self.vad_sys_anchors,
                                };
                                remap_segment_times_to_real(anchors, &mut speech_segments);

                                let pending_ref = match chunk.device_type {
                                    DeviceType::Microphone => &mut self.vad_pending_mic,
                                    DeviceType::System => &mut self.vad_pending_sys,
                                };

                                // Check if any new segment is distant from the accumulated tail
                                let should_flush = speech_segments
                                    .first()
                                    .and_then(|first| {
                                        pending_ref.last().map(|last| {
                                            (first.start_timestamp_ms - last.end_timestamp_ms)
                                                >= 500.0
                                        })
                                    })
                                    .unwrap_or(false);

                                if should_flush {
                                    drop(pending_ref); // release borrow before calling flush
                                    self.flush_pending_segments(chunk.device_type.clone());
                                }

                                // Re-borrow after flush to extend
                                let pending_ref = match chunk.device_type {
                                    DeviceType::Microphone => &mut self.vad_pending_mic,
                                    DeviceType::System => &mut self.vad_pending_sys,
                                };
                                pending_ref.extend(speech_segments);

                                // Flush if accumulated duration would exceed 25s when merged
                                let pending_ref = match chunk.device_type {
                                    DeviceType::Microphone => &self.vad_pending_mic,
                                    DeviceType::System => &self.vad_pending_sys,
                                };
                                let total_duration_ms: f64 = pending_ref
                                    .iter()
                                    .map(|s| s.end_timestamp_ms - s.start_timestamp_ms)
                                    .sum();
                                if total_duration_ms > 25_000.0 {
                                    self.flush_pending_segments(chunk.device_type.clone());
                                }

                                self.flush_pending_on_silence(chunk.device_type.clone());
                            }
                            Err(e) => {
                                warn!("⚠️ VAD error: {}", e);
                            }
                        }
                    }

                    // STEP 2: Add mono audio to ring buffer for recording (move, no clone)
                    self.ring_buffer
                        .add_samples(chunk.device_type.clone(), chunk.data);

                    // STEP 2.5: publish this channel's live telemetry (fills and
                    // voice-activity activity) for the status lines.
                    self.publish_channel_telemetry(&chunk.device_type);

                    // STEP 3: Interleave stereo from ring buffer for recording
                    self.emit_ready_windows(chunk.timestamp);
                }
                Ok(None) => {
                    info!(
                        "Audio pipeline: sender closed after processing {} chunks",
                        self.processed_chunks
                    );
                    break;
                }
                Err(_) => {
                    // Timeout - just continue, VAD handles all segmentation
                    continue;
                }
            }
        }

        // Save the audio still in the ring buffer (less than a full window)
        self.emit_ring_buffer_tail();

        // Flush any remaining VAD segments
        self.flush_remaining_audio()?;

        info!("VAD-driven audio pipeline ended");
        Ok(())
    }

    /// Interleave every ready ring-buffer window into stereo (L = mic,
    /// R = system) and send it to the recording saver.
    fn emit_ready_windows(&mut self, timestamp: f64) {
        while let Some((mic_window, sys_window)) = self.ring_buffer.extract_window() {
            self.send_recording_window(&mic_window, &sys_window, timestamp);
        }
    }

    /// At pipeline end, send what is left in the ring buffer as one final
    /// chunk as long as the longer side (the shorter one is padded with
    /// silence), so the last fraction of a second is saved too.
    fn emit_ring_buffer_tail(&mut self) {
        let mic: Vec<f32> = self.ring_buffer.mic_buffer.drain(..).collect();
        let sys: Vec<f32> = self.ring_buffer.system_buffer.drain(..).collect();
        if mic.is_empty() && sys.is_empty() {
            return;
        }
        let timestamp = self.state.get_recording_duration().unwrap_or(0.0);
        self.send_recording_window(&mic, &sys, timestamp);
    }

    fn send_recording_window(&mut self, mic_window: &[f32], sys_window: &[f32], timestamp: f64) {
        if let Some(ref sender) = self.recording_sender_for_mixed {
            let stereo = interleave_stereo(mic_window, sys_window);
            let recording_chunk = AudioChunk {
                data: stereo,
                sample_rate: self.sample_rate,
                timestamp,
                chunk_id: self.chunk_id_counter,
                device_type: DeviceType::Microphone,
                channels: 2,
            };
            match sender.try_send(recording_chunk) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(chunk)) => {
                    // Bounded channel at capacity: drop and
                    // log rather than grow memory
                    // unboundedly while the saver stalls.
                    warn!(
                        "recording saver channel full (128 capacity); dropping chunk {}",
                        chunk.chunk_id
                    );
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    // The saver channel is closed/unavailable.
                    // Log and surface (throttled) instead of
                    // silently discarding the recording chunk.
                    warn!("Failed to deliver recording chunk to saver (channel closed/unavailable) - audio may be lost");
                    if !self.recording_save_failure_reported {
                        self.recording_save_failure_reported = true;
                        self.state.report_error(AudioError::SaveUnavailable);
                    }
                }
            }
        }
    }

    /// The old mic stream was detached for a switch: end its speech now, so
    /// it is never merged with the new mic's, and open a gap that the first
    /// chunk from the new mic closes. A second marker keeps the gap start.
    fn handle_mic_discontinuity(&mut self, marker_timestamp: f64) {
        info!("[HOT_SWAP] mic discontinuity: closing mic speech");
        self.flush_channel(DeviceType::Microphone);
        if self.mic_gap_start.is_none() {
            self.mic_gap_start = Some(self.last_mic_chunk_end.unwrap_or(marker_timestamp));
            self.ring_buffer.begin_mic_gap();
        }
    }

    /// Close an open mic gap at the first chunk from the new mic: add the
    /// silence the ring buffer has not already padded (window by window, so
    /// the ring buffer never overflows), then let the chunk process normally.
    fn close_mic_gap(&mut self, chunk: &AudioChunk) {
        let Some(gap_start) = self.mic_gap_start.take() else {
            return;
        };
        let chunk_secs = if chunk.sample_rate > 0 {
            chunk.data.len() as f64 / chunk.sample_rate as f64
        } else {
            0.0
        };
        let first_chunk_start = chunk.timestamp - chunk_secs;
        let padded = self.ring_buffer.take_mic_gap_padding();
        let fill = mic_gap_fill_samples(
            gap_start,
            first_chunk_start,
            padded,
            self.sample_rate,
            MIC_GAP_FILL_CAP_SECS,
            self.ring_buffer.window_size_samples,
        );
        info!(
            "[HOT_SWAP] mic gap: {:.2}s, padded {}, filled {} samples",
            first_chunk_start - gap_start,
            padded,
            fill
        );

        let step = self.ring_buffer.window_size_samples.max(1);
        let mut remaining = fill;
        while remaining > 0 {
            let n = remaining.min(step);
            self.ring_buffer
                .add_samples(DeviceType::Microphone, vec![0.0; n]);
            self.emit_ready_windows(chunk.timestamp);
            remaining -= n;
        }
    }

    fn flush_remaining_audio(&mut self) -> Result<()> {
        info!(
            "Flushing remaining audio from pipeline (processed {} chunks)",
            self.processed_chunks
        );

        self.flush_channel(DeviceType::Microphone);
        self.flush_channel(DeviceType::System);

        Ok(())
    }

    /// Flush one channel: dispatch its remaining VAD buffer (with its
    /// real-time anchor), force-end any speech in progress, then merge and
    /// send its pending segments. The VAD processor stays usable.
    fn flush_channel(&mut self, device_type: DeviceType) {
        let (vad, buffer, base_ref, anchors, pending) = match device_type {
            DeviceType::Microphone => (
                &mut self.vad_processor_mic,
                &mut self.vad_buffer_mic,
                &mut self.vad_mic_buffer_real_base,
                &mut self.vad_mic_anchors,
                &mut self.vad_pending_mic,
            ),
            DeviceType::System => (
                &mut self.vad_processor_sys,
                &mut self.vad_buffer_sys,
                &mut self.vad_sys_buffer_real_base,
                &mut self.vad_sys_anchors,
                &mut self.vad_pending_sys,
            ),
        };

        // Flush the remaining accumulated VAD buffer first
        if !buffer.is_empty() {
            let counter_base_ms = vad.processed_ms();
            let accumulated: Vec<f32> = std::mem::take(buffer);
            info!(
                "Flushing VAD buffer [{:?}]: {} samples",
                device_type,
                accumulated.len()
            );

            // Record the real-time anchor for this final dispatch batch
            if let Some(real_base) = base_ref.take() {
                anchors.push((counter_base_ms, real_base));
            }

            if let Ok(mut speech_segments) = vad.process_audio(&accumulated) {
                if !speech_segments.is_empty() {
                    remap_segment_times_to_real(anchors, &mut speech_segments);
                    pending.extend(speech_segments);
                }
            }
        }

        // Flush the VAD processor (forces end of any ongoing speech)
        match vad.flush() {
            Ok(mut final_segments) => {
                if !final_segments.is_empty() {
                    remap_segment_times_to_real(anchors, &mut final_segments);
                    pending.extend(final_segments);
                }
            }
            Err(e) => {
                warn!("Failed to flush VAD processor [{:?}]: {}", device_type, e);
            }
        }

        // Merge and dispatch the accumulated segments
        self.flush_pending_segments(device_type);
    }
}

/// Simple audio pipeline manager
pub struct AudioPipelineManager {
    pipeline_handle: Option<JoinHandle<Result<()>>>,
    audio_sender: Option<mpsc::Sender<AudioChunk>>,
    embedding_sender: Option<mpsc::Sender<AudioChunk>>,
}

impl AudioPipelineManager {
    pub fn new() -> Self {
        Self {
            pipeline_handle: None,
            audio_sender: None,
            embedding_sender: None,
        }
    }

    /// Start the audio pipeline with device information for adaptive buffering
    #[allow(clippy::too_many_arguments)] // 11 params; a params struct would change every call site; no owning change yet
    pub fn start(
        &mut self,
        state: Arc<RecordingState>,
        transcription_sender: mpsc::Sender<AudioChunk>,
        embedding_sender: Option<mpsc::Sender<AudioChunk>>,
        target_chunk_duration_ms: u32,
        sample_rate: u32,
        recording_sender: Option<mpsc::Sender<AudioChunk>>,
        mic_device_name: String,
        mic_device_kind: super::device_detection::InputDeviceKind,
        system_device_name: String,
        system_device_kind: super::device_detection::InputDeviceKind,
    ) -> Result<()> {
        // Log device information for adaptive buffering
        info!("🎙️ Starting pipeline with device info:");
        info!(
            "   Microphone: '{}' ({:?})",
            mic_device_name, mic_device_kind
        );
        info!(
            "   System Audio: '{}' ({:?})",
            system_device_name, system_device_kind
        );

        // Create audio processing channel. Bounded: ~6.4s of buffered audio
        // at the 50ms mixing window before a stalled consumer starts
        // dropping chunks, instead of growing memory unboundedly.
        let (audio_sender, audio_receiver) = mpsc::channel::<AudioChunk>(128);

        // Create and start pipeline with device information for adaptive mixing
        let mut pipeline = AudioPipeline::new(
            audio_receiver,
            transcription_sender,
            embedding_sender.clone(),
            state.clone(),
            target_chunk_duration_ms,
            sample_rate,
            mic_device_name,
            mic_device_kind,
            system_device_name,
            system_device_kind,
        )?;

        // Set sender in state for audio captures to use, only once the
        // pipeline exists, so captures never feed a dropped receiver.
        state.set_audio_sender(audio_sender.clone());

        // CRITICAL FIX: Connect recording sender to receive pre-mixed audio
        // This ensures both mic AND system audio are captured in recordings
        pipeline.recording_sender_for_mixed = recording_sender;

        let handle = tokio::spawn(async move { pipeline.run().await });

        self.pipeline_handle = Some(handle);
        self.audio_sender = Some(audio_sender);
        self.embedding_sender = embedding_sender;

        info!("Audio pipeline manager started with mixed audio recording");
        Ok(())
    }

    /// Stop the audio pipeline
    pub async fn stop(&mut self) -> Result<()> {
        // Drop the sender to close the pipeline
        self.audio_sender = None;

        // Wait for pipeline to finish
        if let Some(handle) = self.pipeline_handle.take() {
            match handle.await {
                Ok(result) => result,
                Err(e) => {
                    error!("Pipeline task failed: {}", e);
                    Ok(())
                }
            }
        } else {
            Ok(())
        }
    }

    /// Drop the embedding channel so the online diarization consumer can finish
    pub fn clear_embedding_sender(&mut self) {
        self.embedding_sender = None;
    }

    /// Force immediate flush of accumulated audio and stop pipeline
    /// PERFORMANCE CRITICAL: Eliminates 30+ second shutdown delays
    pub async fn force_flush_and_stop(&mut self) -> Result<()> {
        info!("🚀 Force flushing pipeline - processing ALL accumulated audio immediately");

        // If we have a sender, send a special flush signal first
        if let Some(sender) = &self.audio_sender {
            // Create a special flush chunk to trigger immediate processing
            let flush_chunk = AudioChunk {
                data: vec![], // Empty data signals flush
                sample_rate: 16000,
                timestamp: 0.0,
                chunk_id: u64::MAX, // Special ID to indicate flush
                device_type: super::recording_state::DeviceType::Microphone,
                channels: 1,
            };

            // A rare, critical control signal (not a per-chunk audio
            // producer), so this awaits delivery rather than using
            // `try_send`'s drop-on-full policy: losing it would reintroduce
            // the 30+s shutdown delay this function exists to eliminate.
            // Bounded by a timeout so a stalled consumer on the now-bounded
            // channel cannot hang stop indefinitely.
            let flush_send = tokio::time::timeout(
                std::time::Duration::from_secs(1),
                sender.send(flush_chunk),
            )
            .await;
            if let Err(_elapsed) = flush_send {
                warn!("Flush signal send timed out (pipeline consumer stalled); continuing to stop");
            } else if let Ok(Err(e)) = flush_send {
                warn!("Failed to send flush signal: {}", e);
            } else {
                info!("📤 Sent flush signal to pipeline");

                // PERFORMANCE OPTIMIZATION: Reduced wait time from 50ms to 20ms
                // Pipeline should process flush signal very quickly
                tokio::time::sleep(tokio::time::Duration::from_millis(20)).await;

                // Send multiple flush signals to ensure the pipeline catches it
                // This aggressive approach eliminates shutdown delay issues
                for i in 0..3 {
                    let additional_flush = AudioChunk {
                        channels: 1,
                        data: vec![],
                        sample_rate: 16000,
                        timestamp: 0.0,
                        chunk_id: u64::MAX - (i as u64),
                        device_type: super::recording_state::DeviceType::Microphone,
                    };
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_millis(500),
                        sender.send(additional_flush),
                    )
                    .await;
                }

                info!("📤 Sent additional flush signals for reliability");
                tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
            }
        }

        // Now stop normally
        self.stop().await
    }
}

impl Default for AudioPipelineManager {
    fn default() -> Self {
        Self::new()
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48000;

    /// One 600 ms mixing window at 48 kHz: the dead band of the gap fill.
    const WINDOW: usize = 28_800;

    #[test]
    fn call_mute_silences_only_the_mic_and_keeps_length() {
        let mut mic = vec![0.5f32; 480];
        silence_if_muted(&DeviceType::Microphone, false, &mut mic);
        assert!(mic.iter().all(|&s| s == 0.5), "unmuted mic untouched");
        silence_if_muted(&DeviceType::Microphone, true, &mut mic);
        assert_eq!(mic.len(), 480);
        assert!(mic.iter().all(|&s| s == 0.0), "muted mic is silent");
        let mut sys = vec![0.5f32; 480];
        silence_if_muted(&DeviceType::System, true, &mut sys);
        assert!(sys.iter().all(|&s| s == 0.5), "system never gated");
    }

    #[test]
    fn mic_gap_fill_is_zero_when_system_audio_covered_the_gap() {
        // 5 s gap, all of it already padded while system audio flowed.
        assert_eq!(
            mic_gap_fill_samples(2.0, 7.0, 240_000, RATE, 30.0, WINDOW),
            0
        );
        // Padding beyond the gap saturates at 0.
        assert_eq!(
            mic_gap_fill_samples(2.0, 7.0, 260_000, RATE, 30.0, WINDOW),
            0
        );
    }

    #[test]
    fn mic_gap_fill_is_the_full_gap_without_system_audio() {
        assert_eq!(
            mic_gap_fill_samples(2.0, 7.0, 0, RATE, 30.0, WINDOW),
            240_000
        );
    }

    #[test]
    fn mic_gap_fill_is_the_remainder_after_partial_coverage() {
        // 1 s of the 5 s gap was not covered by cut windows.
        assert_eq!(
            mic_gap_fill_samples(2.0, 7.0, 192_000, RATE, 30.0, WINDOW),
            48_000
        );
        // A remainder of exactly one window is still filled.
        assert_eq!(
            mic_gap_fill_samples(2.0, 7.0, 240_000 - WINDOW, RATE, 30.0, WINDOW),
            WINDOW
        );
    }

    #[test]
    fn mic_gap_fill_ignores_a_remainder_below_one_window() {
        // 400 ms left over after the mixer covered the gap is timestamp
        // jitter, not time without windows.
        assert_eq!(
            mic_gap_fill_samples(2.0, 7.0, 220_800, RATE, 30.0, WINDOW),
            0
        );
        assert_eq!(
            mic_gap_fill_samples(2.0, 7.0, 240_000 - WINDOW + 1, RATE, 30.0, WINDOW),
            0
        );
    }

    #[test]
    fn mic_gap_fill_is_zero_for_a_negative_gap() {
        assert_eq!(mic_gap_fill_samples(7.0, 2.0, 0, RATE, 30.0, WINDOW), 0);
        assert_eq!(mic_gap_fill_samples(7.0, 7.0, 0, RATE, 30.0, WINDOW), 0);
    }

    #[test]
    fn mic_gap_fill_is_capped() {
        assert_eq!(
            mic_gap_fill_samples(0.0, 45.0, 0, RATE, 30.0, WINDOW),
            30 * RATE as usize
        );
    }

    #[test]
    fn ring_buffer_counts_mic_padding_only_while_a_gap_is_open() {
        let mut ring = AudioMixerRingBuffer::new(RATE);
        let window = ring.window_size_samples;

        // No gap: padding is not counted. System audio alone is cut only once
        // it is a full window plus the slack ahead.
        ring.add_samples(DeviceType::System, vec![0.1; window]);
        assert!(ring.extract_window().is_none());
        ring.add_samples(DeviceType::System, vec![0.1; window]);
        assert!(ring.extract_window().is_some());
        assert_eq!(ring.take_mic_gap_padding(), 0);

        // Gap open: a partial mic window and two empty ones.
        ring.add_samples(DeviceType::Microphone, vec![0.2; window / 4]);
        ring.begin_mic_gap();
        for _ in 0..3 {
            ring.add_samples(DeviceType::System, vec![0.1; window]);
            assert!(ring.extract_window().is_some());
        }
        // A second begin does not reset the count.
        ring.begin_mic_gap();
        assert_eq!(ring.take_mic_gap_padding(), 3 * window - window / 4);
        // Taking closes the gap.
        assert_eq!(ring.take_mic_gap_padding(), 0);

        // A gap opened after the mic already went silent also counts the
        // padding since its last chunk (the gap starts there): the 3 windows
        // above plus 3 more.
        ring.begin_mic_gap();
        for _ in 0..3 {
            ring.add_samples(DeviceType::System, vec![0.1; window]);
            assert!(ring.extract_window().is_some());
        }
        assert_eq!(ring.take_mic_gap_padding(), 6 * window - window / 4);

        // A real mic chunk resets that count.
        ring.add_samples(DeviceType::Microphone, vec![0.2; window / 4]);
        ring.begin_mic_gap();
        assert_eq!(ring.take_mic_gap_padding(), 0);
    }

    /// Feed both sides of a ring buffer in arrival order and cut windows after
    /// every chunk, as `emit_ready_windows` does. Each event is
    /// (arrival ms, side, samples). Returns the emitted (mic, system) windows.
    fn mix_events(
        ring: &mut AudioMixerRingBuffer,
        mut events: Vec<(f64, DeviceType, usize)>,
    ) -> Vec<(Vec<f32>, Vec<f32>)> {
        events.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut windows = Vec::new();
        for (_, side, samples) in events {
            let value = match side {
                DeviceType::Microphone => 0.25,
                DeviceType::System => 0.5,
            };
            ring.align_resumed(&side, samples);
            ring.add_samples(side, vec![value; samples]);
            while let Some(window) = ring.extract_window() {
                windows.push(window);
            }
        }
        windows
    }

    /// Chunks of `samples` every `samples / 48` ms for `secs`, each arriving
    /// up to `jitter_ms` late (deterministic LCG).
    fn arrivals(
        side: DeviceType,
        samples: usize,
        secs: f64,
        jitter_ms: f64,
        seed: u64,
    ) -> Vec<(f64, DeviceType, usize)> {
        let period_ms = samples as f64 * 1000.0 / RATE as f64;
        let mut state = seed;
        let mut out = Vec::new();
        let mut t = 0.0;
        while t < secs * 1000.0 {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let jitter = (state >> 11) as f64 / (1u64 << 53) as f64 * jitter_ms;
            out.push((t + jitter, side.clone(), samples));
            t += period_ms;
        }
        out
    }

    #[test]
    fn mixer_inserts_no_silence_while_both_sides_deliver() {
        let mut ring = AudioMixerRingBuffer::new(RATE);
        let mut events = arrivals(DeviceType::Microphone, 480, 1600.0, 20.0, 1);
        events.extend(arrivals(DeviceType::System, 960, 1600.0, 20.0, 2));
        let fed_mic: usize = events
            .iter()
            .filter(|e| e.1 == DeviceType::Microphone)
            .map(|e| e.2)
            .sum();
        let fed_sys: usize = events
            .iter()
            .filter(|e| e.1 == DeviceType::System)
            .map(|e| e.2)
            .sum();

        let windows = mix_events(&mut ring, events);

        let window = ring.window_size_samples;
        assert!(
            windows
                .iter()
                .all(|(mic, sys)| !mic.contains(&0.0) && !sys.contains(&0.0)),
            "no padded silence while both sides deliver"
        );
        assert_eq!(windows.len() * window + ring.mic_buffer.len(), fed_mic);
        assert_eq!(windows.len() * window + ring.system_buffer.len(), fed_sys);
        assert!(!ring.mic_starved && !ring.system_starved);
    }

    #[test]
    fn mixer_pads_only_a_starved_side() {
        let mut ring = AudioMixerRingBuffer::new(RATE);
        let window = ring.window_size_samples;

        ring.add_samples(DeviceType::System, vec![0.5; window + window / 2]);
        assert!(
            ring.extract_window().is_none(),
            "within the slack nothing is cut"
        );

        ring.add_samples(DeviceType::System, vec![0.5; window / 2]);
        let (mic, sys) = ring
            .extract_window()
            .expect("a full window plus the slack ahead");
        assert!(
            mic.iter().all(|&s| s == 0.0),
            "the silent mic side is padded"
        );
        assert!(sys.iter().all(|&s| s == 0.5));
        assert!(ring.mic_starved && !ring.system_starved);
        assert!(ring.extract_window().is_none());
    }

    #[test]
    fn resumed_side_lines_up_with_the_other_side() {
        // 10 ms steps: mic always delivers; system is silent 3 s of every
        // 20 s and once for 60 s. One step after each resume, both sides
        // carry a marker value at the same step.
        const MARK: f32 = 0.9;
        let silent = |t: f64| {
            (t < 200.0 && t % 20.0 >= 10.0 && t % 20.0 < 13.0) || (300.0..360.0).contains(&t)
        };
        let mut ring = AudioMixerRingBuffer::new(RATE);
        let (mut mic_out, mut sys_out) = (Vec::new(), Vec::new());
        let mut marks = 0;
        for step in 0..42_000 {
            let t = step as f64 * 0.01;
            let mark = step > 0 && !silent(t) && silent(t - 0.01);
            let value = |base: f32| if mark { MARK } else { base };
            marks += mark as usize;
            ring.align_resumed(&DeviceType::Microphone, 480);
            ring.add_samples(DeviceType::Microphone, vec![value(0.25); 480]);
            if !silent(t) {
                ring.align_resumed(&DeviceType::System, 480);
                ring.add_samples(DeviceType::System, vec![value(0.5); 480]);
            }
            while let Some((mic, sys)) = ring.extract_window() {
                mic_out.extend(mic);
                sys_out.extend(sys);
            }
        }

        let starts = |out: &[f32]| -> Vec<usize> {
            (0..out.len())
                .filter(|&i| out[i] == MARK && (i == 0 || out[i - 1] != MARK))
                .collect()
        };
        let (mic_marks, sys_marks) = (starts(&mic_out), starts(&sys_out));
        assert_eq!(mic_marks.len(), marks);
        assert_eq!(sys_marks.len(), marks);
        for (m, s) in mic_marks.iter().zip(&sys_marks) {
            assert!(
                m.abs_diff(*s) <= 480,
                "resumed system audio at sample {s}, mic at {m}"
            );
        }
    }

    #[test]
    fn alignment_adds_nothing_to_a_side_that_was_never_starved() {
        let mut ring = AudioMixerRingBuffer::new(RATE);
        ring.add_samples(DeviceType::Microphone, vec![0.25; 9600]);
        assert_eq!(ring.align_resumed(&DeviceType::System, 480), 0);
        assert_eq!(ring.align_resumed(&DeviceType::Microphone, 480), 0);
        assert!(ring.system_buffer.is_empty());
    }

    #[test]
    fn mic_alignment_zeros_count_toward_an_open_gap() {
        let mut ring = AudioMixerRingBuffer::new(RATE);
        let window = ring.window_size_samples;
        ring.begin_mic_gap();
        ring.add_samples(DeviceType::System, vec![0.5; 2 * window]);
        assert!(ring.extract_window().is_some()); // mic padded a full window
        ring.add_samples(DeviceType::System, vec![0.5; 4800]);

        let pad = ring.align_resumed(&DeviceType::Microphone, 480);
        assert_eq!(pad, window + 4800 - 480);
        assert_eq!(ring.take_mic_gap_padding(), window + pad);
    }

    #[test]
    fn mixer_bursts_of_100_ms_do_not_count_as_starvation() {
        let mut ring = AudioMixerRingBuffer::new(RATE);
        let mut events = arrivals(DeviceType::Microphone, 480, 60.0, 5.0, 3);
        events.extend(arrivals(DeviceType::System, 4800, 60.0, 5.0, 4));

        let windows = mix_events(&mut ring, events);

        assert!(windows
            .iter()
            .all(|(mic, sys)| !mic.contains(&0.0) && !sys.contains(&0.0)));
        assert!(!ring.mic_starved && !ring.system_starved);
    }

    #[test]
    fn vad_processor_keeps_segmenting_after_a_mid_stream_flush() {
        // Thresholds at 0 make every frame speech, so the test does not depend
        // on how Silero scores a synthetic signal.
        let config = VadConfig {
            threshold: 0.0,
            neg_threshold: 0.0,
            ..VadConfig::live()
        };
        let mut vad = ContinuousVadProcessor::new(RATE, config).expect("vad");
        let speech = vec![0.3f32; RATE as usize]; // 1 s

        let mut first = vad.process_audio(&speech).expect("process");
        first.extend(vad.flush().expect("flush"));
        assert_eq!(first.len(), 1, "speech before the flush ends at the flush");
        assert!(!vad.is_in_speech());

        let mut second = vad.process_audio(&speech).expect("process");
        second.extend(vad.flush().expect("flush"));
        assert_eq!(second.len(), 1, "the processor segments again after a flush");
        assert!(second[0].start_timestamp_ms >= first[0].end_timestamp_ms - 200.0);
        assert!(second[0].end_timestamp_ms > first[0].end_timestamp_ms);
    }

    fn chunk(device: DeviceType, value: f32, samples: usize, timestamp: f64) -> AudioChunk {
        AudioChunk {
            data: vec![value; samples],
            sample_rate: RATE,
            timestamp,
            chunk_id: 0,
            device_type: device,
            channels: 1,
        }
    }

    /// Feed `chunks` through a real pipeline and return the saved stereo.
    async fn run_pipeline(chunks: Vec<AudioChunk>) -> Vec<f32> {
        let (audio_tx, audio_rx) = mpsc::channel::<AudioChunk>(chunks.len() + 1);
        let (transcription_tx, _transcription_rx) = mpsc::channel::<AudioChunk>(1024);
        let (recording_tx, mut recording_rx) = mpsc::channel::<AudioChunk>(1024);
        let mut pipeline = AudioPipeline::new(
            audio_rx,
            transcription_tx,
            None,
            RecordingState::new(),
            0,
            RATE,
            "mic".to_string(),
            super::super::device_detection::InputDeviceKind::Unknown,
            "sys".to_string(),
            super::super::device_detection::InputDeviceKind::Unknown,
        )
        .expect("pipeline");
        pipeline.recording_sender_for_mixed = Some(recording_tx);

        for c in chunks {
            audio_tx.try_send(c).expect("queue chunk");
        }
        drop(audio_tx);
        pipeline.run().await.expect("run");

        let mut stereo = Vec::new();
        while let Ok(c) = recording_rx.try_recv() {
            stereo.extend(c.data);
        }
        stereo
    }

    /// Runs the pipeline on a local runtime, so a test can hold the
    /// telemetry lock without holding it across an `.await`.
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(future)
    }

    fn marker(timestamp: f64) -> AudioChunk {
        AudioChunk {
            data: vec![],
            sample_rate: RATE,
            timestamp,
            chunk_id: MIC_DISCONTINUITY_CHUNK_ID,
            device_type: DeviceType::Microphone,
            channels: 1,
        }
    }

    /// Frames (stereo sample pairs) before the first frame whose channel
    /// (`0` = left/mic, `1` = right/system) holds `value`.
    fn frames_before(stereo: &[f32], channel: usize, value: f32) -> usize {
        stereo
            .chunks(2)
            .position(|frame| frame[channel] == value)
            .expect("value present in the saved audio")
    }

    const STEP: usize = 4800; // 100 ms
    const PRE_MIC: f32 = 0.25;
    const POST_MIC: f32 = 0.5;
    const PRE_SYS: f32 = 0.125;
    const POST_SYS: f32 = 0.75;

    #[test]
    fn mic_gap_is_filled_when_no_system_audio_flows() {
        let _guard = super::super::telemetry::TELEMETRY_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let mut chunks = Vec::new();
        // 2 s of mic, then the switch, then the new mic 5 s later.
        for i in 0..20 {
            chunks.push(chunk(DeviceType::Microphone, PRE_MIC, STEP, (i + 1) as f64 * 0.1));
        }
        chunks.push(marker(3.0));
        for i in 0..10 {
            chunks.push(chunk(DeviceType::Microphone, POST_MIC, STEP, 7.0 + (i + 1) as f64 * 0.1));
        }

        let stereo = block_on(run_pipeline(chunks));
        super::super::telemetry::clear_pipeline();

        // No window was cut during the gap, so the timestamp fill covers
        // all of it.
        let before = frames_before(&stereo, 0, POST_MIC);
        let expected = 7 * RATE as usize;
        assert!(
            before.abs_diff(expected) <= STEP,
            "post-gap mic audio at frame {before}, expected about {expected}"
        );
    }

    #[test]
    fn mic_gap_is_not_double_filled_when_system_audio_flows() {
        let _guard = super::super::telemetry::TELEMETRY_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let mut chunks = Vec::new();
        for i in 0..80 {
            let end = (i + 1) as f64 * 0.1;
            let sys_value = if end > 7.0 + 1e-9 { POST_SYS } else { PRE_SYS };
            chunks.push(chunk(DeviceType::System, sys_value, STEP, end));
            if end <= 2.0 + 1e-9 {
                chunks.push(chunk(DeviceType::Microphone, PRE_MIC, STEP, end));
            } else if end > 7.0 + 1e-9 {
                chunks.push(chunk(DeviceType::Microphone, POST_MIC, STEP, end));
            }
            if i == 22 {
                chunks.push(marker(end));
            }
        }

        let stereo = block_on(run_pipeline(chunks));
        super::super::telemetry::clear_pipeline();

        let mic_at = frames_before(&stereo, 0, POST_MIC);
        let sys_at = frames_before(&stereo, 1, POST_SYS);
        // Starved-side padding and the resume alignment cover the gap, so no
        // timestamp fill is added; a double fill would put the mic about
        // 4.6 s late.
        assert!(
            mic_at.abs_diff(sys_at) <= STEP,
            "post-gap mic at frame {mic_at} must line up with system audio at {sys_at}"
        );
        let expected = 7 * RATE as usize;
        assert!(
            mic_at.abs_diff(expected) <= STEP,
            "post-gap mic audio at frame {mic_at}, expected about {expected}"
        );
    }

    #[test]
    fn pipeline_end_saves_the_partial_last_window() {
        let _guard = super::super::telemetry::TELEMETRY_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        // 1.4 s on both sides: two full windows and 0.2 s left over.
        let mut chunks = Vec::new();
        for i in 0..14 {
            let end = (i + 1) as f64 * 0.1;
            chunks.push(chunk(DeviceType::Microphone, PRE_MIC, STEP, end));
            chunks.push(chunk(DeviceType::System, PRE_SYS, STEP, end));
        }

        let stereo = block_on(run_pipeline(chunks));
        super::super::telemetry::clear_pipeline();

        assert_eq!(stereo.len(), 2 * 14 * STEP, "all 1.4 s reach the saver");
        assert!(stereo
            .chunks(2)
            .all(|frame| frame[0] == PRE_MIC && frame[1] == PRE_SYS));
    }

    #[test]
    fn mic_gap_counts_padding_from_the_last_mic_chunk() {
        let _guard = super::super::telemetry::TELEMETRY_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        // The mic dies at 2.0 s, but the switch marker only comes at 6.0 s
        // (detection takes seconds). System audio flows the whole time.
        let mut chunks = Vec::new();
        for i in 0..80 {
            let end = (i + 1) as f64 * 0.1;
            let sys_value = if end > 7.0 + 1e-9 { POST_SYS } else { PRE_SYS };
            chunks.push(chunk(DeviceType::System, sys_value, STEP, end));
            if end <= 2.0 + 1e-9 {
                chunks.push(chunk(DeviceType::Microphone, PRE_MIC, STEP, end));
            } else if end > 7.0 + 1e-9 {
                chunks.push(chunk(DeviceType::Microphone, POST_MIC, STEP, end));
            }
            if i == 59 {
                chunks.push(marker(end));
            }
        }

        let stereo = block_on(run_pipeline(chunks));
        super::super::telemetry::clear_pipeline();

        let mic_at = frames_before(&stereo, 0, POST_MIC);
        let sys_at = frames_before(&stereo, 1, POST_SYS);
        assert!(
            mic_at.abs_diff(sys_at) <= STEP,
            "post-gap mic at frame {mic_at} must line up with system audio at {sys_at}"
        );
    }

    #[test]
    fn test_remap_segment_times_to_real_constant_late_start() {
        // A stream that began delivering 730s after the recording started:
        // VAD counter 0 <-> real 730s, counter 200ms <-> real 750s (a gap).
        let anchors = vec![(0.0, 730.0), (200.0, 750.0)];
        let mut segments = vec![
            SpeechSegment {
                samples: vec![0.0; 1600],
                start_timestamp_ms: 300.0,
                end_timestamp_ms: 1400.0,
                confidence: 0.9,
            },
            // A segment that started in the previous anchor span.
            SpeechSegment {
                samples: vec![0.0; 800],
                start_timestamp_ms: 50.0,
                end_timestamp_ms: 900.0,
                confidence: 0.9,
            },
        ];
        remap_segment_times_to_real(&anchors, &mut segments);

        // 300ms of the second anchor batch: real = 750 + 0.1 = 750.1s
        assert!((segments[0].start_timestamp_ms - 750_100.0).abs() < 0.001);
        assert!((segments[0].end_timestamp_ms - 751_200.0).abs() < 0.001);
        // 50ms falls in the first anchor: real = 730 + 0.05 = 730.05s
        assert!((segments[1].start_timestamp_ms - 730_050.0).abs() < 0.001);
        assert!((segments[1].end_timestamp_ms - 730_900.0).abs() < 0.001);
    }

    #[test]
    fn test_remap_segment_times_to_real_no_anchors_is_noop() {
        let anchors: Vec<(f64, f64)> = Vec::new();
        let mut segments = vec![SpeechSegment {
            samples: vec![0.0; 1600],
            start_timestamp_ms: 1000.0,
            end_timestamp_ms: 2000.0,
            confidence: 0.9,
        }];
        remap_segment_times_to_real(&anchors, &mut segments);
        assert_eq!(segments[0].start_timestamp_ms, 1000.0);
        assert_eq!(segments[0].end_timestamp_ms, 2000.0);
    }

    #[test]
    fn test_remap_segment_times_to_real_clamps_negative() {
        // A pathological backward shift (anchor below the stream timeline) must
        // be clamped at 0, never negative.
        let anchors = vec![(0.0, -1000.0)];
        let mut segments = vec![SpeechSegment {
            samples: vec![0.0; 1600],
            start_timestamp_ms: 100.0,
            end_timestamp_ms: 500.0,
            confidence: 0.9,
        }];
        remap_segment_times_to_real(&anchors, &mut segments);
        assert_eq!(segments[0].start_timestamp_ms, 0.0);
        assert_eq!(segments[0].end_timestamp_ms, 0.0);
    }

    // --- Dispatch on silence (live-asr-dispatch-latency) ---

    /// 10 ms capture chunks at 48 kHz, the size device callbacks deliver.
    const CAPTURE: usize = 480;

    /// A spoken English phrase (Windows TTS, ~2.5 s once its leading and
    /// trailing silence is cut) that Silero detects as one speech segment;
    /// synthetic tones are not detected as speech.
    fn phrase() -> Vec<f32> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/tts_phrase_48k.wav");
        let decoded = crate::audio::decoder::decode_audio_file(&path).expect("decode fixture");
        assert_eq!((decoded.sample_rate, decoded.channels), (RATE, 1));
        let loud = |x: &f32| x.abs() > 0.01;
        let first = decoded.samples.iter().position(loud).expect("speech");
        let last = decoded.samples.iter().rposition(loud).expect("speech");
        decoded.samples[first..=last].to_vec()
    }

    fn silence(secs: f64) -> Vec<f32> {
        vec![0.0; (secs * RATE as f64) as usize]
    }

    /// Phrases separated by the given silences, with silence before and after.
    fn speech_with_gaps(gaps: &[f64], tail_secs: f64) -> Vec<f32> {
        let phrase = phrase();
        let mut audio = silence(0.3);
        audio.extend(&phrase);
        for gap in gaps {
            audio.extend(silence(*gap));
            audio.extend(&phrase);
        }
        audio.extend(silence(tail_secs));
        audio
    }

    /// A live pipeline on its own task: capture chunks in, transcription out.
    fn spawn_live_with(dispatch_on_silence: bool) -> (
        mpsc::Sender<AudioChunk>,
        mpsc::Receiver<AudioChunk>,
        tokio::task::JoinHandle<()>,
    ) {
        let (audio_tx, audio_rx) = mpsc::channel::<AudioChunk>(20_000);
        let (transcription_tx, transcription_rx) = mpsc::channel::<AudioChunk>(1024);
        let (recording_tx, mut recording_rx) = mpsc::channel::<AudioChunk>(1024);
        let mut pipeline = AudioPipeline::new(
            audio_rx,
            transcription_tx,
            None,
            RecordingState::new(),
            0,
            RATE,
            "mic".to_string(),
            super::super::device_detection::InputDeviceKind::Unknown,
            "sys".to_string(),
            super::super::device_detection::InputDeviceKind::Unknown,
        )
        .expect("pipeline");
        pipeline.recording_sender_for_mixed = Some(recording_tx);
        pipeline.dispatch_on_silence = dispatch_on_silence;
        let handle = tokio::spawn(async move {
            let drain = tokio::spawn(async move { while recording_rx.recv().await.is_some() {} });
            pipeline.run().await.expect("run");
            drain.await.expect("drain");
        });
        (audio_tx, transcription_rx, handle)
    }

    fn spawn_live() -> (
        mpsc::Sender<AudioChunk>,
        mpsc::Receiver<AudioChunk>,
        tokio::task::JoinHandle<()>,
    ) {
        spawn_live_with(true)
    }

    /// Queue `mic` with a silent system channel as interleaved 10 ms chunks
    /// starting at `t0` seconds of recording time.
    fn feed_mic(tx: &mpsc::Sender<AudioChunk>, mic: &[f32], t0: f64) {
        for (i, block) in mic.chunks(CAPTURE).enumerate() {
            let timestamp = t0 + (i * CAPTURE) as f64 / RATE as f64;
            for (device, data) in [
                (DeviceType::Microphone, block.to_vec()),
                (DeviceType::System, vec![0.0; block.len()]),
            ] {
                tx.try_send(AudioChunk {
                    data,
                    sample_rate: RATE,
                    timestamp,
                    chunk_id: 0,
                    device_type: device,
                    channels: 1,
                })
                .expect("queue chunk");
            }
        }
    }

    /// The next transcription chunk, or None if none comes within 10 s.
    async fn next_chunk(rx: &mut mpsc::Receiver<AudioChunk>) -> Option<AudioChunk> {
        tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
            .await
            .ok()
            .flatten()
    }

    /// Stop the recording; return the microphone chunks, `collected` first.
    async fn stop_and_collect(
        tx: mpsc::Sender<AudioChunk>,
        mut rx: mpsc::Receiver<AudioChunk>,
        handle: tokio::task::JoinHandle<()>,
        mut collected: Vec<AudioChunk>,
    ) -> Vec<AudioChunk> {
        drop(tx);
        handle.await.expect("pipeline task");
        while let Ok(chunk) = rx.try_recv() {
            collected.push(chunk);
        }
        collected.retain(|c| c.device_type == DeviceType::Microphone);
        collected
    }

    #[test]
    fn silence_gap_is_measured_to_speech_that_could_still_join() {
        // Speech in progress: the gap is to its padded start.
        assert_eq!(silence_gap_ms(1000.0, Some(1600.0), 9000.0), 600.0);
        assert_eq!(silence_gap_ms(1000.0, Some(1400.0), 9000.0), 400.0);
        // Silent channel: the gap is to the earliest start new speech can get.
        assert_eq!(silence_gap_ms(1000.0, None, 1500.0), 500.0);
        assert!(silence_gap_ms(1000.0, None, 1499.0) < 500.0);
        // Anchor shift: the shift of the latest anchor at or before the time.
        let anchors = [(0.0, 5.0), (200.0, 5.21)];
        assert_eq!(anchor_shift_ms(&anchors, 100.0), Some(5000.0));
        assert!((anchor_shift_ms(&anchors, 300.0).unwrap() - 5010.0).abs() < 1e-6);
        assert_eq!(anchor_shift_ms(&[], 300.0), None);
    }

    #[tokio::test]
    async fn speech_is_dispatched_after_silence_without_waiting_for_more_speech() {
        let (tx, mut rx, handle) = spawn_live();
        feed_mic(&tx, &speech_with_gaps(&[], 1.5), 0.0);

        let chunk = next_chunk(&mut rx)
            .await
            .expect("dispatched while the recording is still running");
        assert_eq!(chunk.device_type, DeviceType::Microphone);
        let chunks = stop_and_collect(tx, rx, handle, vec![chunk]).await;
        assert_eq!(chunks.len(), 1, "one phrase, one chunk");
    }

    #[tokio::test]
    async fn short_silence_keeps_phrases_in_one_chunk() {
        let (tx, rx, handle) = spawn_live();
        feed_mic(&tx, &speech_with_gaps(&[0.5], 1.5), 0.0);
        let chunks = stop_and_collect(tx, rx, handle, Vec::new()).await;
        assert_eq!(chunks.len(), 1, "a pause shorter than the gap does not split");
    }

    #[tokio::test]
    async fn speech_is_dispatched_when_the_next_phrase_starts_not_ends() {
        let (tx, mut rx, handle) = spawn_live();
        let mut audio = speech_with_gaps(&[0.85], 0.0);
        // Stop feeding halfway through the second phrase: it has not ended.
        audio.truncate(audio.len() - phrase().len() / 2);
        feed_mic(&tx, &audio, 0.0);

        let first = next_chunk(&mut rx)
            .await
            .expect("the first phrase leaves before the second one ends");
        let chunks = stop_and_collect(tx, rx, handle, vec![first]).await;
        assert_eq!(chunks.len(), 2);
    }

    #[tokio::test]
    async fn continuous_speech_is_still_dispatched_at_the_cap() {
        let (tx, mut rx, handle) = spawn_live();
        // Eleven phrases 0.5 s apart merge into one run of > 25 s, with no
        // trailing silence, so only the 25 s cap can dispatch before stop.
        feed_mic(&tx, &speech_with_gaps(&[0.5; 10], 0.0), 0.0);

        let first = next_chunk(&mut rx)
            .await
            .expect("the cap dispatches during continuous speech");
        let chunks = stop_and_collect(tx, rx, handle, vec![first]).await;
        assert!(chunks.len() >= 2);
        assert!(chunks.iter().all(|c| c.data.len() <= 25 * 16000));
    }

    #[tokio::test]
    async fn dispatch_on_silence_keeps_chunk_contents() {
        let audio = speech_with_gaps(&[0.5, 0.85, 1.5, 3.0], 1.5);
        let mut runs = Vec::new();
        for dispatch_on_silence in [false, true] {
            let (tx, rx, handle) = spawn_live_with(dispatch_on_silence);
            feed_mic(&tx, &audio, 0.0);
            let chunks = stop_and_collect(tx, rx, handle, Vec::new()).await;
            runs.push(chunks.into_iter().map(|c| c.data).collect::<Vec<_>>());
        }
        let (before, after) = (&runs[0], &runs[1]);
        assert_eq!(before.len(), 4, "the 0.5 s pause merges, the rest split");
        let lens = |v: &[Vec<f32>]| v.iter().map(Vec::len).collect::<Vec<_>>();
        assert_eq!(lens(after), lens(before), "chunk lengths");
        assert!(after == before, "chunk samples differ");
    }

    #[tokio::test]
    async fn late_stream_start_does_not_delay_dispatch() {
        // The first chunk arrives 5 s into the recording, so segment times are
        // shifted by the anchor while the VAD counter starts at zero.
        let (tx, mut rx, handle) = spawn_live();
        feed_mic(&tx, &speech_with_gaps(&[], 1.5), 5.0);

        let chunk = next_chunk(&mut rx)
            .await
            .expect("dispatched on silence despite the anchor shift");
        assert!(chunk.timestamp >= 5.0, "chunk time is recording time");
        let chunks = stop_and_collect(tx, rx, handle, vec![chunk]).await;
        assert_eq!(chunks.len(), 1);
    }

    /// Real-audio check that dispatch on silence leaves chunk contents alone:
    /// replays a stereo recording (L = mic, R = system) given by
    /// `MEETILY_REPLAY_AUDIO` through the live pipeline with and without it.
    #[tokio::test]
    #[ignore = "needs MEETILY_REPLAY_AUDIO pointing at a recording"]
    async fn replay_recording_keeps_chunk_contents() {
        let path = std::env::var("MEETILY_REPLAY_AUDIO").expect("MEETILY_REPLAY_AUDIO");
        let decoded = crate::audio::decoder::decode_audio_file(std::path::Path::new(&path))
            .expect("decode recording");
        assert_eq!((decoded.sample_rate, decoded.channels), (RATE, 2));
        let (mic, sys) = decoded.extract_channels();
        let (mic, sys) = (mic.expect("mic"), sys.expect("system"));

        let mut runs = Vec::new();
        for dispatch_on_silence in [false, true] {
            let (tx, mut rx, handle) = spawn_live_with(dispatch_on_silence);
            let (mic, sys) = (mic.clone(), sys.clone());
            let feeder = tokio::spawn(async move {
                for (i, (m, s)) in mic.chunks(CAPTURE).zip(sys.chunks(CAPTURE)).enumerate() {
                    let timestamp = (i * CAPTURE) as f64 / RATE as f64;
                    for (device, data) in [(DeviceType::Microphone, m), (DeviceType::System, s)] {
                        tx.send(AudioChunk {
                            data: data.to_vec(),
                            sample_rate: RATE,
                            timestamp,
                            chunk_id: 0,
                            device_type: device,
                            channels: 1,
                        })
                        .await
                        .expect("queue chunk");
                    }
                }
            });
            let mut chunks = Vec::new();
            while let Some(chunk) = rx.recv().await {
                chunks.push(chunk);
            }
            feeder.await.expect("feeder");
            handle.await.expect("pipeline task");
            let by_device = |device: DeviceType| {
                chunks
                    .iter()
                    .filter(|c| c.device_type == device)
                    .map(|c| c.data.clone())
                    .collect::<Vec<_>>()
            };
            runs.push((by_device(DeviceType::Microphone), by_device(DeviceType::System)));
        }
        let ((mic_before, sys_before), (mic_after, sys_after)) = (&runs[0], &runs[1]);
        println!(
            "chunks before: mic {} sys {}; after: mic {} sys {}",
            mic_before.len(),
            sys_before.len(),
            mic_after.len(),
            sys_after.len()
        );
        assert!(mic_after == mic_before, "microphone chunks differ");
        assert!(sys_after == sys_before, "system chunks differ");
    }
}
