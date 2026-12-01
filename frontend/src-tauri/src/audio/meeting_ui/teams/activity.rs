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

/// One change in the observed call (teams-speaker-turns D6): a participant's
/// flags after the change, or `gap` when no tile was visible.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActivityEvent {
    pub t: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmuted: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gap: bool,
}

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
    /// Lower-cased names of meeting-room accounts (teams-speaker-turns D5).
    rooms: std::collections::HashSet<String>,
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

    /// Meeting-room accounts known at recording start, by registry name; a
    /// "Lastname, Firstname" name also matches the first-name-first form.
    pub fn set_rooms(&mut self, names: impl IntoIterator<Item = String>) {
        self.rooms = names
            .into_iter()
            .flat_map(|n| [n.to_lowercase(), super::names::normalize_name(&n).to_lowercase()])
            .collect();
    }

    pub fn is_room(&self, participant: &str) -> bool {
        self.rooms.contains(&participant.to_lowercase())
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

    /// The history as change events (teams-speaker-turns D6): one per flip of
    /// a participant's speaking or unmuted flag, and one `gap` whenever a tick
    /// saw no tiles. Replaying them with [`TeamsActivity::from_events`] and the
    /// returned last tick time gives back the same [`TeamsActivity::rows`].
    pub fn events(&self) -> (Vec<ActivityEvent>, Option<f64>) {
        let mut out = Vec::new();
        let mut state: HashMap<Arc<str>, (bool, bool)> = HashMap::new();
        let mut in_gap = false;
        for f in &self.frames {
            if f.tiles.is_empty() {
                if !in_gap {
                    out.push(ActivityEvent { t: f.t, gap: true, ..Default::default() });
                }
                in_gap = true;
                state.clear();
                continue;
            }
            in_gap = false;
            let mut now: HashMap<Arc<str>, (bool, bool)> =
                f.tiles.iter().map(|(n, unmuted, speaking)| (n.clone(), (*unmuted, *speaking))).collect();
            let mut names: Vec<Arc<str>> = state.keys().chain(now.keys()).cloned().collect();
            names.sort();
            names.dedup();
            for name in names {
                let new = now.get(&name).copied().unwrap_or((false, false));
                if state.get(&name).copied().unwrap_or((false, false)) != new {
                    out.push(ActivityEvent { t: f.t, p: Some(name.to_string()), unmuted: Some(new.0), speaking: Some(new.1), gap: false });
                }
            }
            now.retain(|_, v| v.0 || v.1);
            state = now;
        }
        (out, self.covered_until())
    }

    /// Rebuild an activity from [`TeamsActivity::events`] output.
    pub fn from_events(events: &[ActivityEvent], covered_until: Option<f64>) -> Self {
        let mut a = Self::new();
        let mut state: HashMap<String, (bool, bool)> = HashMap::new();
        let mut i = 0;
        while i < events.len() {
            let t = events[i].t;
            let mut gap = false;
            while i < events.len() && events[i].t == t {
                let e = &events[i];
                if e.gap {
                    gap = true;
                    state.clear();
                } else if let Some(p) = &e.p {
                    state.insert(p.clone(), (e.unmuted.unwrap_or(false), e.speaking.unwrap_or(false)));
                }
                i += 1;
            }
            a.push_state(t, &state, gap);
        }
        if let Some(c) = covered_until {
            if a.covered_until().is_none_or(|last| c > last) {
                a.push_state(c, &state, state.is_empty());
            }
        }
        a
    }

    fn push_state(&mut self, t: f64, state: &HashMap<String, (bool, bool)>, gap: bool) {
        let tiles: Vec<(String, bool, bool)> =
            state.iter().filter(|(_, s)| s.0 || s.1).map(|(n, s)| (n.clone(), s.0, s.1)).collect();
        if gap || tiles.is_empty() {
            self.push_gap(t);
        } else {
            self.push(t, tiles);
        }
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

    /// Participants whose indicator is lit at transcript time `t`
    /// (lag-compensated).
    pub fn speaking_at(&self, t: f64) -> Vec<String> {
        let t = t + crate::audio::diarization::config::TEAMS_DISPLAY_LAG_S;
        self.speaking.iter().filter(|(_, iv)| iv.iter().any(|&(s, e)| s <= t && t < e)).map(|(n, _)| n.clone()).collect()
    }

    /// Cut the transcript window `[start, end]` (recording seconds) into
    /// maximal stretches with a constant set of speaking participants
    /// (teams-speaker-turns D1). Lag-compensated; returned on the transcript
    /// clock. When two or more speak, those muted there drop out. Stretches
    /// shorter than [`MIN_STRETCH_S`] join their longer neighbour; stretches
    /// where nobody speaks are dropped.
    pub fn partition(&self, start: f64, end: f64) -> Vec<Stretch> {
        let lag = crate::audio::diarization::config::TEAMS_DISPLAY_LAG_S;
        let a = start + lag;
        let mut b = end + lag;
        if let Some(c) = self.covered_until {
            b = b.min(c);
        }
        if b - a <= 0.05 {
            return Vec::new();
        }
        let mut cuts: Vec<f64> = vec![a, b];
        for iv in self.speaking.values().chain(self.unmuted.values()) {
            for &(s, e) in iv {
                cuts.extend([s, e].into_iter().filter(|t| *t > a && *t < b));
            }
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();
        let covers = |iv: Option<&Vec<(f64, f64)>>, t: f64| iv.is_some_and(|iv| iv.iter().any(|&(s, e)| s <= t && t < e));

        let mut out: Vec<Stretch> = Vec::new();
        for w in cuts.windows(2) {
            let mid = (w[0] + w[1]) / 2.0;
            let mut speakers: Vec<String> = self.speaking.iter().filter(|(_, iv)| covers(Some(iv), mid)).map(|(n, _)| n.clone()).collect();
            if speakers.len() > 1 {
                let unmuted: Vec<String> = speakers.iter().filter(|n| covers(self.unmuted.get(*n), mid)).cloned().collect();
                if !unmuted.is_empty() {
                    speakers = unmuted;
                }
            }
            speakers.sort();
            push_merged(&mut out, Stretch { start: w[0] - lag, end: w[1] - lag, speakers });
        }
        // Absorb short stretches (shortest first) into their longer neighbour.
        while out.len() > 1 {
            let Some((i, _)) = out
                .iter()
                .enumerate()
                .filter(|(_, s)| s.end - s.start < MIN_STRETCH_S)
                .min_by(|x, y| (x.1.end - x.1.start).total_cmp(&(y.1.end - y.1.start)))
            else {
                break;
            };
            let len = |s: &Stretch| s.end - s.start;
            let into = match (i.checked_sub(1).map(|p| &out[p]), out.get(i + 1)) {
                (Some(p), Some(n)) => if len(p) >= len(n) { i - 1 } else { i + 1 },
                (Some(_), None) => i - 1,
                _ => i + 1,
            };
            let short = out.remove(i);
            let target = if into > i { into - 1 } else { into };
            out[target].start = out[target].start.min(short.start);
            out[target].end = out[target].end.max(short.end);
            // Neighbours that now share a set become one stretch.
            let merged: Vec<Stretch> = std::mem::take(&mut out);
            for s in merged {
                push_merged(&mut out, s);
            }
        }
        out.retain(|s| !s.speakers.is_empty());
        out
    }
}

/// Stretches shorter than this are mostly Teams' ~1 s indicator update and
/// hold time, not a real change of speaker.
pub const MIN_STRETCH_S: f64 = 1.0;

/// A stretch of recording time with one constant set of speaking participants.
#[derive(Debug, Clone, PartialEq)]
pub struct Stretch {
    pub start: f64,
    pub end: f64,
    /// Sorted participant names; empty while nobody speaks.
    pub speakers: Vec<String>,
}

fn push_merged(out: &mut Vec<Stretch>, s: Stretch) {
    match out.last_mut() {
        Some(last) if last.speakers == s.speakers => last.end = last.end.max(s.end),
        _ => out.push(s),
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

    fn sets(st: &[Stretch]) -> Vec<(f64, f64, Vec<&str>)> {
        st.iter()
            .map(|s| ((s.start * 100.0).round() / 100.0, (s.end * 100.0).round() / 100.0, s.speakers.iter().map(String::as_str).collect()))
            .collect()
    }

    #[test]
    fn partition_cuts_between_back_to_back_speakers() {
        let tl = Timeline::from_rows(&[speak("Ivan", 100.0, 106.0), speak("Marina", 106.0, 112.0)], None);
        assert_eq!(sets(&tl.partition(100.0, 112.0)), vec![(100.0, 106.0, vec!["Ivan"]), (106.0, 112.0, vec!["Marina"])]);
    }

    #[test]
    fn partition_absorbs_a_short_flicker() {
        let tl = Timeline::from_rows(&[speak("Ivan", 0.0, 10.0), speak("Marina", 4.0, 4.6)], None);
        assert_eq!(sets(&tl.partition(0.0, 10.0)), vec![(0.0, 10.0, vec!["Ivan"])]);
    }

    #[test]
    fn partition_keeps_an_overlap_stretch() {
        let rows = [
            speak("Ivan", 0.0, 8.0),
            speak("Marina", 5.0, 12.0),
            unmute("Ivan", 0.0, 12.0),
            unmute("Marina", 0.0, 12.0),
        ];
        let tl = Timeline::from_rows(&rows, None);
        assert_eq!(
            sets(&tl.partition(0.0, 12.0)),
            vec![(0.0, 5.0, vec!["Ivan"]), (5.0, 8.0, vec!["Ivan", "Marina"]), (8.0, 12.0, vec!["Marina"])]
        );
    }

    #[test]
    fn partition_drops_a_muted_co_speaker() {
        let rows = [speak("Ivan", 0.0, 10.0), speak("Bob", 0.0, 10.0), unmute("Ivan", 0.0, 10.0)];
        assert_eq!(sets(&Timeline::from_rows(&rows, None).partition(0.0, 10.0)), vec![(0.0, 10.0, vec!["Ivan"])]);
    }

    #[test]
    fn partition_drops_silence_and_bridges_short_gaps() {
        let tl = Timeline::from_rows(&[speak("Ivan", 0.0, 4.0), speak("Ivan", 4.5, 8.0), speak("Marina", 20.0, 25.0)], None);
        assert_eq!(sets(&tl.partition(0.0, 25.0)), vec![(0.0, 8.0, vec!["Ivan"]), (20.0, 25.0, vec!["Marina"])]);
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