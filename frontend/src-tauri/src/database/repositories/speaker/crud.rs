//! Speaker registry CRUD and the per-meeting expected-speaker allowlist.

use super::SpeakerRepository;
use crate::database::models::{MeetingExpectedSpeaker, Speaker};
use chrono::Utc;
use sqlx::{Error as SqlxError, SqlitePool};
use uuid::Uuid;

impl SpeakerRepository {
    // ===== Speakers CRUD =====

    /// List all registry speakers ordered by name (for the editor dropdown).
    pub async fn list_speakers(pool: &SqlitePool) -> Result<Vec<Speaker>, SqlxError> {
        sqlx::query_as::<_, Speaker>(
            "SELECT id, name, is_me, created_at, updated_at, is_room FROM speakers ORDER BY name COLLATE NOCASE ASC",
        )
        .fetch_all(pool)
        .await
    }

    /// Fetch a single speaker by id.
    pub async fn get_speaker(pool: &SqlitePool, id: &str) -> Result<Option<Speaker>, SqlxError> {
        sqlx::query_as::<_, Speaker>(
            "SELECT id, name, is_me, created_at, updated_at, is_room FROM speakers WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(pool)
        .await
    }

    /// Find an existing speaker by case-insensitive name, or create one.
    /// Idempotent: repeated calls with the same name (any casing) return the
    /// same row. Honors the case-insensitive uniqueness index.
    pub async fn find_or_create_by_name(
        pool: &SqlitePool,
        name: &str,
    ) -> Result<Speaker, SqlxError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(SqlxError::Protocol("speaker name cannot be empty".into()));
        }

        if let Some(existing) = Self::find_by_name(pool, trimmed).await? {
            return Ok(existing);
        }

        let id = format!("speaker-{}", Uuid::new_v4());
        let now = Utc::now();
        match sqlx::query(
            "INSERT INTO speakers (id, name, is_me, created_at, updated_at) VALUES (?, ?, 0, ?, ?)",
        )
        .bind(&id)
        .bind(trimmed)
        .bind(now)
        .bind(now)
        .execute(pool)
        .await
        {
            Ok(_) => Self::get_speaker(pool, &id)
                .await?
                .ok_or_else(|| SqlxError::Protocol("inserted speaker not found".into())),
            Err(SqlxError::Database(e)) if e.is_unique_violation() => {
                // A concurrent insert won the race; return that row.
                Self::find_by_name(pool, trimmed)
                    .await?
                    .ok_or_else(|| SqlxError::Protocol("unique speaker vanished after race".into()))
            }
            Err(e) => Err(e),
        }
    }

    /// Case-insensitive name lookup.
    pub async fn find_by_name(pool: &SqlitePool, name: &str) -> Result<Option<Speaker>, SqlxError> {
        sqlx::query_as::<_, Speaker>(
            "SELECT id, name, is_me, created_at, updated_at, is_room FROM speakers WHERE name = ? COLLATE NOCASE LIMIT 1",
        )
        .bind(name)
        .fetch_optional(pool)
        .await
    }

    /// Globally rename a speaker. A single-row update; all meetings display
    /// the new name via the read-time join (no per-meeting propagation needed).
    pub async fn rename_speaker(
        pool: &SqlitePool,
        speaker_id: &str,
        new_name: &str,
    ) -> Result<bool, SqlxError> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(SqlxError::Protocol("speaker name cannot be empty".into()));
        }
        let now = Utc::now();
        let rows = sqlx::query("UPDATE speakers SET name = ?, updated_at = ? WHERE id = ?")
            .bind(trimmed)
            .bind(now)
            .bind(speaker_id)
            .execute(pool)
            .await?;
        Ok(rows.rows_affected() > 0)
    }

    /// Delete a speaker from the registry (design D1): demote its user/teams
    /// bindings to auto and clear transcript references (no FK reaches them),
    /// then `replace_speaker` → None unbinds every cluster, drops prototypes and
    /// re-matches; the row delete cascades expected-speaker entries. Each step
    /// is idempotent, so a retry after a partial failure finishes the job.
    /// Returns false when the speaker does not exist.
    pub async fn delete_speaker(pool: &SqlitePool, speaker_id: &str) -> Result<bool, SqlxError> {
        let mut tx = pool.begin().await?;
        sqlx::query("UPDATE meeting_speakers SET matched_by = 'auto' WHERE speaker_id = ?")
            .bind(speaker_id)
            .execute(&mut *tx)
            .await?;
        for sql in [
            "UPDATE transcripts SET speaker_override_id = NULL WHERE speaker_override_id = ?",
            "UPDATE transcripts SET speaker_teams_id = NULL, speaker_teams_score = NULL WHERE speaker_teams_id = ?",
            "UPDATE transcripts SET speaker_auto_id = NULL, speaker_auto_score = NULL WHERE speaker_auto_id = ?",
        ] {
            sqlx::query(sql).bind(speaker_id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Self::replace_speaker(pool, speaker_id, None).await?;
        let rows = sqlx::query("DELETE FROM speakers WHERE id = ?")
            .bind(speaker_id)
            .execute(pool)
            .await?;
        Ok(rows.rows_affected() > 0)
    }

    /// Mark or unmark a speaker as a meeting-room account
    /// (teams-speaker-turns D5). Returns false when the speaker does not exist.
    pub async fn set_speaker_room(pool: &SqlitePool, speaker_id: &str, is_room: bool) -> Result<bool, SqlxError> {
        let rows = sqlx::query("UPDATE speakers SET is_room = ?, updated_at = ? WHERE id = ?")
            .bind(is_room)
            .bind(Utc::now())
            .bind(speaker_id)
            .execute(pool)
            .await?;
        Ok(rows.rows_affected() > 0)
    }

    /// Names of the speakers marked as meeting rooms.
    pub async fn room_speaker_names(pool: &SqlitePool) -> Result<Vec<String>, SqlxError> {
        sqlx::query_scalar("SELECT name FROM speakers WHERE is_room = 1").fetch_all(pool).await
    }

    // ===== Expected speakers =====

    /// Replace the expected-speaker allowlist for a meeting with the given set.
    /// An empty set means recognition matches against ALL registry speakers.
    pub async fn set_expected_speakers(
        pool: &SqlitePool,
        meeting_id: &str,
        speaker_ids: &[String],
    ) -> Result<(), SqlxError> {
        let mut tx = pool.begin().await?;
        sqlx::query("DELETE FROM meeting_expected_speakers WHERE meeting_id = ?")
            .bind(meeting_id)
            .execute(&mut *tx)
            .await?;
        for id in speaker_ids {
            sqlx::query(
                "INSERT OR IGNORE INTO meeting_expected_speakers (meeting_id, speaker_id) VALUES (?, ?)",
            )
            .bind(meeting_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Read the expected-speaker ids for a meeting.
    pub async fn get_expected_speakers(
        pool: &SqlitePool,
        meeting_id: &str,
    ) -> Result<Vec<String>, SqlxError> {
        let rows = sqlx::query_as::<_, MeetingExpectedSpeaker>(
            "SELECT meeting_id, speaker_id FROM meeting_expected_speakers WHERE meeting_id = ?",
        )
        .bind(meeting_id)
        .fetch_all(pool)
        .await?;
        Ok(rows.into_iter().map(|r| r.speaker_id).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::super::*;

    #[tokio::test]
    async fn find_or_create_is_idempotent_and_case_insensitive() {
        let pool = setup_pool().await;

        let a = SpeakerRepository::find_or_create_by_name(&pool, "Alice")
            .await
            .unwrap();
        let a2 = SpeakerRepository::find_or_create_by_name(&pool, "alice")
            .await
            .unwrap();
        assert_eq!(a.id, a2.id, "case-insensitive lookup returns same row");

        let b = SpeakerRepository::find_or_create_by_name(&pool, "Bob")
            .await
            .unwrap();
        assert_ne!(a.id, b.id, "distinct names create distinct speakers");

        let list = SpeakerRepository::list_speakers(&pool).await.unwrap();
        assert_eq!(list.len(), 2);
    }

    #[tokio::test]
    async fn delete_speaker_unbinds_meetings_and_drops_prototypes() {
        let pool = setup_pool().await;
        insert_meeting(&pool, "m1").await;
        let a = SpeakerRepository::find_or_create_by_name(&pool, "Piskun").await.unwrap();
        let bob = SpeakerRepository::find_or_create_by_name(&pool, "Bob").await.unwrap();
        // Three clusters with the same voice: 00 auto-bound and 01 user-bound to
        // Piskun, 02 user-bound to Bob; both speakers enrolled from it.
        for cluster in ["SPEAKER_00", "SPEAKER_01", "SPEAKER_02"] {
            let e = emb(&[0.1; 4]);
            SpeakerRepository::write_cluster_cache(
                &pool,
                "m1",
                cluster,
                "mic",
                &e,
                &[Exemplar { embedding: e.clone(), duration_secs: 1.0, start_secs: Some(1.0), end_secs: Some(2.0) }],
                SPEAKER_EMBEDDING_MODEL,
            )
            .await
            .unwrap();
        }
        SpeakerRepository::set_auto_binding_if_unbound(&pool, "m1", "SPEAKER_00", &a.id, 0.9).await.unwrap();
        SpeakerRepository::set_user_binding(&pool, "m1", "SPEAKER_01", &a.id).await.unwrap();
        SpeakerRepository::set_user_binding(&pool, "m1", "SPEAKER_02", &bob.id).await.unwrap();
        SpeakerRepository::enroll_cluster(&pool, "m1", "SPEAKER_00", &a.id).await.unwrap();
        SpeakerRepository::enroll_cluster(&pool, "m1", "SPEAKER_02", &bob.id).await.unwrap();
        // A Teams-bound cluster with no cached centroid stays anonymous.
        sqlx::query("INSERT INTO meeting_speakers (meeting_id, cluster_label, speaker_id, matched_by) VALUES ('m1', 'SPEAKER_03', ?, 'teams')")
            .bind(&a.id)
            .execute(&pool)
            .await
            .unwrap();
        for (t, col) in [("t1", "speaker_override_id"), ("t2", "speaker_teams_id"), ("t3", "speaker_auto_id")] {
            insert_transcript(&pool, t, "m1", "SPEAKER_00").await;
            sqlx::query(&format!("UPDATE transcripts SET {col} = ? WHERE id = ?"))
                .bind(&a.id)
                .bind(t)
                .execute(&pool)
                .await
                .unwrap();
        }
        SpeakerRepository::set_expected_speakers(&pool, "m1", &[a.id.clone()]).await.unwrap();

        assert!(SpeakerRepository::delete_speaker(&pool, &a.id).await.unwrap());

        assert!(SpeakerRepository::get_speaker(&pool, &a.id).await.unwrap().is_none());
        let prototypes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM speaker_embeddings WHERE speaker_id = ?")
            .bind(&a.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(prototypes, 0);
        let rows = SpeakerRepository::get_meeting_speakers(&pool, "m1").await.unwrap();
        let binding = |label: &str| {
            let r = rows.iter().find(|r| r.cluster_label == label).unwrap();
            (r.speaker_id.clone(), r.matched_by.clone())
        };
        assert_eq!(binding("SPEAKER_00").0.as_deref(), Some(bob.id.as_str()), "auto cluster re-matched");
        assert_eq!(binding("SPEAKER_01").0.as_deref(), Some(bob.id.as_str()), "user cluster re-matched too");
        assert_eq!(binding("SPEAKER_02"), (Some(bob.id.clone()), Some("user".to_string())), "other bindings untouched");
        let (sp03, by03) = binding("SPEAKER_03");
        assert!(sp03.is_none() && !matches!(by03.as_deref(), Some("user" | "teams")), "no provenance left for a gone person");
        let refs: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM transcripts WHERE ? IN (speaker_override_id, speaker_teams_id, speaker_auto_id)",
        )
        .bind(&a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(refs, 0, "no transcript row points at the deleted speaker");
        assert!(SpeakerRepository::get_expected_speakers(&pool, "m1").await.unwrap().is_empty());
        assert!(!SpeakerRepository::delete_speaker(&pool, &a.id).await.unwrap());
    }

    #[tokio::test]
    async fn rename_speaker_updates_name() {
        let pool = setup_pool().await;
        let a = SpeakerRepository::find_or_create_by_name(&pool, "Alice")
            .await
            .unwrap();
        assert!(
            SpeakerRepository::rename_speaker(&pool, &a.id, "Alice Smith")
                .await
                .unwrap()
        );
        let found = SpeakerRepository::find_by_name(&pool, "alice smith")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.id, a.id);
        assert_eq!(found.name, "Alice Smith");
    }

    #[tokio::test]
    async fn expected_speakers_round_trip() {
        let pool = setup_pool().await;
        insert_meeting(&pool, "m1").await;
        let alice = SpeakerRepository::find_or_create_by_name(&pool, "Alice")
            .await
            .unwrap();
        let bob = SpeakerRepository::find_or_create_by_name(&pool, "Bob")
            .await
            .unwrap();

        SpeakerRepository::set_expected_speakers(&pool, "m1", &[alice.id.clone(), bob.id.clone()])
            .await
            .unwrap();
        let mut ids = SpeakerRepository::get_expected_speakers(&pool, "m1")
            .await
            .unwrap();
        ids.sort();
        let mut expected = vec![alice.id, bob.id];
        expected.sort();
        assert_eq!(ids, expected);

        // Empty set = match-all.
        SpeakerRepository::set_expected_speakers(&pool, "m1", &[])
            .await
            .unwrap();
        assert!(SpeakerRepository::get_expected_speakers(&pool, "m1")
            .await
            .unwrap()
            .is_empty());
    }
}
