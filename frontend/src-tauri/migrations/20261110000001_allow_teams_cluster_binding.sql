-- Migration: 'teams' provenance for cluster bindings
-- (change: teams-ui-speaker-names, design D6)
--
-- SQLite cannot alter a CHECK, so meeting_speakers is rebuilt with the same
-- columns and keys. Nothing references meeting_speakers and it has no
-- indexes or triggers of its own. Safe to re-run.
CREATE TABLE meeting_speakers_new (
    meeting_id TEXT NOT NULL,
    cluster_label TEXT NOT NULL,
    speaker_id TEXT,
    centroid BLOB,
    channel TEXT CHECK (channel IS NULL OR channel IN ('mic', 'system')),
    matched_by TEXT CHECK (matched_by IN ('auto', 'teams', 'user') OR matched_by IS NULL),
    match_score REAL,
    PRIMARY KEY (meeting_id, cluster_label),
    FOREIGN KEY (meeting_id) REFERENCES meetings(id) ON DELETE CASCADE,
    FOREIGN KEY (speaker_id) REFERENCES speakers(id) ON DELETE SET NULL
);
INSERT INTO meeting_speakers_new
    (meeting_id, cluster_label, speaker_id, centroid, channel, matched_by, match_score)
SELECT meeting_id, cluster_label, speaker_id, centroid, channel, matched_by, match_score
FROM meeting_speakers;
DROP TABLE meeting_speakers;
ALTER TABLE meeting_speakers_new RENAME TO meeting_speakers;
