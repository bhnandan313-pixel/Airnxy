use rdev::{listen, Event, EventType, Key};
use serde::{Deserialize, Serialize};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Corridor (physical px) around the agent's active mouse segment so
/// DPI scaling and curved Bézier paths never self-abort Airnxy.
const HUMAN_OVERRIDE_CORRIDOR_PX: f64 = 120.0;
/// Idle / inter-step physical px movement delta threshold before pausing on user mouse override.
const IDLE_MOUSE_OVERRIDE_DELTA_PX: f64 = 24.0;
/// Grace window after an automated move or typing finishes so queued synthetic events are ignored.
const SYNTHETIC_GRACE_MS: u64 = 220;
/// Require 2 consecutive out-of-corridor moves during in-flight motion before declaring a human override.
const REQUIRED_OVERRIDE_SAMPLES: u8 = 2;
/// Maximum interval between two Escape taps to trigger a double-tap abort.
const DOUBLE_ESC_WINDOW_MS: u64 = 1_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AbortReason {
    EscapeKey,
    DoubleEsc,
    HumanMouseOverride,
    ManualStop,
    HotkeyStop,
    ListenerDied,
}

impl AbortReason {
    pub fn description(&self) -> &'static str {
        match self {
            Self::EscapeKey | Self::DoubleEsc => "Stopped by Escape kill switch",
            Self::HumanMouseOverride => "Stopped because mouse was moved manually",
            Self::ManualStop => "Stopped by user",
            Self::HotkeyStop => "Stopped by emergency hotkey",
            Self::ListenerDied => "Stopped because OS input safety hook died (fail-closed)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    UserMouseOverride,
    UserKeyboardOverride,
    ManualPause,
}

impl PauseReason {
    pub fn description(&self) -> &'static str {
        match self {
            Self::UserMouseOverride => "Paused because you moved the mouse",
            Self::UserKeyboardOverride => "Paused because you pressed a key",
            Self::ManualPause => "Paused by user",
        }
    }
}

#[derive(Debug, Clone)]
struct MotionCorridor {
    from: (f64, f64),
    to: (f64, f64),
    in_flight: bool,
    grace_until: Instant,
    consecutive_outliers: u8,
    idle_anchor: Option<(f64, f64)>,
}

impl Default for MotionCorridor {
    fn default() -> Self {
        Self {
            from: (0.0, 0.0),
            to: (0.0, 0.0),
            in_flight: false,
            grace_until: Instant::now() - Duration::from_secs(1),
            consecutive_outliers: 0,
            idle_anchor: None,
        }
    }
}

#[derive(Debug, Clone)]
struct TypingState {
    in_flight: bool,
    grace_until: Instant,
}

impl Default for TypingState {
    fn default() -> Self {
        Self {
            in_flight: false,
            grace_until: Instant::now() - Duration::from_secs(1),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct ModifierState {
    ctrl: bool,
    shift: bool,
    alt: bool,
    meta: bool,
}

impl ModifierState {
    fn update(&mut self, key: Key, is_press: bool) -> bool {
        match key {
            Key::ControlLeft | Key::ControlRight => {
                self.ctrl = is_press;
                true
            }
            Key::ShiftLeft | Key::ShiftRight => {
                self.shift = is_press;
                true
            }
            Key::Alt | Key::AltGr => {
                self.alt = is_press;
                true
            }
            Key::MetaLeft | Key::MetaRight => {
                self.meta = is_press;
                true
            }
            _ => false,
        }
    }

    fn clear(&mut self) {
        self.ctrl = false;
        self.shift = false;
        self.alt = false;
        self.meta = false;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IgnoredShortcut {
    ctrl: bool,
    shift: bool,
    alt: bool,
    meta: bool,
    key: Key,
}

impl IgnoredShortcut {
    fn matches(&self, mods: &ModifierState, key: Key) -> bool {
        self.ctrl == mods.ctrl
            && self.shift == mods.shift
            && self.alt == mods.alt
            && self.meta == mods.meta
            && self.key == key
    }
}

pub struct KillSwitch {
    aborted: AtomicBool,
    paused: AtomicBool,
    agent_running: AtomicBool,
    listener_started: AtomicBool,
    listener_failed: AtomicBool,
    double_esc_enabled: AtomicBool,
    pause_on_user_input: AtomicBool,
    reason: Mutex<Option<AbortReason>>,
    pause_reason: Mutex<Option<PauseReason>>,
    motion: Mutex<MotionCorridor>,
    typing: Mutex<TypingState>,
    modifiers: Mutex<ModifierState>,
    ignored_shortcut: Mutex<Option<IgnoredShortcut>>,
    last_esc_at: Mutex<Option<Instant>>,
    dispatch_tx: Mutex<Option<mpsc::SyncSender<AbortReason>>>,
    pause_tx: Mutex<Option<mpsc::SyncSender<PauseReason>>>,
}

impl Default for KillSwitch {
    fn default() -> Self {
        Self::new()
    }
}

impl KillSwitch {
    pub fn new() -> Self {
        Self {
            aborted: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            agent_running: AtomicBool::new(false),
            listener_started: AtomicBool::new(false),
            listener_failed: AtomicBool::new(false),
            double_esc_enabled: AtomicBool::new(true),
            pause_on_user_input: AtomicBool::new(true),
            reason: Mutex::new(None),
            pause_reason: Mutex::new(None),
            motion: Mutex::new(MotionCorridor::default()),
            typing: Mutex::new(TypingState::default()),
            modifiers: Mutex::new(ModifierState::default()),
            ignored_shortcut: Mutex::new(parse_ignored_shortcut("Ctrl+Shift+Space")),
            last_esc_at: Mutex::new(None),
            dispatch_tx: Mutex::new(None),
            pause_tx: Mutex::new(None),
        }
    }

    pub fn is_listener_failed(&self) -> bool {
        self.listener_failed.load(Ordering::SeqCst)
    }

    pub fn ensure_healthy(&self) -> Result<(), String> {
        if self.is_listener_failed() {
            return Err(
                "Hardware kill-switch input hook failed; refusing to run automated actions (fail-closed)."
                    .to_string(),
            );
        }
        Ok(())
    }

    pub fn set_double_esc_enabled(&self, enabled: bool) {
        self.double_esc_enabled.store(enabled, Ordering::SeqCst);
        if !enabled {
            if let Ok(mut esc) = self.last_esc_at.lock() {
                *esc = None;
            }
        }
    }

    pub fn is_double_esc_enabled(&self) -> bool {
        self.double_esc_enabled.load(Ordering::SeqCst)
    }

    pub fn set_pause_on_user_input(&self, enabled: bool) {
        self.pause_on_user_input.store(enabled, Ordering::SeqCst);
    }

    pub fn is_pause_on_user_input(&self) -> bool {
        self.pause_on_user_input.load(Ordering::SeqCst)
    }

    pub fn set_ignored_shortcut(&self, shortcut: &str) {
        if let Ok(mut guard) = self.ignored_shortcut.lock() {
            *guard = parse_ignored_shortcut(shortcut);
        }
    }

    pub fn set_agent_running(&self, running: bool) {
        self.agent_running.store(running, Ordering::SeqCst);
        if !running {
            self.paused.store(false, Ordering::SeqCst);
            if let Ok(mut r) = self.pause_reason.lock() {
                *r = None;
            }
            if let Ok(mut m) = self.motion.lock() {
                m.in_flight = false;
                m.consecutive_outliers = 0;
                m.idle_anchor = None;
            }
            if let Ok(mut t) = self.typing.lock() {
                t.in_flight = false;
            }
            if let Ok(mut mods) = self.modifiers.lock() {
                mods.clear();
            }
            if let Ok(mut esc) = self.last_esc_at.lock() {
                *esc = None;
            }
        } else if let Ok(mut m) = self.motion.lock() {
            m.idle_anchor = None;
            m.consecutive_outliers = 0;
        }
    }

    /// Resets the abort and pause state unless `listener_failed` has latched (fail-closed).
    pub fn reset(&self) {
        if self.is_listener_failed() {
            return;
        }
        self.aborted.store(false, Ordering::SeqCst);
        self.paused.store(false, Ordering::SeqCst);
        if let Ok(mut r) = self.reason.lock() {
            *r = None;
        }
        if let Ok(mut pr) = self.pause_reason.lock() {
            *pr = None;
        }
        if let Ok(mut m) = self.motion.lock() {
            m.in_flight = false;
            m.consecutive_outliers = 0;
            m.idle_anchor = None;
        }
        if let Ok(mut t) = self.typing.lock() {
            t.in_flight = false;
        }
        if let Ok(mut mods) = self.modifiers.lock() {
            mods.clear();
        }
        if let Ok(mut esc) = self.last_esc_at.lock() {
            *esc = None;
        }
    }

    pub fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::SeqCst)
    }

    pub fn abort_reason(&self) -> Option<AbortReason> {
        self.reason.lock().ok().and_then(|r| r.clone())
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn pause_reason(&self) -> Option<PauseReason> {
        self.pause_reason.lock().ok().and_then(|r| *r)
    }

    pub fn pause(&self, reason: PauseReason) {
        if self.is_aborted() {
            return;
        }
        if self
            .paused
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            if let Ok(mut guard) = self.pause_reason.lock() {
                *guard = Some(reason);
            }
            if let Ok(guard) = self.pause_tx.lock() {
                if let Some(tx) = guard.as_ref() {
                    let _ = tx.try_send(reason);
                }
            }
        }
    }

    pub fn resume(&self) {
        if self.is_aborted() {
            return;
        }
        self.paused.store(false, Ordering::SeqCst);
        if let Ok(mut guard) = self.pause_reason.lock() {
            *guard = None;
        }
        if let Ok(mut m) = self.motion.lock() {
            m.in_flight = false;
            m.consecutive_outliers = 0;
            m.idle_anchor = None;
            m.grace_until = Instant::now() + Duration::from_millis(SYNTHETIC_GRACE_MS);
        }
        if let Ok(mut mods) = self.modifiers.lock() {
            mods.clear();
        }
    }

    pub fn on_pause(&self, callback: Arc<dyn Fn(PauseReason) + Send + Sync>) {
        let (tx, rx) = mpsc::sync_channel::<PauseReason>(8);
        if let Ok(mut guard) = self.pause_tx.lock() {
            *guard = Some(tx);
        }
        thread::Builder::new()
            .name("airnxy-killswitch-pause-dispatch".to_string())
            .spawn(move || {
                while let Ok(reason) = rx.recv() {
                    callback(reason);
                }
            })
            .ok();
    }

    pub fn begin_agent_motion(&self, from: (i32, i32), to: (i32, i32)) {
        self.begin_agent_motion_at(from, to, Instant::now());
    }

    pub fn begin_agent_motion_at(&self, from: (i32, i32), to: (i32, i32), now: Instant) {
        if let Ok(mut m) = self.motion.lock() {
            m.from = (from.0 as f64, from.1 as f64);
            m.to = (to.0 as f64, to.1 as f64);
            m.in_flight = true;
            m.grace_until = now + Duration::from_millis(SYNTHETIC_GRACE_MS);
            m.consecutive_outliers = 0;
            m.idle_anchor = Some((to.0 as f64, to.1 as f64));
        }
    }

    pub fn end_agent_motion(&self) {
        self.end_agent_motion_at(Instant::now());
    }

    pub fn end_agent_motion_at(&self, now: Instant) {
        if let Ok(mut m) = self.motion.lock() {
            m.in_flight = false;
            m.grace_until = now + Duration::from_millis(SYNTHETIC_GRACE_MS);
            m.consecutive_outliers = 0;
            m.idle_anchor = Some(m.to);
        }
    }

    pub fn begin_agent_typing(&self) {
        self.begin_agent_typing_at(Instant::now());
    }

    pub fn begin_agent_typing_at(&self, now: Instant) {
        if let Ok(mut t) = self.typing.lock() {
            t.in_flight = true;
            t.grace_until = now + Duration::from_millis(SYNTHETIC_GRACE_MS);
        }
    }

    pub fn end_agent_typing(&self) {
        self.end_agent_typing_at(Instant::now());
    }

    pub fn end_agent_typing_at(&self, now: Instant) {
        if let Ok(mut t) = self.typing.lock() {
            t.in_flight = false;
            t.grace_until = now + Duration::from_millis(SYNTHETIC_GRACE_MS);
        }
    }

    pub fn is_agent_typing(&self) -> bool {
        self.is_agent_typing_at(Instant::now())
    }

    pub fn is_agent_typing_at(&self, now: Instant) -> bool {
        self.typing
            .lock()
            .map(|t| t.in_flight || now < t.grace_until)
            .unwrap_or(false)
    }

    pub fn trigger(&self, reason: AbortReason) {
        if self
            .aborted
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            self.paused.store(false, Ordering::SeqCst);
            if let Ok(mut guard) = self.reason.lock() {
                *guard = Some(reason.clone());
            }
            if let Ok(guard) = self.dispatch_tx.lock() {
                if let Some(tx) = guard.as_ref() {
                    let _ = tx.try_send(reason);
                }
            }
        }
    }

    pub fn record_escape_tap(&self, now: Instant) -> bool {
        if !self.is_double_esc_enabled() {
            return false;
        }
        let Ok(mut last) = self.last_esc_at.lock() else {
            return false;
        };
        if let Some(prev) = *last {
            if now.saturating_duration_since(prev) <= Duration::from_millis(DOUBLE_ESC_WINDOW_MS) {
                *last = None;
                self.trigger(AbortReason::DoubleEsc);
                return true;
            }
        }
        *last = Some(now);
        false
    }

    fn latch_listener_failure(&self) {
        self.listener_failed.store(true, Ordering::SeqCst);
        self.aborted.store(true, Ordering::SeqCst);
        self.paused.store(false, Ordering::SeqCst);
        if let Ok(mut guard) = self.reason.lock() {
            *guard = Some(AbortReason::ListenerDied);
        }
        if let Ok(guard) = self.dispatch_tx.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.try_send(AbortReason::ListenerDied);
            }
        }
    }

    /// Starts the OS hook listener once on a named thread wrapped in `catch_unwind`.
    /// Callbacks run on a dedicated worker thread to avoid Windows hook timeouts.
    pub fn start_listener(self: &Arc<Self>, on_trigger: Arc<dyn Fn(AbortReason) + Send + Sync>) {
        if self
            .listener_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }

        let (tx, rx) = mpsc::sync_channel::<AbortReason>(8);
        if let Ok(mut guard) = self.dispatch_tx.lock() {
            *guard = Some(tx);
        }

        thread::Builder::new()
            .name("airnxy-killswitch-dispatch".to_string())
            .spawn(move || {
                while let Ok(reason) = rx.recv() {
                    on_trigger(reason);
                }
            })
            .ok();

        let ks = Arc::clone(self);
        let spawn_res = thread::Builder::new()
            .name("airnxy-killswitch-hook".to_string())
            .spawn(move || {
                let ks_for_hook = Arc::clone(&ks);
                let outcome = catch_unwind(AssertUnwindSafe(move || {
                    let callback = move |event: Event| {
                        if !ks_for_hook.agent_running.load(Ordering::Relaxed)
                            || ks_for_hook.is_aborted()
                        {
                            return;
                        }
                        let now = Instant::now();
                        match event.event_type {
                            EventType::KeyPress(Key::Escape) => {
                                let _ = ks_for_hook.record_escape_tap(now);
                            }
                            EventType::KeyPress(key) => {
                                ks_for_hook.evaluate_key_event_at(key, true, now);
                            }
                            EventType::KeyRelease(key) => {
                                ks_for_hook.evaluate_key_event_at(key, false, now);
                            }
                            EventType::MouseMove { x, y } => {
                                ks_for_hook.evaluate_mouse_move_at(x, y, now);
                            }
                            _ => {}
                        }
                    };
                    listen(callback)
                }));

                match outcome {
                    Ok(Ok(())) => {
                        eprintln!("[os-engine] killswitch listener exited unexpectedly");
                        ks.latch_listener_failure();
                    }
                    Ok(Err(err)) => {
                        eprintln!("[os-engine] killswitch listener error: {err:?}");
                        ks.latch_listener_failure();
                    }
                    Err(_) => {
                        eprintln!("[os-engine] killswitch listener panicked");
                        ks.latch_listener_failure();
                    }
                }
            });

        if spawn_res.is_err() {
            self.latch_listener_failure();
        }
    }

    pub fn evaluate_mouse_move(&self, x: f64, y: f64) {
        self.evaluate_mouse_move_at(x, y, Instant::now());
    }

    pub fn evaluate_mouse_move_at(&self, x: f64, y: f64, now: Instant) {
        if !self.is_pause_on_user_input() || self.is_aborted() || self.is_paused() {
            return;
        }

        let Ok(mut m) = self.motion.lock() else {
            return;
        };

        if m.in_flight {
            let dist = point_to_segment_distance((x, y), m.from, m.to);
            if dist > HUMAN_OVERRIDE_CORRIDOR_PX && now >= m.grace_until {
                m.consecutive_outliers = m.consecutive_outliers.saturating_add(1);
                if m.consecutive_outliers >= REQUIRED_OVERRIDE_SAMPLES {
                    m.in_flight = false;
                    drop(m);
                    self.pause(PauseReason::UserMouseOverride);
                }
            } else {
                m.consecutive_outliers = 0;
            }
            return;
        }

        if now < m.grace_until {
            m.idle_anchor = Some((x, y));
            return;
        }

        match m.idle_anchor {
            None => {
                m.idle_anchor = Some((x, y));
            }
            Some((ax, ay)) => {
                let delta = ((x - ax).powi(2) + (y - ay).powi(2)).sqrt();
                if delta > IDLE_MOUSE_OVERRIDE_DELTA_PX {
                    drop(m);
                    self.pause(PauseReason::UserMouseOverride);
                }
            }
        }
    }

    pub fn evaluate_key_event(&self, key: Key, is_press: bool) {
        self.evaluate_key_event_at(key, is_press, Instant::now());
    }

    pub fn evaluate_key_event_at(&self, key: Key, is_press: bool, now: Instant) {
        let is_modifier_key = {
            let Ok(mut mods) = self.modifiers.lock() else {
                return;
            };
            mods.update(key, is_press)
        };

        if !is_press {
            return;
        }

        if key == Key::Escape {
            let _ = self.record_escape_tap(now);
            return;
        }

        if is_modifier_key
            || !self.is_pause_on_user_input()
            || self.is_aborted()
            || self.is_paused()
        {
            return;
        }

        if self.is_agent_typing_at(now) {
            return;
        }

        let is_ignored_chord = {
            let mods_guard = self.modifiers.lock().ok();
            let shortcut_guard = self.ignored_shortcut.lock().ok();
            match (mods_guard, shortcut_guard) {
                (Some(mods), Some(shortcut_opt)) => shortcut_opt
                    .as_ref()
                    .is_some_and(|shortcut| shortcut.matches(&mods, key)),
                _ => false,
            }
        };

        if is_ignored_chord {
            return;
        }

        self.pause(PauseReason::UserKeyboardOverride);
    }
}

fn parse_ignored_shortcut(raw: &str) -> Option<IgnoredShortcut> {
    let mut ctrl = false;
    let mut shift = false;
    let mut alt = false;
    let mut meta = false;
    let mut main_key: Option<Key> = None;

    for token in raw.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match token.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "shift" => shift = true,
            "alt" | "option" => alt = true,
            "meta" | "win" | "windows" | "cmd" | "command" | "super" => meta = true,
            other => {
                main_key = parse_rdev_key(other);
            }
        }
    }

    main_key.map(|key| IgnoredShortcut {
        ctrl,
        shift,
        alt,
        meta,
        key,
    })
}

fn parse_rdev_key(token: &str) -> Option<Key> {
    Some(match token {
        "space" | "spacebar" => Key::Space,
        "enter" | "return" => Key::Return,
        "tab" => Key::Tab,
        "backspace" | "bksp" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "esc" | "escape" => Key::Escape,
        "up" | "arrowup" => Key::UpArrow,
        "down" | "arrowdown" => Key::DownArrow,
        "left" | "arrowleft" => Key::LeftArrow,
        "right" | "arrowright" => Key::RightArrow,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" | "pgup" => Key::PageUp,
        "pagedown" | "pgdn" => Key::PageDown,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        "a" => Key::KeyA,
        "b" => Key::KeyB,
        "c" => Key::KeyC,
        "d" => Key::KeyD,
        "e" => Key::KeyE,
        "f" => Key::KeyF,
        "g" => Key::KeyG,
        "h" => Key::KeyH,
        "i" => Key::KeyI,
        "j" => Key::KeyJ,
        "k" => Key::KeyK,
        "l" => Key::KeyL,
        "m" => Key::KeyM,
        "n" => Key::KeyN,
        "o" => Key::KeyO,
        "p" => Key::KeyP,
        "q" => Key::KeyQ,
        "r" => Key::KeyR,
        "s" => Key::KeyS,
        "t" => Key::KeyT,
        "u" => Key::KeyU,
        "v" => Key::KeyV,
        "w" => Key::KeyW,
        "x" => Key::KeyX,
        "y" => Key::KeyY,
        "z" => Key::KeyZ,
        "0" => Key::Num0,
        "1" => Key::Num1,
        "2" => Key::Num2,
        "3" => Key::Num3,
        "4" => Key::Num4,
        "5" => Key::Num5,
        "6" => Key::Num6,
        "7" => Key::Num7,
        "8" => Key::Num8,
        "9" => Key::Num9,
        _ => return None,
    })
}

pub fn point_to_segment_distance(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= f64::EPSILON {
        return ((p.0 - a.0).powi(2) + (p.1 - a.1).powi(2)).sqrt();
    }
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len_sq).clamp(0.0, 1.0);
    let proj_x = a.0 + t * dx;
    let proj_y = a.1 + t * dy;
    ((p.0 - proj_x).powi(2) + (p.1 - proj_y).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::{point_to_segment_distance, AbortReason, KillSwitch, PauseReason};
    use rdev::Key;
    use std::time::{Duration, Instant};

    #[test]
    fn corridor_distance_allows_points_along_fast_trajectory() {
        let d_on_line = point_to_segment_distance((500.0, 500.0), (100.0, 100.0), (900.0, 900.0));
        assert!(d_on_line < 1.0);

        let d_off_line = point_to_segment_distance((500.0, 100.0), (100.0, 500.0), (900.0, 500.0));
        assert!((d_off_line - 400.0).abs() < 0.01);
    }

    #[test]
    fn killswitch_trigger_double_esc_and_fail_closed_latch_work() {
        let ks = KillSwitch::new();
        assert!(!ks.is_aborted());

        let t0 = Instant::now();
        assert!(!ks.record_escape_tap(t0));
        assert!(!ks.is_aborted());
        assert!(ks.record_escape_tap(t0 + Duration::from_millis(400)));
        assert!(ks.is_aborted());
        assert_eq!(ks.abort_reason(), Some(AbortReason::DoubleEsc));

        ks.reset();
        assert!(!ks.is_aborted());
        assert_eq!(ks.abort_reason(), None);

        // Slow double-Esc (>1s) must NOT trigger abort
        let t1 = Instant::now();
        assert!(!ks.record_escape_tap(t1));
        assert!(!ks.record_escape_tap(t1 + Duration::from_millis(1_150)));
        assert!(!ks.is_aborted());

        // Disabled double-Esc toggle ignores double-Esc
        ks.set_double_esc_enabled(false);
        assert!(!ks.record_escape_tap(t1 + Duration::from_millis(1_200)));
        assert!(!ks.record_escape_tap(t1 + Duration::from_millis(1_300)));
        assert!(!ks.is_aborted());

        // Fail-closed: once listener failure latches, reset() refuses to clear abort.
        ks.latch_listener_failure();
        assert!(ks.is_aborted());
        assert!(ks.ensure_healthy().is_err());
        ks.reset();
        assert!(ks.is_aborted());
        assert_eq!(ks.abort_reason(), Some(AbortReason::ListenerDied));
    }

    #[test]
    fn mouse_override_pauses_both_in_flight_and_idle_gt_24px_and_resumes_cleanly() {
        let ks = KillSwitch::new();
        ks.set_agent_running(true);
        let t0 = Instant::now();

        // 1. In-flight corridor exit after 220ms grace window requires 2 outlier samples
        ks.begin_agent_motion_at((100, 100), (500, 100), t0);
        ks.evaluate_mouse_move_at(300.0, 120.0, t0 + Duration::from_millis(250));
        assert!(!ks.is_paused());

        // First outlier outside 120px corridor
        ks.evaluate_mouse_move_at(300.0, 300.0, t0 + Duration::from_millis(260));
        assert!(!ks.is_paused());

        // Second outlier triggers soft pause
        ks.evaluate_mouse_move_at(300.0, 320.0, t0 + Duration::from_millis(270));
        assert!(ks.is_paused());
        assert_eq!(ks.pause_reason(), Some(PauseReason::UserMouseOverride));
        assert!(!ks.is_aborted());

        ks.resume();
        assert!(!ks.is_paused());
        assert_eq!(ks.pause_reason(), None);

        // 2. Idle / inter-step delta > 24px outside post-synthetic grace window
        let t1 = t0 + Duration::from_millis(600);
        ks.begin_agent_motion_at((100, 100), (400, 400), t1);
        ks.end_agent_motion_at(t1);

        // Inside 220ms grace window -> ignored
        ks.evaluate_mouse_move_at(450.0, 450.0, t1 + Duration::from_millis(100));
        assert!(!ks.is_paused());

        // Small jitter <= 24px outside grace window -> ignored
        ks.evaluate_mouse_move_at(460.0, 455.0, t1 + Duration::from_millis(300));
        assert!(!ks.is_paused());

        // Large manual move > 24px -> triggers pause
        ks.evaluate_mouse_move_at(500.0, 455.0, t1 + Duration::from_millis(320));
        assert!(ks.is_paused());
        assert_eq!(ks.pause_reason(), Some(PauseReason::UserMouseOverride));
    }

    #[test]
    fn keyboard_override_ignores_escape_modifiers_shortcut_and_agent_typing_grace() {
        let ks = KillSwitch::new();
        ks.set_agent_running(true);
        ks.set_ignored_shortcut("Ctrl+Shift+Space");
        let t0 = Instant::now();

        // Single Escape must NOT trigger keyboard override pause
        ks.evaluate_key_event_at(Key::Escape, true, t0);
        assert!(!ks.is_paused());

        // Standalone modifiers must NOT trigger pause
        ks.evaluate_key_event_at(Key::ControlLeft, true, t0 + Duration::from_millis(20));
        ks.evaluate_key_event_at(Key::ShiftLeft, true, t0 + Duration::from_millis(30));
        assert!(!ks.is_paused());

        // Active global shortcut chord Ctrl+Shift+Space must NOT trigger pause
        ks.evaluate_key_event_at(Key::Space, true, t0 + Duration::from_millis(40));
        assert!(!ks.is_paused());

        ks.evaluate_key_event_at(Key::Space, false, t0 + Duration::from_millis(50));
        ks.evaluate_key_event_at(Key::ShiftLeft, false, t0 + Duration::from_millis(60));
        ks.evaluate_key_event_at(Key::ControlLeft, false, t0 + Duration::from_millis(70));

        // Agent typing + 220ms grace window must NOT trigger pause
        ks.begin_agent_typing_at(t0 + Duration::from_millis(100));
        ks.evaluate_key_event_at(Key::KeyA, true, t0 + Duration::from_millis(120));
        ks.end_agent_typing_at(t0 + Duration::from_millis(150));
        ks.evaluate_key_event_at(Key::KeyB, true, t0 + Duration::from_millis(250));
        assert!(!ks.is_paused());

        // Physical key outside typing grace window -> triggers UserKeyboardOverride pause
        ks.evaluate_key_event_at(Key::KeyC, true, t0 + Duration::from_millis(500));
        assert!(ks.is_paused());
        assert_eq!(ks.pause_reason(), Some(PauseReason::UserKeyboardOverride));
        assert!(!ks.is_aborted());

        // Pause-on-user-input toggle false disables keyboard/mouse override pause
        ks.resume();
        ks.set_pause_on_user_input(false);
        ks.evaluate_key_event_at(Key::KeyD, true, t0 + Duration::from_millis(600));
        assert!(!ks.is_paused());
    }
}
