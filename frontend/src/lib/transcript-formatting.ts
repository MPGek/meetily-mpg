import type { Transcript } from '@/types';

/**
 * Appends `next` and re-sorts by `sequence_id`, unless a transcript with the
 * same `text` + `timestamp` already exists, in which case `prev` itself is
 * returned unchanged (lifted from `TranscriptContext.addTranscript`).
 */
export function dedupeAndInsertTranscript(prev: Transcript[], next: Transcript): Transcript[] {
  // Check if this transcript already exists
  const exists = prev.some(
    t => t.text === next.text && t.timestamp === next.timestamp
  );
  if (exists) {
    return prev;
  }

  // Add new transcript and sort by sequence_id to maintain order
  const updated = [...prev, next];
  return updated.sort((a, b) => (a.sequence_id || 0) - (b.sequence_id || 0));
}

/** Display form of a diarization cluster id, e.g. `SPEAKER_1` -> "Speaker 2". */
export function formatSpeakerId(speaker: string): string {
  if (speaker === "SystemAudio") return "System Audio";
  if (speaker.startsWith("MIC_SPEAKER_")) {
    const idx = parseInt(speaker.replace("MIC_SPEAKER_", ""), 10);
    return `Mic Speaker ${idx + 1}`;
  }
  const idx = parseInt(speaker.replace("SPEAKER_", ""), 10);
  return isNaN(idx) ? speaker : `Speaker ${idx + 1}`;
}

// Recording-relative [MM:SS]; rows without it fall back to their wall-clock timestamp
function formatTime(seconds: number | undefined, fallbackTimestamp: string): string {
  if (seconds === undefined) return fallbackTimestamp;
  const totalSecs = Math.floor(seconds);
  const mins = Math.floor(totalSecs / 60);
  const secs = totalSecs % 60;
  return `[${mins.toString().padStart(2, '0')}:${secs.toString().padStart(2, '0')}]`;
}

/**
 * Turn label per the speaker-labeled-transcript-text spec: confirmed name,
 * auto-matched name with ` (?)`, then the channel fallback. Named microphone
 * rows get ` [mic]` so the name does not hide the owner's side. Fallback rows
 * ignore `speaker_label` (an unconfirmed live-time value). Legacy rows with
 * no channel and no name get no label.
 */
function speakerLabel(t: Transcript, sharedMic: boolean): string | undefined {
  const isMic = t.source_device === 'Microphone';
  const name =
    t.speaker_label && t.speaker_matched_by === 'user' ? t.speaker_label
    : t.speaker_label && (t.speaker_matched_by === 'auto' || t.speaker_matched_by === 'teams')
      ? `${t.speaker_label} (?)`
    : undefined;
  if (name) return isMic ? `${name} [mic]` : name;
  if (isMic) return sharedMic ? 'Me (?)' : 'Me';
  if (t.source_device === 'System') {
    return t.speaker && t.speaker !== 'SystemAudio' ? formatSpeakerId(t.speaker) : 'Others';
  }
  return undefined;
}

/**
 * Speaker-labeled transcript body shared by clipboard copy and the summary
 * input: rows ordered by recording time, consecutive rows with the same label
 * merged into one `[MM:SS] Label: text` turn.
 */
export function formatTranscriptForClipboard(transcripts: Transcript[]): string {
  // Sort only when every row has a start time; legacy rows keep their order.
  const rows = transcripts.every(t => t.audio_start_time !== undefined)
    ? [...transcripts].sort((a, b) => a.audio_start_time! - b.audio_start_time!)
    : transcripts;

  const micClusters = new Set(
    rows
      .filter(t => t.source_device === 'Microphone' && t.speaker?.startsWith('MIC_SPEAKER_'))
      .map(t => t.speaker)
  );
  const sharedMic = micClusters.size > 1;

  const turns: { time: string; label?: string; text: string }[] = [];
  for (const t of rows) {
    const label = speakerLabel(t, sharedMic);
    const last = turns[turns.length - 1];
    if (label !== undefined && last?.label === label) {
      last.text += ` ${t.text}`;
    } else {
      turns.push({ time: formatTime(t.audio_start_time, t.timestamp), label, text: t.text });
    }
  }

  return turns
    .map(turn => (turn.label ? `${turn.time} ${turn.label}: ${turn.text}` : `${turn.time} ${turn.text}`))
    .join('\n');
}
