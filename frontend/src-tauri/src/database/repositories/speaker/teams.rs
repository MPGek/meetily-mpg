//! Teams speaker attribution storage (teams-ui-speaker-names, design D6):
//! the per-meeting activity intervals observed in the Teams call window, the
//! Teams row-level match on transcripts, and `matched_by='teams'` cluster
//! bindings.

use super::SpeakerRepository;
use sqlx::{Error as SqlxError, SqlitePool};

/// One observed interval: `participant` (normalised display name) was
/// speaking, or unmuted, from `start_s` to `end_s` recording seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct TeamsActivityRow {
    pub participant: String,
    pub kind: TeamsActivityKind,
    pub start_s: f64,
    pub end_s: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeamsActivityKind {
    Speaking,
    Unmuted,
}

impl TeamsActivityKind {
    fn as_str(self) -> &'static str {
        match self {
            TeamsActivityKind::Speaking => "speaking",
            TeamsActivityKind::Unmuted => "unmuted",
        }
    }
}

impl SpeakerRepository {
    /// Replace a meeting's stored Teams activity with `rows`.
    pub async fn write_teams_activity(
        pool: &SqlitePool,
        meeting_id: &str,
        rows: &[TeamsActivityRow],
    ) -> Result<(), SqlxError> {
        let mut tx = pool.begin().await?;
        sqlx::query("DELETE FROM meeting_teams_activity WHERE meeting_id = ?")
            .bind(meeting_id)
            .execute(&mut *tx)
            .await?;
        for r in rows {
            sqlx::query(
                "INSERT INTO meeting_teams_activity (meeting_id, participant, kind, start_s, end_s)
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(meeting_id)
            .bind(&r.participant)
            .bind(r.kind.as_str())
            .bind(r.start_s)
            .bind(r.end_s)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await
    }

    /// A meeting's stored Teams activity, ordered by start time. Empty when the
    /// meeting was recorded without Teams observation.
    pub async fn load_teams_activity(
        pool: &SqlitePool,
        meeting_id: &str,
    ) -> Result<Vec<TeamsActivityRow>, SqlxError> {
        let rows: Vec<(String, String, f64, f64)> = sqlx::query_as(
            "SELECT participant, kind, start_s, end_s FROM meeting_teams_activity
             WHERE meeting_id = ? ORDER BY start_s",
        )
        .bind(meeting_id)
        .fetch_all(pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(participant, kind, start_s, end_s)| TeamsActivityRow {
                participant,
                kind: if kind == "unmuted" {
                    TeamsActivityKind::Unmuted
                } else {
                    TeamsActivityKind::Speaking
                },
                start_s,
                end_s,
            })
            .collect())
    }

    /// Record the Teams row-level match on one transcript. Touches only the two
    /// Teams columns. Returns false when the transcript does not exist.
    pub async fn set_transcript_teams_match(
        pool: &SqlitePool,
        transcript_id: &str,
        speaker_id: &str,
        score: f64,
    ) -> Result<bool, SqlxError> {
        let rows = sqlx::query(
            "UPDATE transcripts SET speaker_teams_id = ?, speaker_teams_score = ? WHERE id = ?",
        )
        .bind(speaker_id)
        .bind(score)
        .bind(transcript_id)
        .execute(pool)
        .await?;
        Ok(rows.rows_affected() > 0)
    }

    /// Drop every Teams row-level match of a meeting before a pass refills
    /// them. Voiceprint matches and user overrides are untouched.
    pub async fn clear_meeting_teams_matches(
        pool: &SqlitePool,
        meeting_id: &str,
    ) -> Result<u64, SqlxError> {
        let rows = sqlx::query(
            "UPDATE transcripts SET speaker_teams_id = NULL, speaker_teams_score = NULL, speaker_teams_count = NULL
             WHERE meeting_id = ? AND (speaker_teams_id IS NOT NULL OR speaker_teams_count IS NOT NULL)",
        )
        .bind(meeting_id)
        .execute(pool)
        .await?;
        Ok(rows.rows_affected())
    }

    /// Record how many participants Teams showed speaking over an overlap row
    /// (teams-speaker-turns D4).
    pub async fn set_transcript_teams_count(pool: &SqlitePool, transcript_id: &str, count: i64) -> Result<(), SqlxError> {
        sqlx::query("UPDATE transcripts SET speaker_teams_count = ? WHERE id = ?")
            .bind(count)
            .bind(transcript_id)
            .execute(pool)
            .await?;
        Ok(())
    }

    /// The current Teams row match of one transcript: (speaker id, score).
    pub async fn get_transcript_teams_match(pool: &SqlitePool, transcript_id: &str) -> Result<Option<(String, f64)>, SqlxError> {
        let row: Option<(Option<String>, Option<f64>)> =
            sqlx::query_as("SELECT speaker_teams_id, speaker_teams_score FROM transcripts WHERE id = ?")
                .bind(transcript_id)
                .fetch_optional(pool)
                .await?;
        Ok(row.and_then(|(id, score)| Some((id?, score.unwrap_or(0.0)))))
    }

    /// Bind a cluster to a speaker with `matched_by='teams'` unless the user
    /// bound it. Replaces a voiceprint `'auto'` binding. Returns true when the
    /// binding was written.
    pub async fn set_teams_binding_unless_user(
        pool: &SqlitePool,
        meeting_id: &str,
        cluster_label: &str,
        speaker_id: &str,
        score: f64,
    ) -> Result<bool, SqlxError> {
        let rows = sqlx::query(
            "INSERT INTO meeting_speakers (meeting_id, cluster_label, speaker_id, matched_by, match_score)
             VALUES (?, ?, ?, 'teams', ?)
             ON CONFLICT(meeting_id, cluster_label) DO UPDATE SET
                 speaker_id = excluded.speaker_id,
                 matched_by = 'teams',
                 match_score = excluded.match_score
             WHERE meeting_speakers.matched_by IS NOT 'user'",
        )
        .bind(meeting_id)
        .bind(cluster_label)
        .bind(speaker_id)
        .bind(score)
        .execute(pool)
        .await?;
        Ok(rows.rows_affected() > 0)
    }

    /// A meeting's system-channel rows as (id, cluster label, start, end), the
    /// rows Teams activity can name.
    pub async fn list_system_rows(
        pool: &SqlitePool,
        meeting_id: &str,
    ) -> Result<Vec<(String, Option<String>, Option<f64>, Option<f64>)>, SqlxError> {
        sqlx::query_as(
            "SELECT id, speaker, audio_start_time, audio_end_time FROM transcripts
             WHERE meeting_id = ? AND source_device = 'System' ORDER BY audio_start_time",
        )
        .bind(meeting_id)
        .fetch_all(pool)
        .await
    }

    /// Demote a meeting's Teams cluster bindings back to unbound so a fresh
    /// pass can recompute them (cluster labels change on re-diarization).
    /// User bindings are untouched.
    pub async fn clear_meeting_teams_bindings(
        pool: &SqlitePool,
        meeting_id: &str,
    ) -> Result<u64, SqlxError> {
        let rows = sqlx::query(
            "UPDATE meeting_speakers SET speaker_id = NULL, matched_by = NULL, match_score = NULL
             WHERE meeting_id = ? AND matched_by = 'teams'",
        )
        .bind(meeting_id)
        .execute(pool)
        .await?;
        Ok(rows.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::super::*;
    use sqlx::SqlitePool;

    async fn binding(pool: &SqlitePool, cluster: &str) -> (Option<String>, Option<String>, Option<f64>) {
        let rows = SpeakerRepository::get_meeting_speakers(pool, "m1").await.unwrap();
        let r = rows.iter().find(|r| r.cluster_label == cluster).unwrap();
        (r.speaker_id.clone(), r.matched_by.clone(), r.match_score)
    }

    #[tokio::test]
    async fn teams_binding_never_replaces_a_user_binding() {
        let pool = setup_pool().await;
        insert_meeting(&pool, "m1").await;
        let greg = SpeakerRepository::find_or_create_by_name(&pool, "Greg").await.unwrap();
        let ivan = SpeakerRepository::find_or_create_by_name(&pool, "Ivan").await.unwrap();
        SpeakerRepository::set_user_binding(&pool, "m1", "SPEAKER_30", &greg.id).await.unwrap();

        let wrote = SpeakerRepository::set_teams_binding_unless_user(&pool, "m1", "SPEAKER_30", &ivan.id, 0.94)
            .await
            .unwrap();

        assert!(!wrote);
        assert_eq!(binding(&pool, "SPEAKER_30").await, (Some(greg.id), Some("user".into()), None));
    }

    #[tokio::test]
    async fn teams_binding_replaces_auto_and_survives_a_later_auto_write() {
        let pool = setup_pool().await;
        insert_meeting(&pool, "m1").await;
        let alex = SpeakerRepository::find_or_create_by_name(&pool, "Alex").await.unwrap();
        let ivan = SpeakerRepository::find_or_create_by_name(&pool, "Ivan").await.unwrap();
        SpeakerRepository::set_auto_binding_if_unbound(&pool, "m1", "SPEAKER_30", &alex.id, 0.84)
            .await
            .unwrap();

        SpeakerRepository::set_teams_binding_unless_user(&pool, "m1", "SPEAKER_30", &ivan.id, 0.94)
            .await
            .unwrap();
        // A voiceprint re-match afterwards must not take the cluster back.
        SpeakerRepository::set_auto_binding_if_unbound(&pool, "m1", "SPEAKER_30", &alex.id, 0.9)
            .await
            .unwrap();

        assert_eq!(binding(&pool, "SPEAKER_30").await, (Some(ivan.id), Some("teams".into()), Some(0.94)));
    }

    #[tokio::test]
    async fn activity_round_trips_and_is_replaced_per_meeting() {
        let pool = setup_pool().await;
        insert_meeting(&pool, "m1").await;
        let row = |p: &str, kind, a, b| TeamsActivityRow { participant: p.into(), kind, start_s: a, end_s: b };
        SpeakerRepository::write_teams_activity(&pool, "m1", &[row("Old", TeamsActivityKind::Speaking, 0.0, 1.0)])
            .await
            .unwrap();
        let fresh = vec![
            row("Marina", TeamsActivityKind::Unmuted, 300.0, 310.0),
            row("Ivan", TeamsActivityKind::Speaking, 120.0, 135.0),
        ];
        SpeakerRepository::write_teams_activity(&pool, "m1", &fresh).await.unwrap();

        let loaded = SpeakerRepository::load_teams_activity(&pool, "m1").await.unwrap();
        assert_eq!(loaded, vec![fresh[1].clone(), fresh[0].clone()], "ordered by start, old rows gone");
    }

    #[tokio::test]
    async fn teams_row_matches_are_separate_from_voiceprint_matches() {
        let pool = setup_pool().await;
        insert_meeting(&pool, "m1").await;
        insert_transcript(&pool, "t1", "m1", "SPEAKER_30").await;
        let alex = SpeakerRepository::find_or_create_by_name(&pool, "Alex").await.unwrap();
        let ivan = SpeakerRepository::find_or_create_by_name(&pool, "Ivan").await.unwrap();
        SpeakerRepository::set_transcript_auto_match(&pool, "t1", &alex.id, 0.8).await.unwrap();
        SpeakerRepository::set_transcript_teams_match(&pool, "t1", &ivan.id, 0.94).await.unwrap();

        SpeakerRepository::clear_meeting_auto_matches(&pool, "m1").await.unwrap();
        let teams: Option<String> = sqlx::query_scalar("SELECT speaker_teams_id FROM transcripts WHERE id = 't1'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(teams.as_deref(), Some(ivan.id.as_str()), "voiceprint clear keeps the Teams match");

        SpeakerRepository::clear_meeting_teams_matches(&pool, "m1").await.unwrap();
        let teams: Option<String> = sqlx::query_scalar("SELECT speaker_teams_id FROM transcripts WHERE id = 't1'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(teams, None);
    }

    #[tokio::test]
    async fn binding_rebuild_migration_keeps_rows_and_accepts_teams() {
        let pool = setup_pool().await;
        insert_meeting(&pool, "m1").await;
        let alice = SpeakerRepository::find_or_create_by_name(&pool, "Alice").await.unwrap();
        SpeakerRepository::set_user_binding(&pool, "m1", "SPEAKER_00", &alice.id).await.unwrap();
        SpeakerRepository::set_auto_binding_if_unbound(&pool, "m1", "SPEAKER_01", &alice.id, 0.78)
            .await
            .unwrap();

        // Re-run the table rebuild on a populated table, as an upgrade would.
        sqlx::raw_sql(include_str!("../../../../migrations/20261110000001_allow_teams_cluster_binding.sql"))
            .execute(&pool)
            .await
            .unwrap();

        assert_eq!(binding(&pool, "SPEAKER_00").await, (Some(alice.id.clone()), Some("user".into()), None));
        assert_eq!(binding(&pool, "SPEAKER_01").await, (Some(alice.id.clone()), Some("auto".into()), Some(0.78)));
        SpeakerRepository::set_teams_binding_unless_user(&pool, "m1", "SPEAKER_02", &alice.id, 0.7)
            .await
            .unwrap();
        let bogus = sqlx::query(
            "INSERT INTO meeting_speakers (meeting_id, cluster_label, matched_by) VALUES ('m1', 'SPEAKER_09', 'bogus')",
        )
        .execute(&pool)
        .await;
        assert!(bogus.is_err(), "the CHECK still rejects unknown provenance");
    }

    #[tokio::test]
    async fn clearing_teams_bindings_leaves_user_and_auto() {
        let pool = setup_pool().await;
        insert_meeting(&pool, "m1").await;
        let a = SpeakerRepository::find_or_create_by_name(&pool, "A").await.unwrap();
        SpeakerRepository::set_user_binding(&pool, "m1", "SPEAKER_00", &a.id).await.unwrap();
        SpeakerRepository::set_auto_binding_if_unbound(&pool, "m1", "SPEAKER_01", &a.id, 0.8).await.unwrap();
        SpeakerRepository::set_teams_binding_unless_user(&pool, "m1", "SPEAKER_02", &a.id, 0.9).await.unwrap();

        assert_eq!(SpeakerRepository::clear_meeting_teams_bindings(&pool, "m1").await.unwrap(), 1);
        assert_eq!(binding(&pool, "SPEAKER_00").await.1.as_deref(), Some("user"));
        assert_eq!(binding(&pool, "SPEAKER_01").await.1.as_deref(), Some("auto"));
        assert_eq!(binding(&pool, "SPEAKER_02").await, (None, None, None));
    }
}
