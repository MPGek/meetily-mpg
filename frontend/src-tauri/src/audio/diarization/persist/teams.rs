//! Stop-time Teams attribution pass (teams-ui-speaker-names D7): names a
//! meeting's system rows and clusters from its stored Teams activity. Runs at
//! live-session persist, at re-match and after an offline pass, always below
//! user decisions (user bindings and overrides are applied after it, and
//! `set_teams_binding_unless_user` never replaces them).

use crate::audio::meeting_ui::teams::activity::Timeline;
use crate::audio::meeting_ui::teams::attribution::{attribute, RowWindow};
use crate::database::repositories::speaker::SpeakerRepository;
use sqlx::SqlitePool;
use std::collections::HashMap;

/// (rows named, clusters bound). A meeting without stored activity returns
/// (0, 0) and is left untouched.
pub(crate) async fn attribute_from_teams(pool: &SqlitePool, meeting_id: &str) -> Result<(usize, usize), String> {
    let activity = SpeakerRepository::load_teams_activity(pool, meeting_id)
        .await
        .map_err(|e| format!("Failed to load Teams activity: {}", e))?;
    if activity.is_empty() {
        return Ok((0, 0));
    }
    let timeline = Timeline::from_rows(&activity, None);
    let rows: Vec<RowWindow> = SpeakerRepository::list_system_rows(pool, meeting_id)
        .await
        .map_err(|e| format!("Failed to list system rows: {}", e))?
        .into_iter()
        .filter_map(|(id, cluster, start, end)| Some(RowWindow { id, cluster, start: start?, end: end? }))
        .collect();
    let result = attribute(&rows, &timeline);

    // Teams display name -> registry speaker id, created when missing.
    let mut ids: HashMap<String, String> = HashMap::new();
    for name in result.rows.iter().chain(&result.clusters).map(|n| n.participant.clone()) {
        if !ids.contains_key(&name) {
            let id = registry_speaker_for(pool, &name)
                .await
                .map_err(|e| format!("Failed to map Teams participant '{}': {}", name, e))?;
            ids.insert(name, id);
        }
    }

    SpeakerRepository::clear_meeting_teams_matches(pool, meeting_id)
        .await
        .map_err(|e| format!("Failed to clear Teams row matches: {}", e))?;
    for n in &result.rows {
        SpeakerRepository::set_transcript_teams_match(pool, &n.key, &ids[&n.participant], n.share)
            .await
            .map_err(|e| format!("Failed to write Teams row match: {}", e))?;
    }
    SpeakerRepository::clear_meeting_teams_bindings(pool, meeting_id)
        .await
        .map_err(|e| format!("Failed to clear Teams bindings: {}", e))?;
    let mut bound = 0;
    for n in &result.clusters {
        if SpeakerRepository::set_teams_binding_unless_user(pool, meeting_id, &n.key, &ids[&n.participant], n.share)
            .await
            .map_err(|e| format!("Failed to write Teams binding: {}", e))?
        {
            bound += 1;
        }
    }
    crate::audio::meeting_ui::teams::observer::session_log(&format!(
        "Teams attribution for {}: {} system row(s) of {} named, {} cluster(s) bound",
        meeting_id,
        result.rows.len(),
        rows.len(),
        bound
    ));
    Ok((result.rows.len(), bound))
}

/// The registry speaker for a normalised Teams name ("Gregory Piskun"):
/// an existing speaker under that name or under the "Piskun, Gregory"
/// spelling Teams uses, else a new one under the normalised name (design D9).
async fn registry_speaker_for(pool: &SqlitePool, name: &str) -> Result<String, sqlx::Error> {
    if let Some(s) = SpeakerRepository::find_by_name(pool, name).await? {
        return Ok(s.id);
    }
    if let Some(alt) = crate::audio::meeting_ui::teams::names::lastname_first(name) {
        if let Some(s) = SpeakerRepository::find_by_name(pool, &alt).await? {
            return Ok(s.id);
        }
    }
    Ok(SpeakerRepository::find_or_create_by_name(pool, name).await?.id)
}

/// Best-effort wrapper: Teams names refine the meeting; failing to compute
/// them must not fail the pass that called this.
pub(crate) async fn attribute_from_teams_logged(pool: &SqlitePool, meeting_id: &str) {
    if let Err(e) = attribute_from_teams(pool, meeting_id).await {
        crate::audio::meeting_ui::teams::observer::session_log(&format!(
            "Teams attribution failed for {}; names stay as they were: {}",
            meeting_id, e
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::diarization::config::TEAMS_DISPLAY_LAG_S as LAG;
    use crate::database::models::Transcript;
    use crate::database::repositories::speaker::{TeamsActivityKind, TeamsActivityRow};
    use sqlx::sqlite::SqlitePoolOptions;

    async fn setup_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        sqlx::query("INSERT INTO meetings (id, title, created_at, updated_at) VALUES ('m1', 'M', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')")
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    async fn row(pool: &SqlitePool, id: &str, cluster: &str, a: f64, b: f64, device: &str) {
        sqlx::query(
            "INSERT INTO transcripts (id, meeting_id, transcript, timestamp, speaker, audio_start_time, audio_end_time, source_device)
             VALUES (?, 'm1', 'text', '2026-01-01T00:00:00Z', ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(cluster)
        .bind(a)
        .bind(b)
        .bind(device)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn displayed(pool: &SqlitePool, id: &str) -> (Option<String>, Option<String>) {
        let t: Transcript = sqlx::query_as(&format!(
            "{} WHERE t.id = ?",
            crate::database::repositories::meeting::TRANSCRIPT_DISPLAY_SELECT
        ))
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
        (t.speaker_label, t.speaker_matched_by)
    }

    fn speak(p: &str, a: f64, b: f64) -> TeamsActivityRow {
        TeamsActivityRow { participant: p.into(), kind: TeamsActivityKind::Speaking, start_s: a + LAG, end_s: b + LAG }
    }

    /// The spike case end to end: a voiceprint auto binding to Alex is
    /// replaced by Ivan, an unknown participant who gets a registry row.
    #[tokio::test]
    async fn names_rows_and_binds_the_cluster_over_a_voiceprint_guess() {
        let pool = setup_pool().await;
        row(&pool, "r1", "SPEAKER_30", 132.0, 147.3, "System").await;
        row(&pool, "r2", "SPEAKER_30", 147.3, 150.4, "System").await;
        row(&pool, "mic", "MIC_SPEAKER_00", 132.0, 140.0, "Microphone").await;
        let alex = SpeakerRepository::find_or_create_by_name(&pool, "Alex Shingel").await.unwrap();
        SpeakerRepository::set_auto_binding_if_unbound(&pool, "m1", "SPEAKER_30", &alex.id, 0.84).await.unwrap();
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak("Ivan Auchynnikau", 132.0, 151.0)]).await.unwrap();

        assert_eq!(attribute_from_teams(&pool, "m1").await.unwrap(), (2, 1));

        assert_eq!(displayed(&pool, "r1").await, (Some("Ivan Auchynnikau".into()), Some("teams".into())));
        let ivan = SpeakerRepository::find_by_name(&pool, "ivan auchynnikau").await.unwrap();
        assert!(ivan.is_some(), "the unknown participant was created");
        let mic: Option<String> = sqlx::query_scalar("SELECT speaker_teams_id FROM transcripts WHERE id = 'mic'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(mic, None, "microphone rows are never named from Teams");
    }

    #[tokio::test]
    async fn a_user_binding_outranks_teams() {
        let pool = setup_pool().await;
        row(&pool, "r1", "SPEAKER_30", 0.0, 10.0, "System").await;
        let greg = SpeakerRepository::find_or_create_by_name(&pool, "Greg").await.unwrap();
        SpeakerRepository::set_user_binding(&pool, "m1", "SPEAKER_30", &greg.id).await.unwrap();
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak("Ivan", 0.0, 10.0)]).await.unwrap();

        attribute_from_teams(&pool, "m1").await.unwrap();

        assert_eq!(displayed(&pool, "r1").await, (Some("Greg".into()), Some("user".into())));
    }

    #[tokio::test]
    async fn a_meeting_without_activity_is_untouched() {
        let pool = setup_pool().await;
        row(&pool, "r1", "SPEAKER_00", 0.0, 10.0, "System").await;
        let greg = SpeakerRepository::find_or_create_by_name(&pool, "Greg").await.unwrap();
        SpeakerRepository::set_auto_binding_if_unbound(&pool, "m1", "SPEAKER_00", &greg.id, 0.8).await.unwrap();

        assert_eq!(attribute_from_teams(&pool, "m1").await.unwrap(), (0, 0));
        assert_eq!(displayed(&pool, "r1").await, (Some("Greg".into()), Some("auto".into())));
    }

    /// 5.2: re-match and the offline pass refresh row matches through
    /// `refresh_transcript_row_matches`, which must re-run the Teams pass.
    #[tokio::test]
    async fn the_shared_refresh_reattributes_from_stored_activity() {
        let pool = setup_pool().await;
        row(&pool, "r1", "SPEAKER_04", 0.0, 10.0, "System").await;
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak("Ivan", 0.0, 10.0)]).await.unwrap();

        crate::audio::diarization::persist::clusters::refresh_transcript_row_matches(&pool, "m1")
            .await
            .unwrap();

        assert_eq!(displayed(&pool, "r1").await, (Some("Ivan".into()), Some("teams".into())));
    }

    /// 5.3: a decorated Teams name reuses the registry speaker of that name,
    /// case-insensitively, instead of creating a second one.
    #[tokio::test]
    async fn a_decorated_name_maps_to_the_existing_speaker() {
        use crate::audio::meeting_ui::teams::names::normalize_name;
        let pool = setup_pool().await;
        row(&pool, "r1", "SPEAKER_00", 0.0, 10.0, "System").await;
        let pavel = SpeakerRepository::find_or_create_by_name(&pool, "pavel krylatov").await.unwrap();
        let observed = normalize_name("Pavel Krylatov External unfamiliar");
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak(&observed, 0.0, 10.0)]).await.unwrap();

        attribute_from_teams(&pool, "m1").await.unwrap();

        let teams_id: Option<String> = sqlx::query_scalar("SELECT speaker_teams_id FROM transcripts WHERE id = 'r1'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(teams_id.as_deref(), Some(pavel.id.as_str()));
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM speakers").fetch_one(&pool).await.unwrap();
        assert_eq!(count, 1, "no duplicate speaker");
    }

    /// A "Lastname, Firstname" speaker already in the registry is reused for
    /// the normalised "Gregory Piskun"; otherwise the normalised name is created.
    #[tokio::test]
    async fn lastname_first_registry_names_are_reused() {
        let pool = setup_pool().await;
        row(&pool, "r1", "SPEAKER_00", 0.0, 10.0, "System").await;
        let existing = SpeakerRepository::find_or_create_by_name(&pool, "piskun, gregory").await.unwrap();
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak("Gregory Piskun", 0.0, 10.0)]).await.unwrap();

        attribute_from_teams(&pool, "m1").await.unwrap();

        let teams_id: Option<String> = sqlx::query_scalar("SELECT speaker_teams_id FROM transcripts WHERE id = 'r1'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(teams_id.as_deref(), Some(existing.id.as_str()));
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM speakers").fetch_one(&pool).await.unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn a_new_lastname_first_participant_is_created_first_name_first() {
        let pool = setup_pool().await;
        row(&pool, "r1", "SPEAKER_00", 0.0, 10.0, "System").await;
        let observed = crate::audio::meeting_ui::teams::names::normalize_name("Piskun, Gregory");
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak(&observed, 0.0, 10.0)]).await.unwrap();

        attribute_from_teams(&pool, "m1").await.unwrap();

        assert_eq!(displayed(&pool, "r1").await, (Some("Gregory Piskun".into()), Some("teams".into())));
    }

    /// Offline re-diarization relabels clusters: the pass must rebind the new
    /// labels from the stored activity and drop bindings of vanished ones.
    #[tokio::test]
    async fn rerun_after_relabelling_follows_the_new_clusters() {
        let pool = setup_pool().await;
        row(&pool, "r1", "SPEAKER_30", 0.0, 10.0, "System").await;
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak("Ivan", 0.0, 10.0)]).await.unwrap();
        attribute_from_teams(&pool, "m1").await.unwrap();

        // The offline pass rewrote the row's cluster label.
        sqlx::query("UPDATE transcripts SET speaker = 'SPEAKER_02' WHERE id = 'r1'").execute(&pool).await.unwrap();
        attribute_from_teams(&pool, "m1").await.unwrap();

        let bindings = SpeakerRepository::get_meeting_speakers(&pool, "m1").await.unwrap();
        let by = |label: &str| bindings.iter().find(|b| b.cluster_label == label).and_then(|b| b.matched_by.clone());
        assert_eq!(by("SPEAKER_02").as_deref(), Some("teams"));
        assert_eq!(by("SPEAKER_30"), None, "the vanished cluster keeps no Teams binding");
        assert_eq!(displayed(&pool, "r1").await, (Some("Ivan".into()), Some("teams".into())));
    }
}
