//! Per-recording Teams observer thread (design D1-D4). On Windows it reads,
//! through UI Automation only, the call window's participant tiles once a
//! second and which tiles show the speaking indicator four times a second,
//! minimised windows included; elsewhere it is a no-op. Any failure costs one
//! tick, never the recording.

use super::activity::TeamsActivity;
use crate::database::repositories::speaker::TeamsActivityKind;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Observer tick in seconds, recorded in the activity file.
pub const TICK_S: f64 = 0.5;

/// Recording-relative clock, in seconds.
pub type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

/// Counters written to the session log at stop.
#[derive(Debug, Default, Clone)]
pub struct ObserverStats {
    pub ticks: u64,
    /// Ticks with no Teams call window.
    pub gap_ticks: u64,
    /// Ticks where at least one remote tile showed the speaking indicator.
    pub speaking_ticks: u64,
    pub max_tiles: usize,
    pub uia_errors: u64,
    pub query_ms_total: u128,
    /// Of which: finding the call window and its tiles (once a second).
    pub tiles_ms_total: u128,
}

/// Append one line to `<data dir>/com.meetily.ai/logs/teams-observer.log`.
/// Release builds keep the console hidden, so this is the only record of what
/// the observer did during a recording. Best-effort.
pub fn session_log(line: &str) {
    log::info!("{}", line);
    // Tests never write into the real app data directory.
    if cfg!(test) {
        return;
    }
    let Some(dir) = dirs::data_dir().map(|d| d.join("com.meetily.ai").join("logs")) else { return };
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("teams-observer.log")) {
        use std::io::Write;
        let _ = writeln!(f, "{} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), line);
    }
}

/// Handle to a running observer.
pub struct TeamsObserver {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    activity: Arc<Mutex<TeamsActivity>>,
    stats: Arc<Mutex<ObserverStats>>,
}

impl TeamsObserver {
    /// Start observing. On non-Windows platforms the thread is not spawned and
    /// the activity stays empty.
    pub fn start(clock: Clock, rooms: Vec<String>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let room_count = rooms.len();
        let mut initial = TeamsActivity::new();
        initial.set_rooms(rooms);
        let activity = Arc::new(Mutex::new(initial));
        let stats = Arc::new(Mutex::new(ObserverStats::default()));
        #[cfg(target_os = "windows")]
        let handle = {
            let (stop, activity, stats) = (stop.clone(), activity.clone(), stats.clone());
            std::thread::Builder::new()
                .name("teams-observer".into())
                .spawn(move || windows_impl::run(clock, stop, activity, stats))
                .map_err(|e| log::warn!("Teams observer: could not start: {}", e))
                .ok()
        };
        #[cfg(not(target_os = "windows"))]
        let handle = {
            let _ = clock;
            None
        };
        session_log(&if handle.is_some() {
            format!("Teams observer started (Meetily {}, {} meeting room(s) marked)", env!("CARGO_PKG_VERSION"), room_count)
        } else {
            "Teams observer not started (no thread on this platform)".to_string()
        });
        Self { stop, handle, activity, stats }
    }

    /// Shared activity, for live turn naming while recording.
    pub fn activity(&self) -> Arc<Mutex<TeamsActivity>> {
        self.activity.clone()
    }

    /// Stop and join the thread, log the counters, and return the activity.
    pub fn stop(mut self) -> Arc<Mutex<TeamsActivity>> {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let s = self.stats.lock().map(|s| s.clone()).unwrap_or_default();
        let rows = self.activity.lock().map(|a| a.rows()).unwrap_or_default();
        let speaking = rows.iter().filter(|r| r.kind == TeamsActivityKind::Speaking).count();
        session_log(&format!(
            "Teams observer stopped: {} ticks ({} without a call window), max {} tiles, {} ticks with a speaker, {} speaking / {} unmuted intervals, {} UIA errors, avg query {} ms",
            s.ticks,
            s.gap_ticks,
            s.max_tiles,
            s.speaking_ticks,
            speaking,
            rows.len() - speaking,
            s.uia_errors,
            if s.ticks > 0 { s.query_ms_total / s.ticks as u128 } else { 0 },
        ));
        self.activity.clone()
    }
}

/// Manual check against the real desktop: with a Teams call open (windows may
/// be minimised), run
/// `TEAMS_PROBE_SECS=60 cargo test -p meetily --lib teams_observer_live -- --ignored --nocapture`.
#[cfg(all(test, target_os = "windows"))]
mod live_check {
    use super::*;

    #[test]
    #[ignore]
    fn teams_observer_live() {
        let start = std::time::Instant::now();
        let secs: u64 = std::env::var("TEAMS_PROBE_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(20);
        let obs = TeamsObserver::start(Arc::new(move || start.elapsed().as_secs_f64()), Vec::new());
        std::thread::sleep(std::time::Duration::from_secs(secs));
        let stats = obs.stats.lock().unwrap().clone();
        let activity = obs.stop();
        let rows = activity.lock().unwrap().rows();
        println!("{:?}\n{} activity rows", stats, rows.len());
        for r in rows.iter().take(60) {
            println!("  {:?} {:<28} {:7.2} .. {:7.2}", r.kind, r.participant, r.start_s, r.end_s);
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use super::super::activity::TeamsActivity;
    use super::super::names::{normalize_name, one_on_one_name, parse_tile_in, TileContext, TileInfo};
    use super::{Clock, ObserverStats};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use windows::core::BSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
    use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VT_I4};
    use windows::Win32::UI::Accessibility::{
        AutomationElementMode_None, CUIAutomation, IUIAutomation, IUIAutomationCacheRequest, IUIAutomationCondition,
        IUIAutomationElement, PropertyConditionFlags_MatchSubstring, TreeScope_Children,
        TreeScope_Descendants, TreeScope_Subtree, UIA_ClassNamePropertyId, UIA_ControlTypePropertyId,
        UIA_MenuItemControlTypeId, UIA_NamePropertyId, UIA_NativeWindowHandlePropertyId, UIA_TextControlTypeId,
    };

    /// One speaking query per tile costs ~20 ms of cross-process UIA calls, so
    /// 2 Hz keeps the observer near 5% of a core with 6 tiles (2026-11-11).
    const TICK: Duration = Duration::from_millis((super::TICK_S * 1000.0) as u64);
    /// Re-reading tiles is the expensive part (~600 ms for a full scan of every
    /// Teams window, 2026-11-11), so the call window's tiles are refreshed every
    /// 2 s and all windows are rescanned every 10 s or when the call is lost.
    const TILES_EVERY: Duration = Duration::from_secs(2);
    const RESCAN_EVERY: Duration = Duration::from_secs(10);
    const TEAMS_WINDOW_CLASS: &str = "TeamsWebView";
    /// CSS class Teams puts on the element that draws a tile's speaking
    /// outline (design D3/D4). Internal to Teams: a rename stops speaking
    /// detection, which the session log makes visible.
    const SPEAKING_CLASS: &str = "vdi-frame-occlusion";

    struct Tile {
        info: TileInfo,
        /// Live element: the speaking query runs inside it each tick.
        el: IUIAutomationElement,
        /// The other person of a 1:1 call. Teams draws no speaking indicator
        /// there (probe, 2026-11-27), and all system audio is theirs anyway.
        one_on_one: bool,
    }

    struct Uia {
        auto: IUIAutomation,
        menu_items: IUIAutomationCondition,
        texts: IUIAutomationCondition,
        speaking: IUIAutomationCondition,
        name_cache: IUIAutomationCacheRequest,
        window_cache: IUIAutomationCacheRequest,
        tile_cache: IUIAutomationCacheRequest,
        raw_cache: IUIAutomationCacheRequest,
        /// Parsed tiles by their UIA name, so the Text lookup runs only when a
        /// tile's name (participant or mute state) changes.
        parsed: std::cell::RefCell<HashMap<String, TileInfo>>,
        /// What the last full scan saw, for the session log.
        diag: std::cell::RefCell<Diag>,
        /// Distinct tile names logged so far with how they were read
        /// (capped), so another Teams language shows its exact wording.
        tiles_logged: std::cell::Cell<usize>,
        /// The tile context each window was last read with (design D5): when
        /// it changes, that window's cached parses are dropped.
        contexts: std::cell::RefCell<HashMap<isize, TileContext>>,
    }

    /// Diagnostics of one full scan: enough to tell "no Teams window" from
    /// "window but no tiles" (another Teams build or UI language) from "tiles".
    #[derive(Default)]
    struct Diag {
        teams_windows: usize,
        /// Top-level windows whose title mentions Teams but whose class is not
        /// `TeamsWebView` (classic Teams, another build).
        other_windows: Vec<String>,
        menu_items: usize,
        /// Menu items that were not read as tiles: in a localised Teams the
        /// English tile wording is missing.
        not_tiles: Vec<String>,
    }

    fn clip(s: &str, n: usize) -> String {
        s.chars().take(n).collect()
    }

    fn at<T>(step: &str, r: windows::core::Result<T>) -> Result<T, String> {
        r.map_err(|e| format!("{}: {}", step, e))
    }

    unsafe fn variant_i4(value: i32) -> VARIANT {
        let mut v = VARIANT::default();
        (*v.Anonymous.Anonymous).vt = VT_I4;
        (*v.Anonymous.Anonymous).Anonymous.lVal = value;
        v
    }

    impl Uia {
        /// Errors name the step that failed, for the session log.
        unsafe fn new() -> Result<Self, String> {
            let auto: IUIAutomation = at("create CUIAutomation", CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))?;
            Self::with(auto).map_err(|e| format!("set up queries: {}", e))
        }

        unsafe fn with(auto: IUIAutomation) -> windows::core::Result<Self> {
            let menu_items = auto.CreatePropertyCondition(UIA_ControlTypePropertyId, &variant_i4(UIA_MenuItemControlTypeId.0))?;
            let texts = auto.CreatePropertyCondition(UIA_ControlTypePropertyId, &variant_i4(UIA_TextControlTypeId.0))?;
            let mut class = VARIANT::default();
            (*class.Anonymous.Anonymous).vt = VT_BSTR;
            (*class.Anonymous.Anonymous).Anonymous.bstrVal = std::mem::ManuallyDrop::new(BSTR::from(SPEAKING_CLASS));
            let speaking = auto.CreatePropertyConditionEx(UIA_ClassNamePropertyId, &class, PropertyConditionFlags_MatchSubstring)?;
            // Names only, no live element needed.
            let name_cache = auto.CreateCacheRequest()?;
            name_cache.AddProperty(UIA_NamePropertyId)?;
            name_cache.SetAutomationElementMode(AutomationElementMode_None)?;
            let window_cache = auto.CreateCacheRequest()?;
            window_cache.AddProperty(UIA_ClassNamePropertyId)?;
            window_cache.AddProperty(UIA_NamePropertyId)?;
            window_cache.AddProperty(UIA_NativeWindowHandlePropertyId)?;
            window_cache.SetAutomationElementMode(AutomationElementMode_None)?;
            // Tiles are found in the (cheaper) control view and kept as live
            // elements, because the speaking query runs inside them every tick.
            let tile_cache = auto.CreateCacheRequest()?;
            tile_cache.AddProperty(UIA_NamePropertyId)?;
            // The speaking element is an unnamed container that only the raw
            // view shows; only its existence is needed.
            let raw_cache = auto.CreateCacheRequest()?;
            raw_cache.AddProperty(UIA_ClassNamePropertyId)?;
            raw_cache.SetTreeFilter(&auto.RawViewCondition()?)?;
            raw_cache.SetAutomationElementMode(AutomationElementMode_None)?;
            Ok(Self { auto, menu_items, texts, speaking, name_cache, window_cache, tile_cache, raw_cache, parsed: Default::default(), diag: Default::default(), tiles_logged: Default::default(), contexts: Default::default() })
        }

        /// Top-level Teams windows, minimised ones included.
        unsafe fn teams_windows(&self) -> windows::core::Result<Vec<HWND>> {
            let root = self.auto.GetRootElement()?;
            let all = root.FindAllBuildCache(TreeScope_Children, &self.auto.CreateTrueCondition()?, &self.window_cache)?;
            let mut out = Vec::new();
            let mut diag = self.diag.borrow_mut();
            for i in 0..all.Length()? {
                let el = all.GetElement(i)?;
                let class = el.CachedClassName().map(|c| c.to_string()).unwrap_or_default();
                if class == TEAMS_WINDOW_CLASS {
                    if let Ok(h) = el.CachedNativeWindowHandle() {
                        out.push(h);
                    }
                } else if let Ok(name) = el.CachedName().map(|n| n.to_string()) {
                    if name.contains("Teams") && diag.other_windows.len() < 5 {
                        diag.other_windows.push(format!("{} '{}'", class, clip(&name, 60)));
                    }
                }
            }
            diag.teams_windows = out.len();
            Ok(out)
        }

        /// Participant tiles of one window, named from their Text children (D9).
        unsafe fn tiles(&self, hwnd: HWND) -> windows::core::Result<Vec<Tile>> {
            let win = self.auto.ElementFromHandle(hwnd)?;
            let found = win.FindAllBuildCache(TreeScope_Descendants, &self.menu_items, &self.tile_cache)?;
            let mut out = Vec::new();
            let mut parsed = self.parsed.borrow_mut();
            let mut diag = self.diag.borrow_mut();
            diag.menu_items += found.Length()? as usize;
            let mut items = Vec::new();
            for i in 0..found.Length()? {
                let el = found.GetElement(i)?;
                let raw = el.CachedName()?.to_string();
                items.push((raw, el));
            }
            // Tiles and descriptions are learned from all of the window's
            // menu items, so any Teams language reads (design D5).
            let names: Vec<&str> = items.iter().map(|(raw, _)| raw.as_str()).collect();
            let ctx = TileContext::from_names(&names);
            let other = win.CurrentName().ok().and_then(|t| one_on_one_name(&t.to_string()));
            let mut contexts = self.contexts.borrow_mut();
            if contexts.get(&(hwnd.0 as isize)) != Some(&ctx) {
                for raw in &names {
                    parsed.remove(*raw);
                }
                contexts.insert(hwnd.0 as isize, ctx.clone());
            }
            for (raw, el) in items {
                // In a 1:1 call with the other camera off, the person is a
                // menu item named just like the window (probe, 2026-11-27).
                let bare = !ctx.is_tile(&raw) && other.as_deref() == Some(normalize_name(&raw).as_str());
                if !ctx.is_tile(&raw) && !bare {
                    if diag.not_tiles.len() < 4 && !raw.is_empty() {
                        diag.not_tiles.push(clip(&raw, 80));
                    }
                    continue;
                }
                if !parsed.contains_key(&raw) {
                    let info = if bare {
                        Some(TileInfo { name: normalize_name(&raw), unmuted: true, is_self: false })
                    } else {
                        let mut texts = Vec::new();
                        if let Ok(found_texts) = el.FindAllBuildCache(TreeScope_Subtree, &self.texts, &self.name_cache) {
                            for k in 0..found_texts.Length().unwrap_or(0) {
                                if let Ok(name) = found_texts.GetElement(k).and_then(|t| t.CachedName()) {
                                    texts.push(name.to_string());
                                }
                            }
                        }
                        parse_tile_in(&ctx, &raw, &texts)
                    };
                    let Some(info) = info else {
                        if diag.not_tiles.len() < 4 {
                            diag.not_tiles.push(format!("unparsed: {}", clip(&raw, 80)));
                        }
                        continue;
                    };
                    if self.tiles_logged.get() < 20 {
                        self.tiles_logged.set(self.tiles_logged.get() + 1);
                        super::session_log(&format!(
                            "Teams tile '{}' read as '{}'{}{}",
                            clip(&raw, 160),
                            info.name,
                            if info.is_self { " (you)" } else { "" },
                            if info.unmuted { "" } else { " (muted)" }
                        ));
                    }
                    parsed.insert(raw.clone(), info);
                }
                out.push(Tile { info: parsed[&raw].clone(), el, one_on_one: false });
            }
            let mut remote = out.iter_mut().filter(|t| !t.info.is_self);
            if let (Some(only), None) = (remote.next(), remote.next()) {
                only.one_on_one = other.as_deref() == Some(only.info.name.as_str());
            }
            Ok(out)
        }

        /// Whether the tile currently holds the speaking-outline element.
        /// Searching inside the tile is far cheaper than over the whole window.
        unsafe fn is_speaking(&self, tile: &Tile) -> windows::core::Result<bool> {
            Ok(tile.el.FindAllBuildCache(TreeScope_Descendants, &self.speaking, &self.raw_cache)?.Length()? > 0)
        }
    }

    /// The Teams window with the most participant tiles. Minimised windows
    /// count: their accessibility tree keeps updating.
    unsafe fn find_call(uia: &Uia) -> windows::core::Result<Option<(HWND, Vec<Tile>)>> {
        *uia.diag.borrow_mut() = Diag::default();
        let mut best: Option<(HWND, Vec<Tile>)> = None;
        for hwnd in uia.teams_windows()? {
            let Ok(tiles) = uia.tiles(hwnd) else { continue };
            if !tiles.is_empty() && best.as_ref().map_or(true, |(_, b)| tiles.len() > b.len()) {
                best = Some((hwnd, tiles));
            }
        }
        Ok(best)
    }

    pub(super) fn run(clock: Clock, stop: Arc<AtomicBool>, activity: Arc<Mutex<TeamsActivity>>, stats: Arc<Mutex<ObserverStats>>) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        // Creating UI Automation can fail transiently (seen 2026-11-16 as
        // E_FAIL on another computer, in the same second another watcher
        // created its own): retry every second for the whole recording.
        let mut attempts = 0u32;
        let uia = loop {
            attempts += 1;
            match unsafe { Uia::new() } {
                Ok(u) => {
                    if attempts > 1 {
                        super::session_log(&format!("Teams observer: UI Automation ready after {} attempts", attempts));
                    }
                    break Some(u);
                }
                Err(e) => {
                    if attempts == 1 || attempts % 60 == 0 {
                        super::session_log(&format!("Teams observer: UI Automation unavailable (attempt {}), retrying every second: {}", attempts, e));
                    }
                    for _ in 0..10 {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    if stop.load(Ordering::Relaxed) {
                        super::session_log(&format!("Teams observer: UI Automation never became available ({} attempts)", attempts));
                        break None;
                    }
                }
            }
        };
        if let Some(uia) = uia {
            run_loop(&uia, clock, stop, activity, stats);
        }
        unsafe { CoUninitialize() };
    }

    /// Log a scan when its outcome changes (no window / window without tiles /
    /// tiles), and the participant list when it changes.
    fn log_scan(uia: &Uia, call: &Option<(HWND, Vec<Tile>)>, last: &mut Option<(bool, bool, usize)>) {
        let d = uia.diag.borrow();
        let tiles = call.as_ref().map_or(0, |(_, t)| t.len());
        let key = (d.teams_windows > 0, tiles > 0, tiles);
        if *last == Some(key) {
            return;
        }
        *last = Some(key);
        let mut line = format!("Teams scan: {} TeamsWebView window(s), {} menu item(s), {} participant tile(s)", d.teams_windows, d.menu_items, tiles);
        if !d.other_windows.is_empty() {
            line += &format!("; other Teams-titled windows: {}", d.other_windows.join(" | "));
        }
        if tiles == 0 && !d.not_tiles.is_empty() {
            line += &format!("; menu items not read as tiles (expects English \"Context menu is available\"): {}", d.not_tiles.join(" | "));
        }
        if let Some((_, t)) = call {
            let names: Vec<String> = t.iter().map(|t| format!("{}{}{}", t.info.name, if t.info.is_self { " (you)" } else { "" }, if t.info.unmuted { "" } else { " (muted)" })).collect();
            line += &format!("; participants: {}", names.join(", "));
            if t.iter().any(|t| t.one_on_one) {
                line += "; 1:1 call: all system audio is the other person";
            }
        }
        super::session_log(&line);
    }

    fn run_loop(uia: &Uia, clock: Clock, stop: Arc<AtomicBool>, activity: Arc<Mutex<TeamsActivity>>, stats: Arc<Mutex<ObserverStats>>) {
        let mut logged_scan: Option<(bool, bool, usize)> = None;
        let mut logged_names: Vec<String> = Vec::new();
        let mut first_speaking_logged = false;
        let mut call: Option<(HWND, Vec<Tile>)> = None;
        let mut last_tiles = Instant::now() - TILES_EVERY;
        let mut last_scan = Instant::now() - RESCAN_EVERY;
        let mut last_was_gap = false;
        while !stop.load(Ordering::Relaxed) {
            let tick_start = Instant::now();
            let mut st = ObserverStats { ticks: 1, ..Default::default() };
            if tick_start - last_tiles >= TILES_EVERY {
                last_tiles = tick_start;
                let rescan = call.is_none() || tick_start - last_scan >= RESCAN_EVERY;
                let refreshed = match (&call, rescan) {
                    (Some((hwnd, _)), false) => match unsafe { uia.tiles(*hwnd) } {
                        Ok(tiles) if !tiles.is_empty() => Some(Some((*hwnd, tiles))),
                        _ => None, // the call window changed: fall back to a full scan
                    },
                    _ => None,
                };
                match refreshed {
                    Some(found) => call = found,
                    None => {
                        last_scan = tick_start;
                        match unsafe { find_call(uia) } {
                            Ok(found) => {
                                call = found;
                                log_scan(uia, &call, &mut logged_scan);
                            }
                            Err(e) => {
                                st.uia_errors += 1;
                                super::session_log(&format!("Teams scan failed: {}", e));
                            }
                        }
                    }
                }
                st.tiles_ms_total = tick_start.elapsed().as_millis();
                // Participants joining or leaving show up between full scans.
                let mut names: Vec<String> = call.iter().flat_map(|(_, t)| t.iter().map(|t| t.info.name.clone())).collect();
                names.sort();
                if !names.is_empty() && names != logged_names {
                    super::session_log(&format!("Teams participants: {}", names.join(", ")));
                    logged_names = names;
                }
            }
            let t = clock();
            // None: no call window, or a failed query (the tick is skipped and
            // the tiles are re-read next tick, since one may have gone).
            let observed = call.as_ref().and_then(|(_, tiles)| {
                let mut out = Vec::new();
                for tile in tiles.iter().filter(|t| !t.info.is_self) {
                    match if tile.one_on_one { Ok(true) } else { unsafe { uia.is_speaking(tile) } } {
                        Ok(speaking) => out.push((tile.info.name.clone(), tile.info.unmuted, speaking)),
                        Err(_) => {
                            st.uia_errors += 1;
                            last_tiles = tick_start - TILES_EVERY;
                            return None;
                        }
                    }
                }
                Some(out)
            });
            st.query_ms_total = tick_start.elapsed().as_millis();
            {
                let Ok(mut act) = activity.lock() else { break };
                match observed {
                    Some(tiles) => {
                        st.max_tiles = tiles.len();
                        st.speaking_ticks = tiles.iter().any(|t| t.2) as u64;
                        if !first_speaking_logged {
                            if let Some(who) = tiles.iter().find(|t| t.2) {
                                super::session_log(&format!("Teams: first speaking indicator seen ({} at {:.1} s)", who.0, t));
                                first_speaking_logged = true;
                            }
                        }
                        act.push(t, tiles);
                        last_was_gap = false;
                    }
                    None if call.is_none() => {
                        st.gap_ticks = 1;
                        if !last_was_gap {
                            act.push_gap(t);
                        }
                        last_was_gap = true;
                    }
                    None => {}
                }
            }
            if let Ok(mut s) = stats.lock() {
                s.ticks += st.ticks;
                s.gap_ticks += st.gap_ticks;
                s.speaking_ticks += st.speaking_ticks;
                s.max_tiles = s.max_tiles.max(st.max_tiles);
                s.uia_errors += st.uia_errors;
                s.query_ms_total += st.query_ms_total;
                s.tiles_ms_total += st.tiles_ms_total;
            }
            if let Some(rest) = TICK.checked_sub(tick_start.elapsed()) {
                std::thread::sleep(rest);
            }
        }
    }
}
