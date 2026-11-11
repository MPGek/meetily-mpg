//! Teams call activity of one recording (design D1, D3, D5).
//!
//! The observer pushes one [`TeamsActivity::push`] per tick: every remote
//! participant's mute state and whether their tile shows the speaking
//! indicator, on the recording clock. [`TeamsActivity::rows`] turns the
//! history into speaking / unmuted intervals; [`Timeline`] answers "who was
//! the only one speaking over this transcript window".

use crate::database::repositories::speaker::{TeamsActivityKind, TeamsActivityRow};
use std::collections::HashMap;
use std::sync::Arc;

/// Gaps shorter than this between two speaking intervals are bridged: one
/// missed 0.5 s tick must not split a speaker's interval.
const BRIDGE_GAP_S: f64 = 0.75;
/// A participant names a window when speaking for at least this share of it.
pub const ROW_MIN_SHARE: f64 = 0.5;

struct Frame {
    t: f64,
    /// (participant, unmuted, speaking); empty when no call window was found.
    tiles: Vec<(Arc<str>, bool, bool)>,
}

/// Observed activity of one recording. Not thread-safe by itself; the
/// observer and the live naming path share it behind a mutex.
#[derive(Default)]
pub struct TeamsActivity {
    frames: Vec<Frame>,
    names: HashMap<String, Arc<str>>,
}

impl TeamsActivity {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one tick at recording time `t`: (participant, unmuted,
    /// speaking) for the remote participants only (the local user's tile is
    /// never passed).
    pub fn push(&mut self, t: f64, tiles: Vec<(String, bool, bool)>) {
        let tiles = tiles
            .into_iter()
            .map(|(name, unmuted, speaking)| {
                let name = self.names.entry(name.clone()).or_insert_with(|| Arc::from(name.as_str())).clone();
                (name, unmuted, speaking)
            })
            .collect();
        self.frames.push(Frame { t, tiles });
    }

    /// Record that no call window was found at `t`: every open interval ends here.
    pub fn push_gap(&mut self, t: f64) {
        self.frames.push(Frame { t, tiles: Vec::new() });
    }

    /// Recording time of the newest tick.
    pub fn covered_until(&self) -> Option<f64> {
        self.frames.last().map(|f| f.t)
    }

    /// Speaking and unmuted intervals of the whole history.
    pub fn rows(&self) -> Vec<TeamsActivityRow> {
        let mut out = Vec::new();
        for name in self.names.values() {
            let speaking = self.frames.iter().map(|f| (f.t, f.tiles.iter().any(|(n, _, s)| n == name && *s)));
            let unmuted = self.frames.iter().map(|f| (f.t, f.tiles.iter().any(|(n, u, _)| n == name && *u)));
            for (kind, found) in [
                (TeamsActivityKind::Speaking, intervals(speaking, BRIDGE_GAP_S)),
                (TeamsActivityKind::Unmuted, intervals(unmuted, 0.0)),
            ] {
                out.extend(found.into_iter().map(|(a, b)| TeamsActivityRow {
                    participant: name.to_string(),
                    kind,
                    start_s: a,
                    end_s: b,
                }));
            }
        }
        out.sort_by(|a, b| a.start_s.total_cmp(&b.start_s).then(a.participant.cmp(&b.participant)));
        out
    }

    /// A query view of the current history, limited to what was observed.
    pub fn timeline(&self) -> Timeline {
        Timeline::from_rows(&self.rows(), self.covered_until())
    }
}
/// On/off samples (time, on) -> closed intervals; an interval ends at the
/// first off sample (or the last sample). Gaps shorter than `bridge` merge.
fn intervals(states: impl Iterator<Item = (f64, bool)>, bridge: f64) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    let mut open: Option<f64> = None;
    let mut last_t = None;
    for (t, on) in states {
        match (on, open) {
            (true, None) => {
                open = match out.last() {
                    Some(&(a, b)) if t - b < bridge => {
                        out.pop();
                        Some(a)
                    }
                    _ => Some(t),
                }
            }
            (false, Some(a)) => {
                out.push((a, t));
                open = None;
            }
            _ => {}
        }
        last_t = Some(t);
    }
    if let (Some(a), Some(t)) = (open, last_t) {
        if t > a {
            out.push((a, t));
        }
    }
    out
}

/// Speaking / unmuted intervals per participant, queried with the display
/// lag compensated.
pub struct Timeline {
    speaking: HashMap<String, Vec<(f64, f64)>>,
    unmuted: HashMap<String, Vec<(f64, f64)>>,
    covered_until: Option<f64>,
}

fn overlap(iv: &[(f64, f64)], a: f64, b: f64) -> f64 {
    iv.iter().map(|&(s, e)| (e.min(b) - s.max(a)).max(0.0)).sum()
}

impl Timeline {
    /// `covered_until` limits queries to observed time (live use); None for a
    /// finished recording.
    pub fn from_rows(rows: &[TeamsActivityRow], covered_until: Option<f64>) -> Self {
        let mut speaking: HashMap<String, Vec<(f64, f64)>> = HashMap::new();
        let mut unmuted: HashMap<String, Vec<(f64, f64)>> = HashMap::new();
        for r in rows {
            let map = match r.kind {
                TeamsActivityKind::Speaking => &mut speaking,
                TeamsActivityKind::Unmuted => &mut unmuted,
            };
            map.entry(r.participant.clone()).or_default().push((r.start_s, r.end_s));
        }
        Self { speaking, unmuted, covered_until }
    }

    pub fn is_empty(&self) -> bool {
        self.speaking.is_empty()
    }

    /// The only participant speaking for at least half of the transcript
    /// window `[start, end]` (recording seconds), with that share. When
    /// several qualify, those muted throughout the window drop out.
    pub fn sole_speaker(&self, start: f64, end: f64) -> Option<(String, f64)> {
        let lag = crate::audio::diarization::config::TEAMS_DISPLAY_LAG_S;
        let a = start + lag;
        let mut b = end + lag;
        if let Some(c) = self.covered_until {
            b = b.min(c);
        }
        let len = b - a;
        if len <= 0.05 {
            return None;
        }
        let mut qualifying: Vec<(&str, f64)> = self
            .speaking
            .iter()
            .map(|(name, iv)| (name.as_str(), overlap(iv, a, b) / len))
            .filter(|(_, share)| *share >= ROW_MIN_SHARE)
            .collect();
        if qualifying.len() > 1 {
            qualifying.retain(|(name, _)| self.unmuted.get(*name).is_some_and(|iv| overlap(iv, a, b) > 0.0));
        }
        match qualifying.as_slice() {
            [(name, share)] => Some((name.to_string(), share.min(1.0))),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::diarization::config::TEAMS_DISPLAY_LAG_S as LAG;

    fn speak(p: &str, a: f64, b: f64) -> TeamsActivityRow {
        TeamsActivityRow { participant: p.into(), kind: TeamsActivityKind::Speaking, start_s: a + LAG, end_s: b + LAG }
    }

    fn unmute(p: &str, a: f64, b: f64) -> TeamsActivityRow {
        TeamsActivityRow { participant: p.into(), kind: TeamsActivityKind::Unmuted, start_s: a + LAG, end_s: b + LAG }
    }

    #[test]
    fn intervals_bridge_short_gaps_only() {
        let s = [(0.0, true), (1.0, false), (1.25, true), (2.0, false), (3.0, true), (4.0, false)];
        assert_eq!(intervals(s.into_iter(), 0.5), vec![(0.0, 2.0), (3.0, 4.0)]);
        assert_eq!(intervals([(0.0, true), (1.0, true)].into_iter(), 0.5), vec![(0.0, 1.0)], "open interval closes at the end");
    }

    #[test]
    fn intervals_follow_the_speaking_and_unmuted_flags() {
        let mut act = TeamsActivity::new();
        // Ivan speaks 0-1 s and 2-3 s (a 1 s gap, not bridged); Marina never speaks.
        for i in 0..16 {
            let t = i as f64 * 0.25;
            let speaking = t < 1.0 || (2.0..3.0).contains(&t);
            act.push(t, vec![("Ivan".into(), true, speaking), ("Marina".into(), false, false)]);
        }
        let rows = act.rows();
        let ivan: Vec<_> = rows
            .iter()
            .filter(|r| r.participant == "Ivan" && r.kind == TeamsActivityKind::Speaking)
            .map(|r| (r.start_s, r.end_s))
            .collect();
        assert_eq!(ivan, vec![(0.0, 1.0), (2.0, 3.0)]);
        assert!(rows.iter().all(|r| !(r.participant == "Marina" && r.kind == TeamsActivityKind::Speaking)));
        assert!(rows.iter().any(|r| r.participant == "Ivan" && r.kind == TeamsActivityKind::Unmuted));
        assert!(rows.iter().all(|r| !(r.participant == "Marina" && r.kind == TeamsActivityKind::Unmuted)));
    }

    #[test]
    fn a_gap_frame_ends_speaking() {
        let mut act = TeamsActivity::new();
        for i in 0..40 {
            act.push(i as f64 * 0.25, vec![("Ivan".into(), true, true), ("Bob".into(), true, i < 20)]);
        }
        act.push_gap(10.0);
        let ivan: Vec<_> = act.rows().into_iter().filter(|r| r.participant == "Ivan" && r.kind == TeamsActivityKind::Speaking).collect();
        assert_eq!(ivan.last().map(|r| r.end_s), Some(10.0));
    }

    #[test]
    fn sole_speaker_compensates_lag() {
        let tl = Timeline::from_rows(&[speak("Ivan", 120.0, 135.0)], None);
        assert_eq!(tl.sole_speaker(120.0, 128.0).map(|(n, _)| n).as_deref(), Some("Ivan"));
        assert_eq!(tl.sole_speaker(140.0, 145.0), None);
    }

    #[test]
    fn two_speakers_leave_the_window_unnamed_unless_one_is_muted() {
        let both = [speak("Alexander", 0.0, 10.0), speak("Ivan", 0.0, 10.0), unmute("Alexander", 0.0, 10.0), unmute("Ivan", 0.0, 10.0)];
        assert_eq!(Timeline::from_rows(&both, None).sole_speaker(2.0, 8.0), None);
        let one_muted = [speak("Alexander", 0.0, 10.0), speak("Ivan", 0.0, 10.0), unmute("Ivan", 0.0, 10.0)];
        assert_eq!(Timeline::from_rows(&one_muted, None).sole_speaker(2.0, 8.0).map(|(n, _)| n).as_deref(), Some("Ivan"));
    }

    #[test]
    fn below_half_is_not_enough() {
        let tl = Timeline::from_rows(&[speak("Ivan", 0.0, 4.0)], None);
        assert_eq!(tl.sole_speaker(0.0, 10.0), None);
    }

    #[test]
    fn live_queries_only_use_observed_time() {
        // Observed up to 5 s (+lag): a turn 3..9 s is judged on 3..5 s only.
        let tl = Timeline::from_rows(&[speak("Ivan", 3.0, 5.0)], Some(5.0 + LAG));
        assert_eq!(tl.sole_speaker(3.0, 9.0).map(|(n, _)| n).as_deref(), Some("Ivan"));
        let none_yet = Timeline::from_rows(&[], Some(2.0));
        assert_eq!(none_yet.sole_speaker(3.0, 9.0), None);
    }
}