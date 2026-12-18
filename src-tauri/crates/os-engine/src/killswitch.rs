use rdev::{listen, Event, EventType, Key};
use serde::Serialize;
use std::sync::{
    atomic::{AtomicBool, AtomicI32, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

const DOUBLE_ESC_WINDOW_MS: u64 = 1000;
const HUMAN_OVERRIDE_PX: f64 = 35.0;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KillReason {
    DoubleEsc,
    HumanMouseOverride,
    ManualStop,
}

struct KillSwitchInner {
    aborted: AtomicBool,
    agent_active: AtomicBool,
    expected_x: AtomicI32,
    expected_y: AtomicI32,
    has_expected_pos: AtomicBool,
}

#[derive(Clone)]
pub struct KillSwitch {
    inner: Arc<KillSwitchInner>,
}

impl Default for KillSwitch {
    fn default() -> Self {
        Self::new()
    }
}

impl KillSwitch {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(KillSwitchInner {
                aborted: AtomicBool::new(false),
                agent_active: AtomicBool::new(false),
                expected_x: AtomicI32::new(0),
                expected_y: AtomicI32::new(0),
                has_expected_pos: AtomicBool::new(false),
            }),
        }
    }

    /// Call before starting a new autonomous run.
    pub fn reset(&self) {
        self.inner.aborted.store(false, Ordering::SeqCst);
    }

    /// Immediately halts any running actuator loop.
    pub fn trigger_abort(&self) {
        self.inner.aborted.store(true, Ordering::SeqCst);
        self.inner.agent_active.store(false, Ordering::SeqCst);
        self.inner.has_expected_pos.store(false, Ordering::SeqCst);
    }

    pub fn is_aborted(&self) -> bool {
        self.inner.aborted.load(Ordering::SeqCst)
    }

    pub fn set_agent_active(&self, active: bool) {
        self.inner.agent_active.store(active, Ordering::SeqCst);
        if !active {
            self.inner.has_expected_pos.store(false, Ordering::SeqCst);
        }
    }

    pub fn is_agent_active(&self) -> bool {
        self.inner.agent_active.load(Ordering::SeqCst)
    }

    /// Records the cursor position Airnxy is about to move to so synthetic
    /// movement doesn't trigger the human-override detector.
    pub fn set_expected_cursor(&self, x: i32, y: i32) {
        self.inner.expected_x.store(x, Ordering::SeqCst);
        self.inner.expected_y.store(y, Ordering::SeqCst);
        self.inner.has_expected_pos.store(true, Ordering::SeqCst);
    }

    /// Spawns the global Windows/macOS input hook on a background OS thread.
    pub fn spawn_listener<F>(&self, on_trigger: F)
    where
        F: Fn(KillReason) + Send + 'static,
    {
        let ks = self.clone();

        std::thread::spawn(move || {
            let mut last_esc: Option<Instant> = None;

            let callback = move |event: Event| match event.event_type {
                EventType::KeyPress(Key::Escape) => {
                    let now = Instant::now();
                    if let Some(prev) = last_esc {
                        if now.duration_since(prev) <= Duration::from_millis(DOUBLE_ESC_WINDOW_MS) {
                            last_esc = None;
                            ks.trigger_abort();
                            on_trigger(KillReason::DoubleEsc);
                            return;
                        }
                    }
                    last_esc = Some(now);
                }
                EventType::MouseMove { x, y } => {
                    if ks.is_agent_active()
                        && ks.inner.has_expected_pos.load(Ordering::SeqCst)
                        && !ks.is_aborted()
                    {
                        let ex = ks.inner.expected_x.load(Ordering::SeqCst) as f64;
                        let ey = ks.inner.expected_y.load(Ordering::SeqCst) as f64;
                        let dist = ((x - ex).powi(2) + (y - ey).powi(2)).sqrt();

                        if dist > HUMAN_OVERRIDE_PX {
                            ks.trigger_abort();
                            on_trigger(KillReason::HumanMouseOverride);
                        }
                    }
                }
                _ => {}
            };

            if let Err(err) = listen(callback) {
                eprintln!("[os-engine] rdev global listener error: {err:?}");
            }
        });
    }
}
