//! Stop-time Teams attribution pass (teams-ui-speaker-names D7): names a
//! meeting's system rows and clusters from its stored Teams activity. Runs at
//! live-session persist, at re-match and after an offline pass, always below
//! user decisions (user bindings and overrides are applied after it, and
//! `set_teams_binding_unless_user` never replaces them).

use super::super::core::timeline::{split_tokens_by_speaker, LabeledSpan};
use crate::audio::meeting_ui::teams::activity::Timeline;
use crate::audio::meeting_ui::teams::activity_file::{self, ActivityFile};
use crate::database::repositories::speaker::TeamsActivityRow;
use std::path::PathBuf;
use crate::audio::token_assignment::Token;
use crate::audio::diarization::identity::matching::{cosine_similarity, Prototype};
use crate::audio::meeting_ui::teams::attribution::{attribute, choose_overlap, turn_spans, RowWindow};
use crate::database::repositories::speaker::SpeakerRepository;
use sqlx::SqlitePool;
use std::collections::HashMap;

/// The meeting's folder, when it has one.
async fn meeting_folder(pool: &SqlitePool, meeting_id: &str) -> Result<Option<PathBuf>, String> {
    let folder: Option<Option<String>> = sqlx::query_scalar("SELECT folder_path FROM meetings WHERE id = ?")
        .bind(meeting_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| format!("Failed to read the meeting folder: {}", e))?;
    Ok(folder.flatten().filter(|f| !f.is_empty()).map(PathBuf::from).filter(|p| p.is_dir()))
}

/// Save the observed activity as `teams-activity.json` in the meeting folder
/// (teams-speaker-turns D6).
pub(crate) async fn write_activity_file(pool: &SqlitePool, meeting_id: &str, file: &ActivityFile) -> Result<(), String> {
    let folder = meeting_folder(pool, meeting_id).await?.ok_or("the meeting has no folder")?;
    activity_file::write_atomic(&folder, file)
}

/// The meeting's Teams activity, keeping the database and the folder's file
/// in step (D6): with no rows in the database the file is imported; with
/// rows but no file the file is written from them. A bad file is logged and
/// treated as no activity.
pub(crate) async fn ensure_activity(pool: &SqlitePool, meeting_id: &str) -> Result<Vec<TeamsActivityRow>, String> {
    let rows = SpeakerRepository::load_teams_activity(pool, meeting_id)
        .await
        .map_err(|e| format!("Failed to load Teams activity: {}", e))?;
    let Some(folder) = meeting_folder(pool, meeting_id).await? else { return Ok(rows) };
    let log = crate::audio::meeting_ui::teams::observer::session_log;
    if !rows.is_empty() {
        if !folder.join(activity_file::FILE_NAME).exists() {
            match activity_file::write_atomic(&folder, &ActivityFile::from_rows(&rows)) {
                Ok(()) => log(&format!("Wrote {} for {} from its stored intervals", activity_file::FILE_NAME, meeting_id)),
                Err(e) => log(&format!("Could not write {} for {}: {}", activity_file::FILE_NAME, meeting_id, e)),
            }
        }
        return Ok(rows);
    }
    match activity_file::read(&folder) {
        Ok(Some(file)) => {
            let restored = file.rows();
            SpeakerRepository::write_teams_activity(pool, meeting_id, &restored)
                .await
                .map_err(|e| format!("Failed to store restored Teams activity: {}", e))?;
            log(&format!("Restored Teams activity for {} from {} ({} intervals)", meeting_id, activity_file::FILE_NAME, restored.len()));
            Ok(restored)
        }
        Ok(None) => Ok(rows),
        Err(e) => {
            log(&format!("Ignoring Teams activity of {}: {}", meeting_id, e));
            Ok(rows)
        }
    }
}

/// A system-channel embedding: (start s, end s, vector).
pub(crate) type SysEmbedding = (f32, f32, Vec<f32>);

/// Meeting-local prototypes per candidate (D4b): at most this many.
const MAX_LOCAL_PROTOTYPES: usize = 32;
/// An embedding counts as a participant's own audio when at least this share
/// of it lies in that participant's single-speaker stretch.
const LOCAL_MIN_INSIDE: f32 = 0.8;

/// (rows named, clusters bound). A meeting without stored activity returns
/// (0, 0) and is left untouched. Overlap rows are decided from the meeting's
/// cached system embeddings.
pub(crate) async fn attribute_from_teams(pool: &SqlitePool, meeting_id: &str) -> Result<(usize, usize), String> {
    attribute_from_teams_with(pool, meeting_id, None).await
}

/// As [`attribute_from_teams`], deciding overlap rows from `sys_embeddings`
/// when given (a live session's chunk embeddings at stop).
pub(crate) async fn attribute_from_teams_with(
    pool: &SqlitePool,
    meeting_id: &str,
    sys_embeddings: Option<&[SysEmbedding]>,
) -> Result<(usize, usize), String> {
    let activity = ensure_activity(pool, meeting_id).await?;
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
    let names = result.rows.iter().chain(&result.clusters).map(|n| n.participant.clone());
    for name in names.chain(result.overlaps.iter().flat_map(|o| o.candidates.clone())) {
        if !ids.contains_key(&name) {
            let id = registry_speaker_for(pool, &name)
                .await
                .map_err(|e| format!("Failed to map Teams participant '{}': {}", name, e))?;
            ids.insert(name, id);
        }
    }

    // Meeting rooms (D5): named by voice; the account name only as a last
    // resort for rows no voiceprint matched.
    let room_ids: Vec<String> = sqlx::query_scalar("SELECT id FROM speakers WHERE is_room = 1")
        .fetch_all(pool)
        .await
        .map_err(|e| format!("Failed to load meeting rooms: {}", e))?;
    let is_room = |participant: &str| room_ids.contains(&ids[participant]);
    let voice_named: Vec<String> =
        sqlx::query_scalar(
            "SELECT t.id FROM transcripts t
             LEFT JOIN meeting_speakers ms ON ms.meeting_id = t.meeting_id AND ms.cluster_label = t.speaker
             WHERE t.meeting_id = ? AND (t.speaker_auto_id IS NOT NULL
                   OR (ms.speaker_id IS NOT NULL AND ms.matched_by IN ('auto', 'user')))",
        )
            .bind(meeting_id)
            .fetch_all(pool)
            .await
            .map_err(|e| format!("Failed to list voiceprint-named rows: {}", e))?;
    let not_rooms: HashMap<String, String> =
        ids.iter().filter(|(name, _)| !is_room(name)).map(|(k, v)| (k.clone(), v.clone())).collect();

    // Overlap rows (D4): decided among the speaking participants by voice.
    // A row with no audio to judge keeps the overlap name it had (re-match
    // reads a capped cache).
    let mut decided: Vec<(String, String, f64)> = Vec::new();
    let mut kept: Vec<(String, (String, f64))> = Vec::new();
    if !result.overlaps.is_empty() {
        let cached;
        let embeddings: &[SysEmbedding] = match sys_embeddings {
            Some(e) => e,
            None => {
                cached = cached_system_embeddings(pool, meeting_id).await?;
                &cached
            }
        };
        let candidate_ids: Vec<String> = {
            let mut v: Vec<String> = result.overlaps.iter().flat_map(|o| o.candidates.iter().map(|c| ids[c].clone())).collect();
            v.sort();
            v.dedup();
            v
        };
        let mut prototypes: Vec<Prototype> =
            SpeakerRepository::load_prototypes(pool, Some(candidate_ids.as_slice()), crate::audio::embedder::ENHANCED_MODEL_TAG)
                .await
                .map_err(|e| format!("Failed to load prototypes: {}", e))?
                .into_iter()
                .map(Prototype::from)
                .collect();
        prototypes.extend(meeting_local_prototypes(&timeline, embeddings, &not_rooms));
        for ov in result.overlaps.iter().filter(|o| !o.candidates.iter().any(|c| is_room(c))) {
            let Some(row) = rows.iter().find(|r| r.id == ov.key) else { continue };
            let own: Vec<&Vec<f32>> = embeddings
                .iter()
                .filter(|(a, b, _)| (row.end.min(*b as f64) - row.start.max(*a as f64)) > 0.0)
                .map(|(_, _, v)| v)
                .collect();
            if own.is_empty() {
                if let Some(previous) = SpeakerRepository::get_transcript_teams_match(pool, &ov.key)
                    .await
                    .map_err(|e| format!("Failed to read a Teams row match: {}", e))?
                {
                    kept.push((ov.key.clone(), previous));
                }
                continue;
            }
            let mut scores: HashMap<String, f32> = HashMap::new();
            for cand in &ov.candidates {
                let best = prototypes
                    .iter()
                    .filter(|p| p.speaker_id == ids[cand])
                    .flat_map(|p| own.iter().map(move |v| cosine_similarity(v, &p.embedding)))
                    .fold(None, |acc: Option<f32>, s| Some(acc.map_or(s, |a| a.max(s))));
                if let Some(best) = best {
                    scores.insert(cand.clone(), best);
                }
            }
            if let Some((winner, score)) = choose_overlap(&ov.candidates, &scores) {
                decided.push((ov.key.clone(), ids[&winner].clone(), score as f64));
            }
        }
    }

    SpeakerRepository::clear_meeting_teams_matches(pool, meeting_id)
        .await
        .map_err(|e| format!("Failed to clear Teams row matches: {}", e))?;
    let singles = result
        .rows
        .iter()
        .filter(|n| !is_room(&n.participant) || !voice_named.contains(&n.key))
        .map(|n| (n.key.clone(), ids[&n.participant].clone(), n.share));
    let previous = kept.into_iter().map(|(key, (id, score))| (key, id, score));
    for (key, speaker_id, score) in singles.chain(decided.iter().cloned()).chain(previous) {
        SpeakerRepository::set_transcript_teams_match(pool, &key, &speaker_id, score)
            .await
            .map_err(|e| format!("Failed to write Teams row match: {}", e))?;
    }
    for ov in &result.overlaps {
        SpeakerRepository::set_transcript_teams_count(pool, &ov.key, ov.candidates.len() as i64)
            .await
            .map_err(|e| format!("Failed to write a Teams speaker count: {}", e))?;
    }
    SpeakerRepository::clear_meeting_teams_bindings(pool, meeting_id)
        .await
        .map_err(|e| format!("Failed to clear Teams bindings: {}", e))?;
    let mut bound = 0;
    for n in result.clusters.iter().filter(|n| !is_room(&n.participant)) {
        if SpeakerRepository::set_teams_binding_unless_user(pool, meeting_id, &n.key, &ids[&n.participant], n.share)
            .await
            .map_err(|e| format!("Failed to write Teams binding: {}", e))?
        {
            bound += 1;
        }
    }
    crate::audio::meeting_ui::teams::observer::session_log(&format!(
        "Teams attribution for {}: {} system row(s) of {} named, {} cluster(s) bound, {} overlap row(s), {} decided by voice",
        meeting_id,
        result.rows.len(),
        rows.len(),
        bound,
        result.overlaps.len(),
        decided.len()
    ));
    Ok((result.rows.len() + decided.len(), bound))
}

/// The meeting's cached system-channel embeddings (re-match path).
async fn cached_system_embeddings(pool: &SqlitePool, meeting_id: &str) -> Result<Vec<SysEmbedding>, String> {
    Ok(SpeakerRepository::list_meeting_cached_embeddings(pool, meeting_id)
        .await
        .map_err(|e| format!("Failed to load cached embeddings: {}", e))?
        .into_iter()
        .filter(|(_, _, _, channel)| channel == "system")
        .map(|(a, b, v, _)| (a, b, v))
        .collect())
}

/// Each participant's own audio in this meeting (D4b): embeddings lying
/// mostly inside that participant's single-speaker stretches, for the
/// participants `keep` accepts.
fn solo_embeddings<'a>(
    timeline: &Timeline,
    embeddings: &'a [SysEmbedding],
    keep: impl Fn(&str) -> bool,
) -> HashMap<String, Vec<&'a SysEmbedding>> {
    let Some(end) = embeddings.iter().map(|(_, b, _)| *b as f64).reduce(f64::max) else { return HashMap::new() };
    let solo: Vec<_> = timeline.partition(0.0, end).into_iter().filter(|s| s.speakers.len() == 1).collect();
    let mut per: HashMap<String, Vec<&SysEmbedding>> = HashMap::new();
    for e in embeddings {
        let len = e.1 - e.0;
        if len <= 0.0 {
            continue;
        }
        for s in &solo {
            let inside = (s.end.min(e.1 as f64) - s.start.max(e.0 as f64)) as f32;
            if inside >= LOCAL_MIN_INSIDE * len && keep(&s.speakers[0]) {
                per.entry(s.speakers[0].clone()).or_default().push(e);
                break;
            }
        }
    }
    per
}

/// Meeting-local prototypes per candidate (D4b): their solo audio, longest first.
fn meeting_local_prototypes(timeline: &Timeline, embeddings: &[SysEmbedding], ids: &HashMap<String, String>) -> Vec<Prototype> {
    let mut out = Vec::new();
    for (name, mut list) in solo_embeddings(timeline, embeddings, |n| ids.contains_key(n)) {
        list.sort_by(|a, b| (b.1 - b.0).total_cmp(&(a.1 - a.0)));
        out.extend(list.into_iter().take(MAX_LOCAL_PROTOTYPES).map(|(_, _, v)| Prototype {
            speaker_id: ids[&name].clone(),
            channel: "system".into(),
            embedding: v.clone(),
        }));
    }
    out
}

/// Enroll each participant's solo audio (D4b selection) as their voiceprints,
/// marked as from Teams (teams-solo-voiceprints D2/D4). Called once, at a live
/// recording's stop, before rows are named from their own audio, so those rows
/// can already match it. An embedding takes the cluster of the system row it
/// overlaps most; one under no row is skipped. Meeting rooms enroll nothing.
/// Returns (enrolled, left out by the coherence guard).
pub(crate) async fn enroll_teams_solo(
    pool: &SqlitePool,
    meeting_id: &str,
    sys_embeddings: &[SysEmbedding],
) -> Result<(usize, usize), String> {
    let activity = ensure_activity(pool, meeting_id).await?;
    if activity.is_empty() {
        return Ok((0, 0));
    }
    let timeline = Timeline::from_rows(&activity, None);
    let rows: Vec<(String, f64, f64)> = SpeakerRepository::list_system_rows(pool, meeting_id)
        .await
        .map_err(|e| format!("Failed to list system rows: {}", e))?
        .into_iter()
        .filter_map(|(_, cluster, start, end)| Some((cluster?, start?, end?)))
        .collect();
    let rooms: Vec<String> = sqlx::query_scalar("SELECT id FROM speakers WHERE is_room = 1")
        .fetch_all(pool)
        .await
        .map_err(|e| format!("Failed to load meeting rooms: {}", e))?;

    let (mut enrolled, mut dropped) = (0, 0);
    for (participant, embeddings) in solo_embeddings(&timeline, sys_embeddings, |_| true) {
        let mut per_cluster: HashMap<&str, Vec<SysEmbedding>> = HashMap::new();
        for e in embeddings {
            let best = rows
                .iter()
                .map(|(cluster, a, b)| (cluster, b.min(e.1 as f64) - a.max(e.0 as f64)))
                .filter(|(_, overlap)| *overlap > 0.0)
                .max_by(|x, y| x.1.total_cmp(&y.1));
            if let Some((cluster, _)) = best {
                per_cluster.entry(cluster.as_str()).or_default().push(e.clone());
            }
        }
        if per_cluster.is_empty() {
            continue;
        }
        let speaker_id = registry_speaker_for(pool, &participant)
            .await
            .map_err(|e| format!("Failed to map Teams participant '{}': {}", participant, e))?;
        if rooms.contains(&speaker_id) {
            continue;
        }
        for (cluster, list) in per_cluster {
            let out = SpeakerRepository::enroll_embeddings_from_buffer_outcome(
                pool, &speaker_id, "system", &list, (0.0, f32::MAX), meeting_id, cluster, true,
            )
            .await
            .map_err(|e| format!("Failed to enroll Teams voiceprints of '{}': {}", participant, e))?;
            enrolled += out.enrolled;
            dropped += out.dropped;
        }
    }
    crate::audio::meeting_ui::teams::observer::session_log(&format!(
        "Teams voiceprints for {}: {} enrolled, {} left out as incoherent",
        meeting_id, enrolled, dropped
    ));
    Ok((enrolled, dropped))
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

/// One speaker set of a row's Teams partition, as a token-splitter span.
struct SetSpan {
    start: f32,
    end: f32,
    label: i32,
}

impl LabeledSpan for SetSpan {
    type Label = i32;
    fn start(&self) -> f32 {
        self.start
    }
    fn end(&self) -> f32 {
        self.end
    }
    fn label(&self) -> i32 {
        self.label
    }
    fn label_index(&self) -> i32 {
        self.label
    }
}

/// Split the meeting's system rows whose words span a change in the set of
/// speaking Teams participants (teams-speaker-turns D2). The first piece is
/// rewritten in place, the others are inserted as new rows of the same
/// cluster. Rows without word tokens or with a user override are left whole.
/// Returns how many rows were split; a meeting without activity returns 0.
pub(crate) async fn split_rows_at_teams_turns(pool: &SqlitePool, meeting_id: &str) -> Result<usize, String> {
    let activity = ensure_activity(pool, meeting_id).await?;
    if activity.is_empty() {
        return Ok(0);
    }
    let timeline = Timeline::from_rows(&activity, None);
    type Row = (String, String, Option<String>, Option<String>, f64, f64, String);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, timestamp, speaker, speaker_label, audio_start_time, audio_end_time, tokens FROM transcripts
         WHERE meeting_id = ? AND source_device = 'System' AND tokens IS NOT NULL
           AND speaker_override_id IS NULL AND audio_start_time IS NOT NULL AND audio_end_time IS NOT NULL",
    )
    .bind(meeting_id)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("Failed to list system rows: {}", e))?;

    // Where each system row ends, to know the pause before a row.
    let previous_end: Vec<f64> = sqlx::query_scalar(
        "SELECT audio_end_time FROM transcripts WHERE meeting_id = ? AND source_device = 'System' AND audio_end_time IS NOT NULL",
    )
    .bind(meeting_id)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("Failed to list system rows: {}", e))?;

    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let mut split = 0;
    for (id, timestamp, cluster, label, start, end, tokens_json) in rows {
        let Ok(tokens) = serde_json::from_str::<Vec<Token>>(&tokens_json) else { continue };
        if tokens.len() < 2 {
            continue;
        }
        // One span per speaker turn: several lit tiles go to whoever then
        // speaks alone, and each change moves back to the pause before the
        // late indicator (`turn_spans`).
        let gap_before = previous_end
            .iter()
            .filter(|e| **e <= start + 0.01)
            .map(|e| start - e)
            .reduce(f64::min)
            .unwrap_or(f64::INFINITY);
        // "Before the row": a moment ahead of it, past Teams' tick.
        let lit_before = timeline.speaking_at(start - 0.3);
        let turns = turn_spans(&timeline.partition(start, end), &tokens, start, gap_before, &lit_before);
        let mut names: Vec<&str> = Vec::new();
        let spans: Vec<SetSpan> = turns
            .iter()
            .map(|(a, b, who)| {
                let label = names.iter().position(|n| *n == who.as_str()).unwrap_or_else(|| {
                    names.push(who);
                    names.len() - 1
                });
                SetSpan { start: *a as f32, end: *b as f32, label: label as i32 }
            })
            .collect();
        if spans.len() < 2 {
            continue;
        }
        let blocks = split_tokens_by_speaker(&tokens, &spans);
        if blocks.len() < 2 {
            continue;
        }
        for (i, block) in blocks.iter().enumerate() {
            let piece = serde_json::to_string(&tokens[block.start_idx..=block.end_idx]).map_err(|e| e.to_string())?;
            let (a, b) = (block.start as f64, block.end as f64);
            let result = if i == 0 {
                sqlx::query(
                    "UPDATE transcripts SET transcript = ?, audio_start_time = ?, audio_end_time = ?, duration = ?, tokens = ? WHERE id = ?",
                )
                .bind(&block.text)
                .bind(a)
                .bind(b)
                .bind(b - a)
                .bind(&piece)
                .bind(&id)
                .execute(&mut *tx)
                .await
            } else {
                sqlx::query(
                    "INSERT INTO transcripts (id, meeting_id, transcript, timestamp, audio_start_time, audio_end_time, duration,
                                              source_device, speaker, speaker_label, tokens)
                     VALUES (?, ?, ?, ?, ?, ?, ?, 'System', ?, ?, ?)",
                )
                .bind(format!("{}_t{}", id, &uuid::Uuid::new_v4().simple().to_string()[..8]))
                .bind(meeting_id)
                .bind(&block.text)
                .bind(&timestamp)
                .bind(a)
                .bind(b)
                .bind(b - a)
                .bind(&cluster)
                .bind(&label)
                .bind(&piece)
                .execute(&mut *tx)
                .await
            };
            result.map_err(|e| format!("Failed to write a split row: {}", e))?;
        }
        split += 1;
    }
    tx.commit().await.map_err(|e| e.to_string())?;
    if split > 0 {
        crate::audio::meeting_ui::teams::observer::session_log(&format!(
            "Teams split for {}: {} system row(s) cut at speaker changes",
            meeting_id, split
        ));
    }
    Ok(split)
}

/// Best-effort wrapper: Teams names refine the meeting; failing to compute
/// them must not fail the pass that called this.
pub(crate) async fn attribute_from_teams_logged(pool: &SqlitePool, meeting_id: &str, sys_embeddings: Option<&[SysEmbedding]>) {
    if let Err(e) = attribute_from_teams_with(pool, meeting_id, sys_embeddings).await {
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

    /// A system row with one token per word: (text, start, end).
    async fn worded_row(pool: &SqlitePool, id: &str, words: &[(&str, f64, f64)]) {
        let tokens: Vec<serde_json::Value> =
            words.iter().map(|(w, a, b)| serde_json::json!({"text": format!(" {w}"), "start": a, "end": b})).collect();
        row(pool, id, "SPEAKER_00", words[0].1, words[words.len() - 1].2, "System").await;
        sqlx::query("UPDATE transcripts SET tokens = ? WHERE id = ?")
            .bind(serde_json::to_string(&tokens).unwrap())
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
    }

    /// (start, text) of the meeting's system rows in time order.
    async fn system_rows(pool: &SqlitePool) -> Vec<(f64, String)> {
        sqlx::query_as("SELECT audio_start_time, transcript FROM transcripts WHERE source_device = 'System' ORDER BY audio_start_time")
            .fetch_all(pool)
            .await
            .unwrap()
    }

    /// Twelve one-second words from 100 s: w0 .. w11.
    fn twelve_words() -> Vec<(String, f64, f64)> {
        (0..12).map(|i| (format!("w{i}"), 100.0 + i as f64, 100.9 + i as f64)).collect()
    }

    async fn worded(pool: &SqlitePool, id: &str, words: &[(String, f64, f64)]) {
        let w: Vec<(&str, f64, f64)> = words.iter().map(|(t, a, b)| (t.as_str(), *a, *b)).collect();
        worded_row(pool, id, &w).await;
    }

    #[tokio::test]
    async fn a_row_is_cut_where_the_teams_speaker_changes() {
        let pool = setup_pool().await;
        worded(&pool, "r1", &twelve_words()).await;
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak("Ivan", 100.0, 106.0), speak("Marina", 106.0, 112.0)])
            .await
            .unwrap();

        assert_eq!(split_rows_at_teams_turns(&pool, "m1").await.unwrap(), 1);
        let rows = system_rows(&pool).await;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].1, "w0 w1 w2 w3 w4 w5");
        assert_eq!(rows[1].1, "w6 w7 w8 w9 w10 w11");
        assert!((rows[1].0 - 106.0).abs() < 1e-6);

        attribute_from_teams(&pool, "m1").await.unwrap();
        let names: Vec<Option<String>> = sqlx::query_scalar(
            "SELECT s.name FROM transcripts t LEFT JOIN speakers s ON s.id = t.speaker_teams_id ORDER BY t.audio_start_time",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(names, vec![Some("Ivan".to_string()), Some("Marina".to_string())]);
    }

    #[tokio::test]
    async fn a_word_across_the_change_stays_whole() {
        let pool = setup_pool().await;
        let mut words = twelve_words();
        words[5] = ("straddle".into(), 105.8, 106.3);
        worded(&pool, "r1", &words).await;
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak("Ivan", 100.0, 106.0), speak("Marina", 106.0, 112.0)])
            .await
            .unwrap();

        split_rows_at_teams_turns(&pool, "m1").await.unwrap();
        let rows = system_rows(&pool).await;
        let all: Vec<&str> = rows.iter().flat_map(|(_, t)| t.split(' ')).collect();
        assert_eq!(all.iter().filter(|w| **w == "straddle").count(), 1, "the word is in exactly one piece");
        assert_eq!(all.len(), 12, "no word lost or duplicated");
    }

    /// Teams keeps Ivan's indicator lit 1.5 s into Marina's turn: two rows,
    /// no separate overlap row.
    #[tokio::test]
    async fn a_held_indicator_over_a_handover_gives_two_rows() {
        let pool = setup_pool().await;
        worded(&pool, "r1", &twelve_words()).await;
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak("Ivan", 100.0, 107.5), speak("Marina", 106.0, 112.0)])
            .await
            .unwrap();
        assert_eq!(split_rows_at_teams_turns(&pool, "m1").await.unwrap(), 1);
        let rows = system_rows(&pool).await;
        assert_eq!(rows.len(), 2);
        let all: Vec<&str> = rows.iter().flat_map(|(_, t)| t.split(' ')).collect();
        assert_eq!(all.len(), 12);
    }

    /// The reported 2026-11-13 row: Alexander's indicator held over the start
    /// of Krystsina's reply, which Teams lit 1 s late. The row stays whole
    /// and is hers.
    #[tokio::test]
    async fn a_reply_after_a_pause_is_not_given_to_the_held_indicator() {
        let pool = setup_pool().await;
        row(&pool, "prev", "SPEAKER_00", 635.96, 639.02, "System").await;
        let words: Vec<(String, f64, f64)> = (0..20).map(|i| (format!("k{i}"), 639.46 + i as f64 * 0.62, 639.46 + (i + 1) as f64 * 0.62)).collect();
        worded(&pool, "reply", &words).await;
        SpeakerRepository::write_teams_activity(
            &pool,
            "m1",
            &[
                speak("Alexander Shingel", 636.08, 642.14),
                speak("Krystsina Amelchanka", 640.48, 660.56),
                unmute("Alexander Shingel", 600.0, 700.0),
                unmute("Krystsina Amelchanka", 600.0, 700.0),
            ],
        )
        .await
        .unwrap();

        assert_eq!(split_rows_at_teams_turns(&pool, "m1").await.unwrap(), 0);
        attribute_from_teams(&pool, "m1").await.unwrap();
        assert_eq!(displayed(&pool, "reply").await, (Some("Krystsina Amelchanka".into()), Some("teams".into())));
    }

    #[tokio::test]
    async fn a_short_flicker_does_not_cut() {
        let pool = setup_pool().await;
        worded(&pool, "r1", &twelve_words()).await;
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak("Ivan", 100.0, 112.0), speak("Marina", 105.0, 105.6)])
            .await
            .unwrap();
        assert_eq!(split_rows_at_teams_turns(&pool, "m1").await.unwrap(), 0);
        assert_eq!(system_rows(&pool).await.len(), 1);
    }

    #[tokio::test]
    async fn a_user_owned_row_is_not_cut_and_a_second_run_is_a_no_op() {
        let pool = setup_pool().await;
        worded(&pool, "owned", &twelve_words()).await;
        let greg = SpeakerRepository::find_or_create_by_name(&pool, "Greg").await.unwrap();
        sqlx::query("UPDATE transcripts SET speaker_override_id = ? WHERE id = 'owned'").bind(&greg.id).execute(&pool).await.unwrap();
        let later: Vec<(String, f64, f64)> = twelve_words().into_iter().map(|(w, a, b)| (format!("x{w}"), a + 100.0, b + 100.0)).collect();
        worded(&pool, "r2", &later).await;
        SpeakerRepository::write_teams_activity(
            &pool,
            "m1",
            &[speak("Ivan", 100.0, 106.0), speak("Marina", 106.0, 112.0), speak("Ivan", 200.0, 206.0), speak("Marina", 206.0, 212.0)],
        )
        .await
        .unwrap();

        assert_eq!(split_rows_at_teams_turns(&pool, "m1").await.unwrap(), 1, "only the unowned row");
        assert_eq!(split_rows_at_teams_turns(&pool, "m1").await.unwrap(), 0, "already split");
        assert_eq!(system_rows(&pool).await.len(), 3);
    }

    fn unmute(p: &str, a: f64, b: f64) -> TeamsActivityRow {
        TeamsActivityRow { participant: p.into(), kind: TeamsActivityKind::Unmuted, start_s: a + LAG, end_s: b + LAG }
    }

    /// Ivan alone 0-20 s, Marina alone 20-40 s, both 40-50 s; one system row
    /// in the overlap. Embeddings: Ivan ~e0, Marina ~e1, the overlap row
    /// leaning to Marina.
    async fn overlap_meeting(pool: &SqlitePool) -> Vec<SysEmbedding> {
        row(pool, "solo-i", "SPEAKER_00", 2.0, 18.0, "System").await;
        row(pool, "solo-m", "SPEAKER_01", 22.0, 38.0, "System").await;
        row(pool, "ov", "SPEAKER_01", 41.0, 49.0, "System").await;
        SpeakerRepository::write_teams_activity(
            pool,
            "m1",
            &[
                speak("Ivan", 0.0, 20.0),
                speak("Marina", 20.0, 40.0),
                speak("Ivan", 40.0, 50.0),
                speak("Marina", 40.0, 50.0),
                unmute("Ivan", 0.0, 60.0),
                unmute("Marina", 0.0, 60.0),
            ],
        )
        .await
        .unwrap();
        let e = |x: f32, y: f32| vec![x, y, 0.0, 0.0];
        vec![
            (4.0, 7.0, e(1.0, 0.05)),
            (10.0, 13.0, e(0.98, 0.1)),
            (24.0, 27.0, e(0.05, 1.0)),
            (30.0, 33.0, e(0.1, 0.97)),
            (42.0, 45.0, e(0.15, 0.95)),
        ]
    }

    async fn teams_name(pool: &SqlitePool, id: &str) -> (Option<String>, Option<i64>) {
        sqlx::query_as(
            "SELECT s.name, t.speaker_teams_count FROM transcripts t LEFT JOIN speakers s ON s.id = t.speaker_teams_id WHERE t.id = ?",
        )
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn an_overlap_row_is_decided_from_the_meetings_own_audio() {
        let pool = setup_pool().await;
        let embs = overlap_meeting(&pool).await;
        attribute_from_teams_with(&pool, "m1", Some(&embs)).await.unwrap();
        assert_eq!(teams_name(&pool, "ov").await, (Some("Marina".into()), Some(2)));
        assert_eq!(teams_name(&pool, "solo-i").await, (Some("Ivan".into()), None), "single rows carry no count");
    }

    #[tokio::test]
    async fn an_overlap_row_is_never_named_after_someone_not_speaking() {
        let pool = setup_pool().await;
        let embs = overlap_meeting(&pool).await;
        // Alex's registry voiceprint is the overlap row's audio exactly.
        let alex = SpeakerRepository::find_or_create_by_name(&pool, "Alex Shingel").await.unwrap();
        let _ = SpeakerRepository::enroll_embeddings_from_buffer(&pool, &alex.id, "system", &embs[4..], (42.0, 45.0), "m1", "SPEAKER_01").await;
        attribute_from_teams_with(&pool, "m1", Some(&embs)).await.unwrap();
        assert_eq!(teams_name(&pool, "ov").await.0.as_deref(), Some("Marina"));
    }

    #[tokio::test]
    async fn an_overlap_name_survives_a_rematch_without_audio() {
        let pool = setup_pool().await;
        let embs = overlap_meeting(&pool).await;
        attribute_from_teams_with(&pool, "m1", Some(&embs)).await.unwrap();
        // Re-match path: the cluster cache is empty for this meeting.
        attribute_from_teams(&pool, "m1").await.unwrap();
        assert_eq!(teams_name(&pool, "ov").await, (Some("Marina".into()), Some(2)));
    }

    async fn room(pool: &SqlitePool, name: &str) -> String {
        let s = SpeakerRepository::find_or_create_by_name(pool, name).await.unwrap();
        assert!(SpeakerRepository::set_speaker_room(pool, &s.id, true).await.unwrap());
        s.id
    }

    #[tokio::test]
    async fn the_room_flag_round_trips() {
        let pool = setup_pool().await;
        let id = room(&pool, "Room 5.12").await;
        let listed = SpeakerRepository::list_speakers(&pool).await.unwrap();
        assert!(listed.iter().any(|s| s.id == id && s.is_room));
        assert_eq!(SpeakerRepository::room_speaker_names(&pool).await.unwrap(), vec!["Room 5.12".to_string()]);
        SpeakerRepository::set_speaker_room(&pool, &id, false).await.unwrap();
        assert!(SpeakerRepository::room_speaker_names(&pool).await.unwrap().is_empty());
    }

    /// A room's speech: a row its own audio names keeps the voiceprint name,
    /// a row nobody's voice matches shows the room, and the room's cluster
    /// gets no Teams binding.
    #[tokio::test]
    async fn room_speech_is_named_by_voice_first() {
        let pool = setup_pool().await;
        room(&pool, "Room 5.12").await;
        row(&pool, "olga", "SPEAKER_00", 0.0, 6.0, "System").await;
        row(&pool, "unknown", "SPEAKER_00", 6.0, 12.0, "System").await;
        let olga = SpeakerRepository::find_or_create_by_name(&pool, "Olga").await.unwrap();
        SpeakerRepository::set_transcript_auto_match(&pool, "olga", &olga.id, 0.8).await.unwrap();
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak("Room 5.12", 0.0, 12.0)]).await.unwrap();

        attribute_from_teams(&pool, "m1").await.unwrap();

        assert_eq!(displayed(&pool, "olga").await, (Some("Olga".into()), Some("auto".into())));
        assert_eq!(displayed(&pool, "unknown").await, (Some("Room 5.12".into()), Some("teams".into())));
        let bound: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM meeting_speakers WHERE matched_by = 'teams'").fetch_one(&pool).await.unwrap();
        assert_eq!(bound, 0, "a room never binds a cluster");
    }

    #[tokio::test]
    async fn an_overlap_with_a_room_is_left_to_voiceprints() {
        let pool = setup_pool().await;
        let embs = overlap_meeting(&pool).await;
        room(&pool, "Marina").await;
        attribute_from_teams_with(&pool, "m1", Some(&embs)).await.unwrap();
        assert_eq!(teams_name(&pool, "ov").await.0, None);
    }

    /// (speaker, cluster, start) of the meeting's Teams voiceprints, in time order.
    async fn teams_voiceprints(pool: &SqlitePool) -> Vec<(String, String, f64)> {
        sqlx::query_as(
            "SELECT s.name, se.cluster_label, se.audio_start_time FROM speaker_embeddings se
             JOIN speakers s ON s.id = se.speaker_id WHERE se.from_teams = 1 ORDER BY se.audio_start_time",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn solo_speech_under_a_row_becomes_teams_voiceprints() {
        let pool = setup_pool().await;
        let mut embs = overlap_meeting(&pool).await;
        // Inside Ivan's solo stretch but under no transcript row.
        embs.push((18.5, 19.5, vec![1.0, 0.0, 0.0, 0.0]));

        assert_eq!(enroll_teams_solo(&pool, "m1", &embs).await.unwrap(), (4, 0));
        let s = |n: &str, c: &str, a: f64| (n.to_string(), c.to_string(), a);
        assert_eq!(
            teams_voiceprints(&pool).await,
            vec![s("Ivan", "SPEAKER_00", 4.0), s("Ivan", "SPEAKER_00", 10.0), s("Marina", "SPEAKER_01", 24.0), s("Marina", "SPEAKER_01", 30.0)],
            "nothing from the overlap at 42 s or from the row-less audio at 18.5 s"
        );
    }

    #[tokio::test]
    async fn a_meeting_room_enrolls_no_teams_voiceprints() {
        let pool = setup_pool().await;
        let embs = overlap_meeting(&pool).await;
        room(&pool, "Marina").await;
        enroll_teams_solo(&pool, "m1", &embs).await.unwrap();
        assert!(teams_voiceprints(&pool).await.iter().all(|(name, _, _)| name == "Ivan"));
    }

    #[tokio::test]
    async fn a_one_to_one_call_enrolls_the_other_person() {
        let pool = setup_pool().await;
        row(&pool, "r1", "SPEAKER_00", 0.0, 30.0, "System").await;
        // A 1:1 call records the other person as speaking for the whole call.
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak("Alexander Shingel", 0.0, 30.0)]).await.unwrap();
        let embs: Vec<SysEmbedding> = vec![(5.0, 8.0, vec![1.0, 0.0, 0.0, 0.0]), (12.0, 15.0, vec![0.9, 0.1, 0.0, 0.0])];
        assert_eq!(enroll_teams_solo(&pool, "m1", &embs).await.unwrap(), (2, 0));
        assert_eq!(teams_voiceprints(&pool).await.len(), 2);
    }

    #[tokio::test]
    async fn rematch_and_offline_passes_enroll_nothing() {
        let pool = setup_pool().await;
        let embs = overlap_meeting(&pool).await;
        attribute_from_teams_with(&pool, "m1", Some(&embs)).await.unwrap();
        attribute_from_teams(&pool, "m1").await.unwrap();
        crate::audio::diarization::persist::clusters::refresh_transcript_row_matches(&pool, "m1").await.unwrap();
        assert!(teams_voiceprints(&pool).await.is_empty());
    }

    /// Give meeting m1 a fresh folder on disk.
    async fn with_folder(pool: &SqlitePool) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("teams-meeting-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        sqlx::query("UPDATE meetings SET folder_path = ? WHERE id = 'm1'")
            .bind(dir.to_string_lossy().to_string())
            .execute(pool)
            .await
            .unwrap();
        dir
    }

    /// An older meeting gets its file from the database; after the database
    /// loses the activity, the file brings the names back.
    #[tokio::test]
    async fn activity_is_backfilled_to_the_folder_and_restored_from_it() {
        let pool = setup_pool().await;
        let dir = with_folder(&pool).await;
        row(&pool, "r1", "SPEAKER_00", 0.0, 10.0, "System").await;
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak("Ivan", 0.0, 10.0)]).await.unwrap();

        attribute_from_teams(&pool, "m1").await.unwrap();
        assert!(dir.join(activity_file::FILE_NAME).exists(), "older meeting got its file");

        sqlx::query("DELETE FROM meeting_teams_activity").execute(&pool).await.unwrap();
        SpeakerRepository::clear_meeting_teams_matches(&pool, "m1").await.unwrap();
        attribute_from_teams(&pool, "m1").await.unwrap();

        assert_eq!(displayed(&pool, "r1").await, (Some("Ivan".into()), Some("teams".into())));
        assert!(!SpeakerRepository::load_teams_activity(&pool, "m1").await.unwrap().is_empty(), "restored into the database");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_corrupt_file_leaves_the_meeting_without_teams() {
        let pool = setup_pool().await;
        let dir = with_folder(&pool).await;
        row(&pool, "r1", "SPEAKER_00", 0.0, 10.0, "System").await;
        std::fs::write(dir.join(activity_file::FILE_NAME), b"{ broken").unwrap();

        assert_eq!(attribute_from_teams(&pool, "m1").await.unwrap(), (0, 0));
        assert_eq!(displayed(&pool, "r1").await.1.as_deref(), Some("fallback"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// teams-speaker-turns 7.2: a row stored the way Enhance now stores it (no
    /// cluster yet, word tokens on the recording clock) is cut and named by the
    /// speaker analysis that follows Enhance.
    #[tokio::test]
    async fn an_enhanced_row_is_split_by_the_following_analysis() {
        let pool = setup_pool().await;
        let words: Vec<Token> = (0..12)
            .map(|i| Token { text: format!(" w{i}"), start: 100.0 + i as f32, end: 100.9 + i as f32, refined: false })
            .collect();
        sqlx::query(
            "INSERT INTO transcripts (id, meeting_id, transcript, timestamp, audio_start_time, audio_end_time, duration, source_device, speaker_override_id, tokens)
             VALUES ('e1', 'm1', 'text', '2026-01-01T00:00:00Z', 100.0, 111.9, 11.9, 'System', NULL, ?)",
        )
        .bind(serde_json::to_string(&words).unwrap())
        .execute(&pool)
        .await
        .unwrap();
        SpeakerRepository::write_teams_activity(&pool, "m1", &[speak("Ivan", 100.0, 106.0), speak("Marina", 106.0, 112.0)])
            .await
            .unwrap();

        crate::audio::diarization::persist::clusters::refresh_transcript_row_matches(&pool, "m1").await.unwrap();

        let rows = system_rows(&pool).await;
        assert_eq!(rows.len(), 2);
        let names: Vec<Option<String>> = sqlx::query_scalar(
            "SELECT s.name FROM transcripts t LEFT JOIN speakers s ON s.id = t.speaker_teams_id ORDER BY t.audio_start_time",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(names, vec![Some("Ivan".to_string()), Some("Marina".to_string())]);
    }

    /// teams-speaker-turns 8.3: replay re-match on a COPY of a real database.
    /// `MEETILY_VERIFY_DB=<copy> MEETILY_VERIFY_MEETING=<id> cargo test --lib
    /// replay_teams_turns_on_a_real_meeting -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn replay_teams_turns_on_a_real_meeting() {
        let (Ok(db), Ok(m)) = (std::env::var("MEETILY_VERIFY_DB"), std::env::var("MEETILY_VERIFY_MEETING")) else {
            eprintln!("skipping: set MEETILY_VERIFY_DB (a copy!) and MEETILY_VERIFY_MEETING");
            return;
        };
        let pool = SqlitePoolOptions::new().max_connections(1).connect(&format!("sqlite:{db}")).await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        // Never write into the real meeting folder from a replay.
        sqlx::query("UPDATE meetings SET folder_path = NULL WHERE id = ?").bind(&m).execute(&pool).await.unwrap();
        let stats = |pool: SqlitePool, m: String| async move {
            let q = |sql: &'static str| {
                let (pool, m) = (pool.clone(), m.clone());
                async move { sqlx::query_scalar::<_, i64>(sql).bind(m).fetch_one(&pool).await.unwrap() }
            };
            let base = "FROM transcripts WHERE source_device = 'System' AND meeting_id = ?";
            let _ = base;
            (
                q("SELECT COUNT(*) FROM transcripts WHERE source_device = 'System' AND meeting_id = ?").await,
                q("SELECT COUNT(*) FROM transcripts WHERE source_device = 'System' AND meeting_id = ? AND speaker_teams_id IS NOT NULL").await,
                q("SELECT COUNT(*) FROM transcripts WHERE source_device = 'System' AND meeting_id = ? AND speaker_teams_count >= 2").await,
                q("SELECT COUNT(*) FROM transcripts WHERE source_device = 'System' AND meeting_id = ? AND speaker_teams_count >= 2 AND speaker_teams_id IS NOT NULL").await,
                q("SELECT COUNT(*) FROM transcripts WHERE source_device = 'System' AND meeting_id = ? AND speaker_teams_id IS NOT NULL AND speaker_auto_id IS NOT NULL AND speaker_teams_count IS NULL").await,
                q("SELECT COUNT(*) FROM transcripts WHERE source_device = 'System' AND meeting_id = ? AND speaker_teams_id = speaker_auto_id AND speaker_teams_count IS NULL").await,
                q("SELECT CAST(COALESCE(SUM(audio_end_time - audio_start_time), 0) AS INTEGER) FROM transcripts WHERE source_device = 'System' AND meeting_id = ? AND speaker_teams_id IS NOT NULL").await,
            )
        };
        let before = stats(pool.clone(), m.clone()).await;
        crate::audio::diarization::persist::clusters::refresh_transcript_row_matches(&pool, &m).await.unwrap();
        let after = stats(pool.clone(), m.clone()).await;
        for (label, s) in [("before", before), ("after", after)] {
            eprintln!(
                "{label}: system rows {}, Teams-named {} ({} s), overlap rows {} (decided {}), single rows with both names {} (agree {})",
                s.0, s.1, s.6, s.2, s.3, s.4, s.5
            );
        }
    }

    /// teams-solo-voiceprints 4.1: enroll a real meeting's solo Teams audio on
    /// a DB copy, from its cached system embeddings (the stop path uses the
    /// full session buffer), and report per participant how many voiceprints
    /// were added and how many best-match another registry speaker's earlier
    /// voiceprints at or above the recognition threshold.
    /// `MEETILY_VERIFY_DB=<copy> MEETILY_VERIFY_MEETING=<id> cargo test --lib
    /// replay_teams_solo_voiceprints_on_a_real_meeting -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn replay_teams_solo_voiceprints_on_a_real_meeting() {
        let (Ok(db), Ok(m)) = (std::env::var("MEETILY_VERIFY_DB"), std::env::var("MEETILY_VERIFY_MEETING")) else {
            eprintln!("skipping: set MEETILY_VERIFY_DB (a copy!) and MEETILY_VERIFY_MEETING");
            return;
        };
        let pool = SqlitePoolOptions::new().max_connections(1).connect(&format!("sqlite:{db}")).await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        sqlx::query("UPDATE meetings SET folder_path = NULL WHERE id = ?").bind(&m).execute(&pool).await.unwrap();
        // Earlier voiceprints, before this meeting's Teams audio joins them.
        let before: Vec<Prototype> = SpeakerRepository::load_prototypes(&pool, None, crate::audio::embedder::ENHANCED_MODEL_TAG)
            .await
            .unwrap()
            .into_iter()
            .map(Prototype::from)
            .collect();
        let embs = cached_system_embeddings(&pool, &m).await.unwrap();
        let (enrolled, dropped) = enroll_teams_solo(&pool, &m, &embs).await.unwrap();
        eprintln!("cached system embeddings {}, enrolled {enrolled}, left out as incoherent {dropped}", embs.len());

        let added: Vec<(String, String, Vec<u8>)> = sqlx::query_as(
            "SELECT se.speaker_id, s.name, se.embedding FROM speaker_embeddings se JOIN speakers s ON s.id = se.speaker_id
             WHERE se.from_teams = 1 AND se.meeting_id = ? ORDER BY s.name",
        )
        .bind(&m)
        .fetch_all(&pool)
        .await
        .unwrap();
        let threshold = crate::audio::embedder::TITANET_RECOGNITION_THRESHOLD;
        let names: HashMap<String, String> =
            SpeakerRepository::list_speakers(&pool).await.unwrap().into_iter().map(|s| (s.id, s.name)).collect();
        let mut per: std::collections::BTreeMap<String, (usize, usize, Vec<String>)> = Default::default();
        for (owner, name, bytes) in added {
            let v = crate::database::models::bytes_to_embedding(&bytes);
            let best = before
                .iter()
                .map(|p| (p.speaker_id.as_str(), cosine_similarity(&v, &p.embedding)))
                .max_by(|a, b| a.1.total_cmp(&b.1));
            let e = per.entry(name).or_default();
            e.0 += 1;
            match best {
                Some((who, s)) if s >= threshold && who == owner => e.1 += 1,
                Some((who, s)) if s >= threshold => e.2.push(format!("{} {:.2}", names.get(who).map_or("?", |n| n.as_str()), s)),
                _ => {}
            }
        }
        for (name, (n, same, other)) in per {
            eprintln!("{name}: {n} enrolled, best match >= {threshold}: self {same}, someone else {} {:?}", other.len(), other);
        }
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
