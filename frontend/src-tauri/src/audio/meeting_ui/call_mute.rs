//! Call mute state from the Windows 11 taskbar call microphone button
//! (change mic-mute-gate, design D2). While a recording runs, a watcher thread
//! reads the button `Shell_TrayWnd` > `SystemTray.AccentButton` named
//! "Microphone Muted: <app>" / "Microphone Unmuted: <app>" ten times a second.
//! The pipeline silences the mic channel while the state is muted. Anything
//! unclear (no call, no button, a read error, other platforms) is `Unknown`,
//! and the mic is then recorded as usual.

use super::teams::observer::{session_log, Clock};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MuteState {
    Unknown,
    Unmuted,
    Muted,
}

/// The state plus the app name; one process-wide instance, local ones in tests
/// (the pipeline tests read the global through the gate).
struct MuteCell {
    state: AtomicU8,
    app: Mutex<Option<String>>,
}

impl MuteCell {
    const fn new() -> Self {
        Self { state: AtomicU8::new(0), app: Mutex::new(None) }
    }

    fn state(&self) -> MuteState {
        match self.state.load(Ordering::Relaxed) {
            1 => MuteState::Unmuted,
            2 => MuteState::Muted,
            _ => MuteState::Unknown,
        }
    }

    fn app(&self) -> Option<String> {
        self.app.lock().ok().and_then(|a| a.clone())
    }

    fn set(&self, state: MuteState, app: Option<String>) {
        if let Ok(mut slot) = self.app.lock() {
            *slot = app;
        }
        let code = match state {
            MuteState::Unknown => 0,
            MuteState::Unmuted => 1,
            MuteState::Muted => 2,
        };
        self.state.store(code, Ordering::Relaxed);
    }
}

static CELL: MuteCell = MuteCell::new();
static WATCHER: Mutex<Option<CallMuteWatcher>> = Mutex::new(None);

pub fn state() -> MuteState {
    CELL.state()
}

pub fn is_muted() -> bool {
    state() == MuteState::Muted
}

/// The calling app the tray button names, while the state is known.
pub fn app() -> Option<String> {
    CELL.app()
}

fn set(state: MuteState, app: Option<String>) {
    CELL.set(state, app);
}

pub fn reset() {
    set(MuteState::Unknown, None);
}

/// Parse the first line of the tray button's name into (muted, app).
pub fn parse_tray_name(name: &str) -> Option<(bool, String)> {
    let rest = name.lines().next()?.trim().strip_prefix("Microphone ")?;
    let (muted, app) = if let Some(app) = rest.strip_prefix("Muted: ") {
        (true, app)
    } else {
        (false, rest.strip_prefix("Unmuted: ")?)
    };
    let app = app.trim();
    (!app.is_empty()).then(|| (muted, app.to_string()))
}

/// Watcher thread for one recording.
pub struct CallMuteWatcher {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl CallMuteWatcher {
    /// Start watching. Off Windows no thread runs and the state stays unknown.
    pub fn start(clock: Clock) -> Self {
        reset();
        let stop = Arc::new(AtomicBool::new(false));
        #[cfg(target_os = "windows")]
        let handle = {
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("call-mute".into())
                .spawn(move || windows_impl::run(clock, stop))
                .map_err(|e| log::warn!("Call mute watcher: could not start: {}", e))
                .ok()
        };
        #[cfg(not(target_os = "windows"))]
        let handle = {
            let _ = clock;
            None
        };
        session_log(if handle.is_some() { "Call mute watcher started" } else { "Call mute watcher not started (no thread on this platform)" });
        Self { stop, handle }
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        reset();
    }
}

/// Start the watcher for the recording that just started (replacing a stale one).
pub fn start_for_recording(clock: Clock) {
    let previous = WATCHER.lock().ok().and_then(|mut w| w.replace(CallMuteWatcher::start(clock)));
    if let Some(stale) = previous {
        stale.stop();
    }
}

/// Stop the recording's watcher, if one runs. Safe to call more than once.
pub fn stop_for_recording() {
    let watcher = WATCHER.lock().ok().and_then(|mut w| w.take());
    if let Some(w) = watcher {
        w.stop();
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use super::{parse_tray_name, session_log, set, Clock, MuteState};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use windows::core::BSTR;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
    use windows::Win32::System::Variant::{VARIANT, VT_BSTR};
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationCacheRequest, IUIAutomationCondition, IUIAutomationElement, TreeScope_Children,
        TreeScope_Descendants, UIA_ClassNamePropertyId, UIA_NamePropertyId,
    };

    const TICK: Duration = Duration::from_millis(100);
    const FIND_EVERY: Duration = Duration::from_secs(1);
    /// Search again this often while a button is held: on 2026-11-27 the held
    /// button read "Unmuted" once and never changed for a whole call while the
    /// user muted and unmuted, so the tray had moved on to another element.
    const REFRESH_EVERY: Duration = Duration::from_secs(5);

    /// Whether to search the tray this tick, given the time since the last search.
    fn search_due(holding: bool, since_last: Option<Duration>) -> bool {
        since_last.map_or(true, |d| d >= if holding { REFRESH_EVERY } else { FIND_EVERY })
    }

    unsafe fn class_condition(auto: &IUIAutomation, class: &str) -> windows::core::Result<IUIAutomationCondition> {
        let mut v = VARIANT::default();
        (*v.Anonymous.Anonymous).vt = VT_BSTR;
        (*v.Anonymous.Anonymous).Anonymous.bstrVal = std::mem::ManuallyDrop::new(BSTR::from(class));
        auto.CreatePropertyCondition(UIA_ClassNamePropertyId, &v)
    }

    struct Tray {
        auto: IUIAutomation,
        tray_wnd: IUIAutomationCondition,
        accent: IUIAutomationCondition,
        /// Names in one round trip over the raw view (a superset of the control
        /// view the button showed in on 2026-11-16). Elements stay live for CurrentName.
        raw_names: IUIAutomationCacheRequest,
    }

    impl Tray {
        /// The call microphone button, or the first lines of the other accent
        /// buttons (Network, Power, ...) for the log. Network, Power and the
        /// mic button share class and AutomationId: only the name tells them apart.
        unsafe fn find(&self) -> windows::core::Result<Result<IUIAutomationElement, Vec<String>>> {
            let trays = self.auto.GetRootElement()?.FindAll(TreeScope_Children, &self.tray_wnd)?;
            let mut others = Vec::new();
            for t in 0..trays.Length()? {
                let buttons = trays.GetElement(t)?.FindAllBuildCache(TreeScope_Descendants, &self.accent, &self.raw_names)?;
                for i in 0..buttons.Length()? {
                    // One unreadable button must not hide the others.
                    let Ok(el) = buttons.GetElement(i) else { continue };
                    let Ok(name) = el.CachedName().map(|n| n.to_string()) else { continue };
                    if name.starts_with("Microphone") {
                        return Ok(Ok(el));
                    }
                    others.push(name.lines().next().unwrap_or("").to_string());
                }
            }
            Ok(Err(others))
        }
    }

    pub(super) fn run(clock: Clock, stop: Arc<AtomicBool>) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let create = || unsafe {
            CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER).and_then(|auto| {
                let raw_names = auto.CreateCacheRequest()?;
                raw_names.AddProperty(UIA_NamePropertyId)?;
                raw_names.SetTreeFilter(&auto.RawViewCondition()?)?;
                Ok(Tray {
                    tray_wnd: class_condition(&auto, "Shell_TrayWnd")?,
                    accent: class_condition(&auto, "SystemTray.AccentButton")?,
                    raw_names,
                    auto,
                })
            })
        };
        // Creating UI Automation can fail transiently (E_FAIL, 2026-11-16, while
        // the Teams observer created its own): retry every second, never give up.
        let mut attempts = 0u32;
        let tray = loop {
            attempts += 1;
            match create() {
                Ok(tray) => {
                    if attempts > 1 {
                        session_log(&format!("Call mute watcher: UI Automation ready after {} attempts", attempts));
                    }
                    break Some(tray);
                }
                Err(e) if attempts == 1 || attempts % 60 == 0 => {
                    session_log(&format!("Call mute watcher: UI Automation unavailable (attempt {}), retrying every second: {}", attempts, e))
                }
                Err(_) => {}
            }
            let since = Instant::now();
            while !stop.load(Ordering::Relaxed) && since.elapsed() < FIND_EVERY {
                std::thread::sleep(TICK);
            }
            if stop.load(Ordering::Relaxed) {
                session_log(&format!("Call mute watcher: UI Automation never became available ({} attempts)", attempts));
                break None;
            }
        };
        if let Some(tray) = tray {
            run_loop(&tray, &clock, &stop);
        }
        unsafe { CoUninitialize() };
    }

    fn run_loop(tray: &Tray, clock: &Clock, stop: &AtomicBool) {
        let mut button: Option<IUIAutomationElement> = None;
        let mut last_find: Option<Instant> = None;
        let mut current = (MuteState::Unknown, None::<String>);
        let (mut transitions, mut finds, mut find_ms) = (0u32, 0u32, 0u128);
        let (mut muted_since, mut muted_total) = (None::<f64>, 0.0f64);
        let (mut logged_missing, mut logged_unparsed) = (false, false);
        while !stop.load(Ordering::Relaxed) {
            let tick = Instant::now();
            if search_due(button.is_some(), last_find.map(|at| tick - at)) {
                last_find = Some(tick);
                finds += 1;
                match unsafe { tray.find() } {
                    Ok(Ok(el)) => {
                        let same = button.as_ref().map(|held| unsafe { tray.auto.CompareElements(held, &el) }.map_or(false, |b| b.as_bool()));
                        if same == Some(false) {
                            session_log("Call mute: the tray microphone button was replaced; reading the new one");
                        }
                        button = Some(el);
                    }
                    Ok(Err(others)) => {
                        button = None;
                        if !logged_missing {
                            session_log(&format!("Call mute: no tray microphone button (other tray buttons: {})", others.join(" | ")));
                            logged_missing = true;
                        }
                    }
                    Err(e) => session_log(&format!("Call mute: tray search failed: {}", e)),
                }
                find_ms += tick.elapsed().as_millis();
            }
            let next = match button.as_ref().map(|el| unsafe { el.CurrentName() }) {
                None => (MuteState::Unknown, None),
                // The button went away with the call.
                Some(Err(_)) => {
                    button = None;
                    (MuteState::Unknown, None)
                }
                Some(Ok(name)) => {
                    let name = name.to_string();
                    match parse_tray_name(&name) {
                        Some((muted, app)) => (if muted { MuteState::Muted } else { MuteState::Unmuted }, Some(app)),
                        None => {
                            if !name.starts_with("Microphone") {
                                button = None;
                            } else if !logged_unparsed {
                                session_log(&format!("Call mute: unrecognised button name '{}'", name.lines().next().unwrap_or("")));
                                logged_unparsed = true;
                            }
                            (MuteState::Unknown, None)
                        }
                    }
                }
            };
            if next != current {
                let t = clock();
                if next.0 == MuteState::Muted {
                    muted_since = Some(t);
                } else if let Some(since) = muted_since.take() {
                    muted_total += t - since;
                }
                transitions += 1;
                session_log(&format!("Call mute: {:?}{} at {:.1} s", next.0, next.1.as_deref().map(|a| format!(" ({})", a)).unwrap_or_default(), t));
                set(next.0, next.1.clone());
                current = next;
            }
            if let Some(rest) = TICK.checked_sub(tick.elapsed()) {
                std::thread::sleep(rest);
            }
        }
        if let Some(since) = muted_since {
            muted_total += clock() - since;
        }
        session_log(&format!(
            "Call mute watcher stopped: {} transitions, {:.1} s muted, {} tray searches (avg {} ms)",
            transitions,
            muted_total,
            finds,
            if finds > 0 { find_ms / finds as u128 } else { 0 },
        ));
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn searches_each_second_without_a_button_and_refreshes_a_held_one() {
            let s = Duration::from_secs;
            assert!(search_due(false, None) && search_due(true, None), "the first tick searches");
            assert!(search_due(false, Some(s(1))));
            assert!(!search_due(true, Some(s(1))), "a held button is not searched every second");
            assert!(!search_due(true, Some(Duration::from_millis(4900))));
            assert!(search_due(true, Some(s(5))), "a held button is searched again");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_muted_and_unmuted() {
        assert_eq!(parse_tray_name("Microphone Muted: Microsoft Teams"), Some((true, "Microsoft Teams".into())));
        assert_eq!(parse_tray_name("Microphone Unmuted: Microsoft Teams"), Some((false, "Microsoft Teams".into())));
    }

    #[test]
    fn reads_only_the_first_line_of_the_real_name() {
        let name = "Microphone Unmuted: Microsoft Teams\nTo toggle mute button, press Win+Alt+K.\n\nApps using your microphone:\nmeetily\nMicrosoft Teams";
        assert_eq!(parse_tray_name(name), Some((false, "Microsoft Teams".into())));
        assert_eq!(parse_tray_name(&name.replace('\n', "\r\n")), Some((false, "Microsoft Teams".into())));
    }

    #[test]
    fn other_tray_buttons_are_not_a_mute_state() {
        for name in ["Network vention.local", "Power", "Show Hidden Icons", "", "Microphone Muted: ", "Microphone in use"] {
            assert_eq!(parse_tray_name(name), None, "{name:?}");
        }
    }

    #[test]
    fn state_round_trips_and_resets() {
        let cell = MuteCell::new();
        assert_eq!((cell.state(), cell.app()), (MuteState::Unknown, None));
        cell.set(MuteState::Muted, Some("Microsoft Teams".into()));
        assert_eq!((cell.state(), cell.app().as_deref()), (MuteState::Muted, Some("Microsoft Teams")));
        cell.set(MuteState::Unknown, None);
        assert_eq!((cell.state(), cell.app()), (MuteState::Unknown, None));
    }

    #[test]
    fn serialises_for_the_status_block() {
        assert_eq!(serde_json::to_value(MuteState::Muted).unwrap(), serde_json::json!("muted"));
        assert_eq!(serde_json::to_value(MuteState::Unknown).unwrap(), serde_json::json!("unknown"));
    }
}

/// Manual check during a Teams call: run
/// `MEETILY_CALL_MUTE_SECS=30 cargo test --lib call_mute_live -- --ignored --nocapture`
/// and toggle mute; each change prints with its time.
#[cfg(all(test, target_os = "windows"))]
mod live_check {
    use super::*;

    #[test]
    #[ignore]
    fn call_mute_live() {
        let start = std::time::Instant::now();
        let secs: u64 = std::env::var("MEETILY_CALL_MUTE_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(30);
        let watcher = CallMuteWatcher::start(Arc::new(move || start.elapsed().as_secs_f64()));
        let mut last = (state(), app());
        while start.elapsed().as_secs() < secs {
            let now = (state(), app());
            if now != last {
                println!("{:7.2} s  {:?} {:?}", start.elapsed().as_secs_f64(), now.0, now.1);
                last = now;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        watcher.stop();
    }
}

