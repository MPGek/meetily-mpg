-- Migration: Teams speaker attribution, storage
-- (change: teams-ui-speaker-names, design D6)
--
-- 1. Per-meeting Teams call activity observed during a live recording:
--    who was speaking (tile ring) and who was unmuted, as intervals in
--    recording seconds. Names and times only - never pixels.
CREATE TABLE IF NOT EXISTS meeting_teams_activity (
    meeting_id TEXT NOT NULL,
    participant TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('speaking', 'unmuted')),
    start_s REAL NOT NULL,
    end_s REAL NOT NULL,
    FOREIGN KEY (meeting_id) REFERENCES meetings(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_meeting_teams_activity_meeting
    ON meeting_teams_activity(meeting_id);

-- 2. Teams row-level match, kept apart from the voiceprint one
--    (speaker_auto_*) so voiceprint passes that clear and refill their slot
--    never touch it. NULL = no Teams evidence for the row.
ALTER TABLE transcripts ADD COLUMN speaker_teams_id TEXT;
ALTER TABLE transcripts ADD COLUMN speaker_teams_score REAL;
