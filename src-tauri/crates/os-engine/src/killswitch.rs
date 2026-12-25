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
/// Grace window after an automated move finishes so queued synthetic events are ignored.
const SYNTHETIC_GRACE_MS: u64 = 220;
/// Require 2 consecutive out-of-corridor moves before declaring a human override.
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

#[derive(Debug, Clone)]
struct MotionCorridor {
    from: (f64, f64),
    to: (f64, f64),
    in_flight: bool,
    grace_until: Instant,
    consecutive_outliers: u8,
}

impl Default for MotionCorridor {
    fn default() -> Self {
        Self {
            from: (0.0, 0.0),
            to: (0.0, 0.0),
            in_flight: false,
            grace_until: Instant::now(),
            consecutive_outliers: 0,
        }
    }
}

pub struct KillSwitch {
    aborted: AtomicBool,
    agent_running: AtomicBool,
    listener_started: AtomicBool,
    listener_failed: AtomicBool,
    reason: Mutex<Option<AbortReason>>,
    motion: Mutex<MotionCorridor>,
    last_esc_at: Mutex<Option<Instant>>,
    dispatch_tx: Mutex<Option<mpsc::SyncSender<AbortReason>>>,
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
            agent_running: AtomicBool::new(false),
            listener_started: AtomicBool::new(false),
            listener_failed: AtomicBool::new(false),
            reason: Mutex::new(None),
            motion: Mutex::new(MotionCorridor::default()),
            last_esc_at: Mutex::new(None),
            dispatch_tx: Mutex::new(None),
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

    pub fn set_agent_running(&self, running: bool) {
        self.agent_running.store(running, Ordering::SeqCst);
        if !running {
            if let Ok(mut m) = self.motion.lock() {
                m.in_flight = false;
                m.consecutive_outliers = 0;
            }
            if let Ok(mut esc) = self.last_esc_at.lock() {
                *esc = None;
            }
        }
    }

    /// Resets the abort state unless `listener_failed` has latched (fail-closed).
    pub fn reset(&self) {
        if self.is_listener_failed() {
            return;
        }
        self.aborted.store(false, Ordering::SeqCst);
        if let Ok(mut r) = self.reason.lock() {
            *r = None;
        }
        if let Ok(mut m) = self.motion.lock() {
            m.in_flight = false;
            m.consecutive_outliers = 0;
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

    pub fn begin_agent_motion(&self, from: (i32, i32), to: (i32, i32)) {
        if let Ok(mut m) = self.motion.lock() {
            m.from = (from.0 as f64, from.1 as f64);
            m.to = (to.0 as f64, to.1 as f64);
            m.in_flight = true;
            m.grace_until = Instant::now() + Duration::from_millis(SYNTHETIC_GRACE_MS);
            m.consecutive_outliers = 0;
        }
    }

    pub fn end_agent_motion(&self) {
        if let Ok(mut m) = self.motion.lock() {
            m.in_flight = false;
            m.grace_until = Instant::now() + Duration::from_millis(SYNTHETIC_GRACE_MS);
            m.consecutive_outliers = 0;
        }
    }

    pub fn trigger(&self, reason: AbortReason) {
        if self
            .aborted
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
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
                        match event.event_type {
                            EventType::KeyPress(Key::Escape) => {
                                let _ = ks_for_hook.record_escape_tap(Instant::now());
                            }
                            EventType::MouseMove { x, y } => {
                                ks_for_hook.evaluate_mouse_move(x, y);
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

    fn evaluate_mouse_move(&self, x: f64, y: f64) {
        let Ok(mut m) = self.motion.lock() else {
            return;
        };

        if !m.in_flight {
            return;
        }

        let dist = point_to_segment_distance((x, y), m.from, m.to);
        if dist > HUMAN_OVERRIDE_CORRIDOR_PX && Instant::now() >= m.grace_until {
            m.consecutive_outliers = m.consecutive_outliers.saturating_add(1);
            if m.consecutive_outliers >= REQUIRED_OVERRIDE_SAMPLES {
                m.in_flight = false;
                drop(m);
                self.trigger(AbortReason::HumanMouseOverride);
            }
        } else {
            m.consecutive_outliers = 0;
        }
    }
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
    use super::{point_to_segment_distance, AbortReason, KillSwitch};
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

        // Fail-closed: once listener failure latches, reset() refuses to clear abort.
        ks.latch_listener_failure();
        assert!(ks.is_aborted());
        assert!(ks.ensure_healthy().is_err());
        ks.reset();
        assert!(ks.is_aborted());
        assert_eq!(ks.abort_reason(), Some(AbortReason::ListenerDied));
    }
}
