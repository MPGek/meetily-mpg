//! Stop-time Teams attribution rules (design D7): which system rows and
//! clusters a stored activity timeline names. Pure; the persistence pass
//! feeds it rows from the database and writes the result back.

use super::activity::Timeline;
use std::collections::HashMap;

/// A cluster is bound when one participant holds at least this share of its
/// Teams-attributed speech...
pub const CLUSTER_MIN_SHARE: f64 = 0.6;
/// ...and at least this many seconds of it.
pub const CLUSTER_MIN_SECS: f64 = 5.0;

/// One system-channel transcript row.
#[derive(Debug, Clone)]
pub struct RowWindow {
    pub id: String,
    pub cluster: Option<String>,
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Named {
    /// Row id or cluster label.
    pub key: String,
    pub participant: String,
    pub share: f64,
}

#[derive(Debug, Default, PartialEq)]
pub struct Attribution {
    pub rows: Vec<Named>,
    pub clusters: Vec<Named>,
}

/// Name rows from the timeline, then clusters from their named rows.
pub fn attribute(rows: &[RowWindow], timeline: &Timeline) -> Attribution {
    let mut out = Attribution::default();
    // cluster -> participant -> attributed seconds
    let mut per_cluster: HashMap<&str, HashMap<String, f64>> = HashMap::new();
    for row in rows {
        let Some((participant, share)) = timeline.sole_speaker(row.start, row.end) else {
            continue;
        };
        if let Some(cluster) = row.cluster.as_deref() {
            *per_cluster.entry(cluster).or_default().entry(participant.clone()).or_insert(0.0) += row.end - row.start;
        }
        out.rows.push(Named { key: row.id.clone(), participant, share });
    }
    for (cluster, seconds) in per_cluster {
        let total: f64 = seconds.values().sum();
        let Some((participant, secs)) = seconds.into_iter().max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0))) else {
            continue;
        };
        let share = secs / total;
        if share >= CLUSTER_MIN_SHARE && secs >= CLUSTER_MIN_SECS {
            out.clusters.push(Named { key: cluster.to_string(), participant, share });
        }
    }
    out.clusters.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::diarization::config::TEAMS_DISPLAY_LAG_S as LAG;
    use crate::database::repositories::speaker::{TeamsActivityKind, TeamsActivityRow};

    fn speak(p: &str, a: f64, b: f64) -> TeamsActivityRow {
        TeamsActivityRow { participant: p.into(), kind: TeamsActivityKind::Speaking, start_s: a + LAG, end_s: b + LAG }
    }

    fn row(id: &str, cluster: &str, a: f64, b: f64) -> RowWindow {
        RowWindow { id: id.into(), cluster: Some(cluster.into()), start: a, end: b }
    }

    /// The 2026-11-10 spike case: SPEAKER_30 is 17 s of Ivan and 1 s of
    /// Alexander, and is bound to Ivan; the rows are named individually.
    #[test]
    fn cluster_bound_to_the_dominant_participant() {
        let tl = Timeline::from_rows(&[speak("Ivan", 132.0, 149.0), speak("Alexander", 200.0, 201.0)], None);
        let rows = [row("r1", "SPEAKER_30", 132.0, 147.3), row("r2", "SPEAKER_30", 147.3, 149.0), row("r3", "SPEAKER_30", 200.0, 201.0)];
        let a = attribute(&rows, &tl);
        assert_eq!(a.rows.iter().map(|n| (n.key.as_str(), n.participant.as_str())).collect::<Vec<_>>(), vec![("r1", "Ivan"), ("r2", "Ivan"), ("r3", "Alexander")]);
        assert_eq!(a.clusters.len(), 1);
        assert_eq!((a.clusters[0].key.as_str(), a.clusters[0].participant.as_str()), ("SPEAKER_30", "Ivan"));
        assert!((a.clusters[0].share - 17.0 / 18.0).abs() < 1e-9);
    }

    #[test]
    fn a_mixed_cluster_is_not_bound() {
        let tl = Timeline::from_rows(&[speak("Ivan", 0.0, 10.0), speak("Bob", 10.0, 20.0)], None);
        let a = attribute(&[row("r1", "SPEAKER_00", 0.0, 10.0), row("r2", "SPEAKER_00", 10.0, 20.0)], &tl);
        assert_eq!(a.rows.len(), 2, "each row still gets its own name");
        assert!(a.clusters.is_empty());
    }

    #[test]
    fn too_little_attributed_speech_does_not_bind() {
        let tl = Timeline::from_rows(&[speak("Ivan", 0.0, 3.0)], None);
        let a = attribute(&[row("r1", "SPEAKER_00", 0.0, 3.0)], &tl);
        assert_eq!(a.rows.len(), 1);
        assert!(a.clusters.is_empty(), "3 s is below the 5 s minimum");
    }

    #[test]
    fn rows_without_evidence_are_left_alone() {
        let tl = Timeline::from_rows(&[speak("Ivan", 0.0, 1.0)], None);
        assert_eq!(attribute(&[row("r1", "SPEAKER_00", 50.0, 60.0)], &tl), Attribution::default());
    }
}
