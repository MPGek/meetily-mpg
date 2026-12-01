//! `teams-activity.json` in the meeting folder (teams-speaker-turns D6): the
//! observed Teams call as change events, so the activity survives a lost
//! database and can be derived again with different settings.

use super::activity::{ActivityEvent, TeamsActivity};
use crate::database::repositories::speaker::{TeamsActivityKind, TeamsActivityRow};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FILE_NAME: &str = "teams-activity.json";
const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActivityFile {
    pub version: u32,
    /// "observer": the observer's own ticks; "intervals": rebuilt from stored
    /// intervals of a meeting recorded before the file existed.
    pub source: String,
    /// Observer tick in seconds; informational, None for "intervals".
    pub tick_s: Option<f64>,
    /// Display lag at recording time; informational, derivation always uses
    /// the current `TEAMS_DISPLAY_LAG_S`.
    pub lag_s: f64,
    pub covered_until: Option<f64>,
    pub events: Vec<ActivityEvent>,
}

impl ActivityFile {
    pub fn from_activity(activity: &TeamsActivity, tick_s: f64) -> Self {
        let (events, covered_until) = activity.events();
        Self::new("observer", Some(tick_s), covered_until, events)
    }

    /// Backfill for a meeting that only has stored intervals: their edges
    /// become events, so replaying gives the same intervals back.
    pub fn from_rows(rows: &[TeamsActivityRow]) -> Self {
        let mut times: Vec<f64> = rows.iter().flat_map(|r| [r.start_s, r.end_s]).collect();
        times.sort_by(f64::total_cmp);
        times.dedup();
        let mut names: Vec<&str> = rows.iter().map(|r| r.participant.as_str()).collect();
        names.sort();
        names.dedup();
        let on = |name: &str, kind: TeamsActivityKind, t: f64| {
            rows.iter().any(|r| r.participant == name && r.kind == kind && r.start_s <= t && t < r.end_s)
        };
        let mut events = Vec::new();
        let mut last: std::collections::HashMap<&str, (bool, bool)> = Default::default();
        for &t in &times {
            for &name in &names {
                let now = (on(name, TeamsActivityKind::Unmuted, t), on(name, TeamsActivityKind::Speaking, t));
                if last.get(name).copied().unwrap_or((false, false)) != now {
                    events.push(ActivityEvent { t, p: Some(name.to_string()), unmuted: Some(now.0), speaking: Some(now.1), gap: false });
                    last.insert(name, now);
                }
            }
        }
        Self::new("intervals", None, times.last().copied(), events)
    }

    fn new(source: &str, tick_s: Option<f64>, covered_until: Option<f64>, events: Vec<ActivityEvent>) -> Self {
        Self {
            version: VERSION,
            source: source.into(),
            tick_s,
            lag_s: crate::audio::diarization::config::TEAMS_DISPLAY_LAG_S,
            covered_until,
            events,
        }
    }

    /// The speaking and unmuted intervals this file describes.
    pub fn rows(&self) -> Vec<TeamsActivityRow> {
        TeamsActivity::from_events(&self.events, self.covered_until).rows()
    }
}

/// Write the file next to the meeting's audio, through a temporary file so a
/// crash never leaves half a file behind.
pub fn write_atomic(folder: &Path, file: &ActivityFile) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(file).map_err(|e| e.to_string())?;
    let tmp = folder.join(format!("{FILE_NAME}.tmp"));
    std::fs::write(&tmp, json).map_err(|e| format!("write {}: {}", tmp.display(), e))?;
    std::fs::rename(&tmp, folder.join(FILE_NAME)).map_err(|e| format!("rename into {}: {}", FILE_NAME, e))
}

/// None when the folder has no file; an error for a corrupt file or an
/// unknown version.
pub fn read(folder: &Path) -> Result<Option<ActivityFile>, String> {
    let path = folder.join(FILE_NAME);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("read {}: {}", path.display(), e)),
    };
    let file: ActivityFile = serde_json::from_slice(&bytes).map_err(|e| format!("{} is not valid: {}", FILE_NAME, e))?;
    if file.version != VERSION {
        return Err(format!("{} has unknown version {}", FILE_NAME, file.version));
    }
    Ok(Some(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(mut rows: Vec<TeamsActivityRow>) -> Vec<(String, String, i64, i64)> {
        rows.sort_by(|a, b| a.participant.cmp(&b.participant).then(a.start_s.total_cmp(&b.start_s)));
        rows.into_iter()
            .map(|r| (r.participant, format!("{:?}", r.kind), (r.start_s * 1000.0).round() as i64, (r.end_s * 1000.0).round() as i64))
            .collect()
    }

    /// A pseudo-random call: three participants, mute flips, speaking with
    /// short and long pauses, two windowless gaps, an open interval at the end.
    fn generated() -> TeamsActivity {
        let mut a = TeamsActivity::new();
        let mut seed: u64 = 7;
        let mut rnd = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % 100
        };
        let names = ["Ivan", "Marina", "Gregory Piskun"];
        let mut flags = [(true, false); 3];
        for i in 0..600 {
            let t = i as f64 * 0.5;
            if (200..206).contains(&i) || i == 400 {
                a.push_gap(t);
                continue;
            }
            for f in flags.iter_mut() {
                if rnd() < 3 {
                    f.0 = !f.0;
                }
                if rnd() < 20 {
                    f.1 = !f.1;
                }
            }
            a.push(t, names.iter().zip(flags).map(|(n, (u, s))| (n.to_string(), u, s)).collect());
        }
        a
    }

    #[test]
    fn events_replay_to_the_same_intervals() {
        let a = generated();
        let file = ActivityFile::from_activity(&a, 0.5);
        assert!(!file.events.is_empty());
        assert_eq!(sorted(file.rows()), sorted(a.rows()));
    }

    #[test]
    fn the_file_round_trips_through_disk() {
        let dir = std::env::temp_dir().join(format!("teams-file-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = ActivityFile::from_activity(&generated(), 0.5);
        write_atomic(&dir, &file).unwrap();
        assert_eq!(read(&dir).unwrap().as_ref(), Some(&file));
        assert!(!dir.join(format!("{FILE_NAME}.tmp")).exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupt_and_unknown_files_are_rejected() {
        let dir = std::env::temp_dir().join(format!("teams-file-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read(&dir).unwrap(), None, "no file");
        std::fs::write(dir.join(FILE_NAME), b"{ not json").unwrap();
        assert!(read(&dir).is_err());
        let mut file = ActivityFile::from_activity(&generated(), 0.5);
        file.version = 2;
        std::fs::write(dir.join(FILE_NAME), serde_json::to_vec(&file).unwrap()).unwrap();
        assert!(read(&dir).unwrap_err().contains("version 2"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stored_intervals_backfill_to_the_same_intervals() {
        let rows = generated().rows();
        assert_eq!(sorted(ActivityFile::from_rows(&rows).rows()), sorted(rows));
    }
}
