-- Migration: voiceprints enrolled from Teams activity (change: teams-solo-voiceprints, design D5)
--
-- 1 = enrolled at a recording's stop from speech where Teams showed only that
-- participant speaking. 0 = from a user action, or stored before this change.
ALTER TABLE speaker_embeddings ADD COLUMN from_teams INTEGER NOT NULL DEFAULT 0;
