//! Stop-time Teams attribution rules (design D7): which system rows and
//! clusters a stored activity timeline names. Pure; the persistence pass
//! feeds it rows from the database and writes the result back.

use super::activity::{Stretch, Timeline};
use crate::audio::token_assignment::Token;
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

/// A row where two or more participants speak at once (teams-speaker-turns D4).
#[derive(Debug, Clone, PartialEq)]
pub struct Overlap {
    pub key: String,
    /// Sorted participant names Teams showed speaking together.
    pub candidates: Vec<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Attribution {
    pub rows: Vec<Named>,
    pub clusters: Vec<Named>,
    pub overlaps: Vec<Overlap>,
}

/// An overlap row's best candidate must beat the runner-up by this much...
pub const OVERLAP_MIN_MARGIN: f32 = 0.05;
/// ...and reach this cosine; low because the candidate set is closed.
pub const OVERLAP_MIN_SCORE: f32 = 0.35;

/// Pick the overlap row's speaker from each candidate's best cosine score.
/// Every candidate needs a score; otherwise there is no clear winner.
pub fn choose_overlap(candidates: &[String], scores: &HashMap<String, f32>) -> Option<(String, f32)> {
    let mut ranked: Vec<(&String, f32)> = candidates.iter().map(|c| scores.get(c).map(|s| (c, *s))).collect::<Option<_>>()?;
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (best, top) = *ranked.first()?;
    let runner_up = ranked.get(1).map_or(f32::MIN, |r| r.1);
    (top >= OVERLAP_MIN_SCORE && top - runner_up >= OVERLAP_MIN_MARGIN).then(|| (best.clone(), top))
}

/// Teams lights a new speaker 0.5-1.8 s after they start, never before, so a
/// turn change is looked for this far before the indicator comes on...
pub const SNAP_BACK_S: f64 = 2.0;
/// ...at a pause of at least this length between words (or the row start).
pub const MIN_PAUSE_S: f64 = 0.2;

/// Who speaks over which part of one transcript row (teams-speaker-turns D2):
/// `(start, end, participant)` in time order, from the row's Teams partition.
///
/// - A stretch with several lit tiles belongs to whoever speaks alone right
///   after it (the new speaker at a handover, the main one after a
///   backchannel), else to whoever spoke alone right before it.
/// - Each change of speaker moves back from the indicator to the longest pause
///   in the [`SNAP_BACK_S`] before it: a gap between words, or the row start
///   (after `gap_before_row` seconds of silence) when the first speaker of the
///   row was already lit before it (`lit_at_row_start`), i.e. only held over.
pub fn turn_spans(
    stretches: &[Stretch],
    tokens: &[Token],
    row_start: f64,
    gap_before_row: f64,
    lit_at_row_start: &[String],
) -> Vec<(f64, f64, String)> {
    fn solo(s: Option<&Stretch>) -> Option<&String> {
        s.filter(|s| s.speakers.len() == 1).map(|s| &s.speakers[0])
    }
    let mut spans: Vec<(f64, f64, String)> = Vec::new();
    for (i, s) in stretches.iter().enumerate() {
        let owner = match s.speakers.len() {
            1 => Some(&s.speakers[0]),
            _ => solo(stretches.get(i + 1))
                .filter(|n| s.speakers.contains(n))
                .or_else(|| solo(i.checked_sub(1).and_then(|p| stretches.get(p))).filter(|n| s.speakers.contains(n))),
        };
        let Some(owner) = owner else { continue };
        match spans.last_mut() {
            Some(last) if last.2 == *owner => last.1 = s.end,
            _ => spans.push((s.start, s.end, owner.clone())),
        }
    }
    // Pauses: (where to cut, how long). The row start counts as one when
    // the row's first speaker is only carried over from before it.
    let held_over = spans.first().is_some_and(|s| lit_at_row_start.contains(&s.2));
    let mut pauses: Vec<(f64, f64)> = if held_over { vec![(row_start, gap_before_row)] } else { Vec::new() };
    pauses.extend(tokens.windows(2).map(|w| (((w[0].end + w[1].start) / 2.0) as f64, (w[1].start - w[0].end) as f64)));
    pauses.retain(|p| p.1 >= MIN_PAUSE_S);
    for i in 1..spans.len() {
        let onset = spans[i].0;
        let floor = (onset - SNAP_BACK_S).max(if i >= 2 { spans[i - 1].0 } else { f64::MIN });
        let best = pauses.iter().filter(|p| p.0 >= floor && p.0 <= onset).max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some(&(cut, _)) = best {
            spans[i].0 = cut;
            spans[i - 1].1 = spans[i - 1].1.min(cut);
        }
    }
    spans.retain(|s| s.1 > s.0);
    spans
}

/// The speaker set covering at least half of a row, when it has two or more.
fn overlap_set(timeline: &Timeline, row: &RowWindow) -> Option<Vec<String>> {
    let mut cover: Vec<(Vec<String>, f64)> = Vec::new();
    for s in timeline.partition(row.start, row.end) {
        match cover.iter_mut().find(|(set, _)| *set == s.speakers) {
            Some((_, secs)) => *secs += s.end - s.start,
            None => cover.push((s.speakers, s.end - s.start)),
        }
    }
    let (set, secs) = cover.into_iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
    (set.len() >= 2 && secs / (row.end - row.start) >= super::activity::ROW_MIN_SHARE).then_some(set)
}

/// Name rows from the timeline, then clusters from their named rows.
pub fn attribute(rows: &[RowWindow], timeline: &Timeline) -> Attribution {
    let mut out = Attribution::default();
    // cluster -> participant -> attributed seconds
    let mut per_cluster: HashMap<&str, HashMap<String, f64>> = HashMap::new();
    for row in rows {
        let Some((participant, share)) = timeline.sole_speaker(row.start, row.end) else {
            if let Some(candidates) = overlap_set(timeline, row) {
                out.overlaps.push(Overlap { key: row.id.clone(), candidates });
            }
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

    fn scores(pairs: &[(&str, f32)]) -> HashMap<String, f32> {
        pairs.iter().map(|(n, s)| (n.to_string(), *s)).collect()
    }

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn overlap_clear_winner() {
        let got = choose_overlap(&names(&["Ivan", "Marina"]), &scores(&[("Ivan", 0.42), ("Marina", 0.71)]));
        assert_eq!(got, Some(("Marina".into(), 0.71)));
    }

    #[test]
    fn overlap_tie_within_margin_is_left() {
        assert_eq!(choose_overlap(&names(&["Ivan", "Marina"]), &scores(&[("Ivan", 0.60), ("Marina", 0.63)])), None);
    }

    #[test]
    fn overlap_winner_below_floor_is_left() {
        assert_eq!(choose_overlap(&names(&["Ivan", "Marina"]), &scores(&[("Ivan", 0.10), ("Marina", 0.30)])), None);
    }

    #[test]
    fn overlap_never_returns_a_non_candidate_or_guesses_without_audio() {
        let s = scores(&[("Alex", 0.95), ("Ivan", 0.40), ("Marina", 0.50)]);
        assert_eq!(choose_overlap(&names(&["Ivan", "Marina"]), &s), Some(("Marina".into(), 0.50)));
        assert_eq!(choose_overlap(&names(&["Ivan", "Olga"]), &s), None, "Olga has no audio");
    }

    #[test]
    fn an_overlap_row_is_reported_with_its_candidates() {
        let rows_in = [
            speak("Ivan", 0.0, 10.0),
            speak("Marina", 0.0, 10.0),
            TeamsActivityRow { participant: "Ivan".into(), kind: TeamsActivityKind::Unmuted, start_s: 0.0, end_s: 20.0 },
            TeamsActivityRow { participant: "Marina".into(), kind: TeamsActivityKind::Unmuted, start_s: 0.0, end_s: 20.0 },
        ];
        let a = attribute(&[row("r1", "SPEAKER_00", 1.0, 9.0)], &Timeline::from_rows(&rows_in, None));
        assert!(a.rows.is_empty());
        assert_eq!(a.overlaps, vec![Overlap { key: "r1".into(), candidates: names(&["Ivan", "Marina"]) }]);
    }

    fn st(a: f64, b: f64, who: &[&str]) -> Stretch {
        Stretch { start: a, end: b, speakers: names(who) }
    }

    fn words_every(start: f64, n: usize, step: f64, len: f64) -> Vec<Token> {
        (0..n).map(|i| Token { text: format!(" w{i}"), start: (start + i as f64 * step) as f32, end: (start + i as f64 * step + len) as f32, refined: false }).collect()
    }

    fn owners(spans: &[(f64, f64, String)]) -> Vec<(f64, f64, &str)> {
        spans.iter().map(|(a, b, n)| ((a * 100.0).round() / 100.0, (b * 100.0).round() / 100.0, n.as_str())).collect()
    }

    /// The 2026-11-13 case: Alexander's indicator still lit at the row start,
    /// Krystsina lit 1 s into the row although she spoke from its start after
    /// a 0.44 s pause. The whole row is hers.
    #[test]
    fn a_late_indicator_moves_back_to_the_row_start() {
        let stretches = [st(639.46, 640.48, &["Alexander"]), st(640.48, 642.14, &["Alexander", "Krystsina"]), st(642.14, 651.9, &["Krystsina"])];
        let tokens = words_every(639.46, 20, 0.62, 0.62); // evenly spread, no pauses
        assert_eq!(owners(&turn_spans(&stretches, &tokens, 639.46, 0.44, &names(&["Alexander"]))), vec![(639.46, 651.9, "Krystsina")]);
    }

    /// The 77-min call at 900 s: Artsiom lit only from the row start ("Да,
    /// работа есть."), Alexander 1.4 s later. Artsiom keeps his words.
    #[test]
    fn a_speaker_lit_within_the_row_keeps_the_start() {
        let stretches = [st(900.5, 901.9, &["Artsiom"]), st(901.9, 905.4, &["Alexander"])];
        let tokens = words_every(900.5, 10, 0.49, 0.49);
        assert_eq!(owners(&turn_spans(&stretches, &tokens, 900.5, 1.94, &[])), vec![(900.5, 901.9, "Artsiom"), (901.9, 905.4, "Alexander")]);
    }

    #[test]
    fn a_handover_overlap_goes_to_the_new_speaker() {
        let stretches = [st(100.0, 106.0, &["Ivan"]), st(106.0, 107.5, &["Ivan", "Marina"]), st(107.5, 112.0, &["Marina"])];
        let tokens = words_every(100.0, 12, 1.0, 1.0);
        assert_eq!(owners(&turn_spans(&stretches, &tokens, 100.0, 0.0, &[])), vec![(100.0, 106.0, "Ivan"), (106.0, 112.0, "Marina")]);
    }

    #[test]
    fn a_backchannel_stays_with_the_main_speaker() {
        let stretches = [st(0.0, 5.0, &["Ivan"]), st(5.0, 6.5, &["Ivan", "Marina"]), st(6.5, 12.0, &["Ivan"])];
        assert_eq!(owners(&turn_spans(&stretches, &[], 0.0, 0.0, &[])), vec![(0.0, 12.0, "Ivan")]);
    }

    #[test]
    fn the_cut_snaps_to_the_longest_pause_before_the_indicator() {
        // Words every 0.5 s with a 0.6 s pause before 104.6; Marina lit at 106.
        let mut tokens = words_every(100.0, 9, 0.5, 0.5);
        tokens.extend(words_every(105.1, 14, 0.5, 0.5));
        let stretches = [st(100.0, 106.0, &["Ivan"]), st(106.0, 112.0, &["Marina"])];
        assert_eq!(owners(&turn_spans(&stretches, &tokens, 100.0, 0.0, &[])), vec![(100.0, 104.8, "Ivan"), (104.8, 112.0, "Marina")]);
    }

    #[test]
    fn without_a_pause_the_cut_stays_at_the_indicator() {
        let stretches = [st(100.0, 106.0, &["Ivan"]), st(106.0, 112.0, &["Marina"])];
        let tokens = words_every(100.0, 24, 0.5, 0.5);
        assert_eq!(owners(&turn_spans(&stretches, &tokens, 100.0, 1.0, &names(&["Ivan"]))), vec![(100.0, 106.0, "Ivan"), (106.0, 112.0, "Marina")]);
    }

    #[test]
    fn rows_without_evidence_are_left_alone() {
        let tl = Timeline::from_rows(&[speak("Ivan", 0.0, 1.0)], None);
        assert_eq!(attribute(&[row("r1", "SPEAKER_00", 50.0, 60.0)], &tl), Attribution::default());
    }
}
