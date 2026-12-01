-- Migration: Teams speaker turns (change: teams-speaker-turns, design D4/D5)
--
-- 1. A registry speaker that is a meeting-room account (several people behind
--    one Teams tile). Its speech is named by voiceprint, not by the account.
ALTER TABLE speakers ADD COLUMN is_room INTEGER NOT NULL DEFAULT 0;

-- 2. How many participants Teams showed speaking over a system row, when two
--    or more (an overlap row). NULL for single-speaker and unobserved rows.
ALTER TABLE transcripts ADD COLUMN speaker_teams_count INTEGER;
