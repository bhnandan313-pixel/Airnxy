use crate::killswitch::{KillSwitch, PauseReason};
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseSpeed {
    #[serde(alias = "slow")]
    Deliberate,
    #[default]
    #[serde(alias = "normal")]
    Default,
    Fast,
}

impl MouseSpeed {
    fn step_count(self) -> usize {
        match self {
            Self::Deliberate => 32,
            Self::Default => 18,
            Self::Fast => 10,
        }
    }

    fn step_delay(self) -> Duration {
        match self {
            Self::Deliberate => Duration::from_millis(18),
            Self::Default => Duration::from_millis(9),
            Self::Fast => Duration::from_millis(5),
        }
    }

    pub fn inter_action_delay(self) -> Duration {
        match self {
            Self::Deliberate => Duration::from_millis(450),
            Self::Default => Duration::from_millis(150),
            Self::Fast => Duration::from_millis(30),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActuatorError {
    Paused(PauseReason),
    Aborted(String),
    Failed(String),
}

impl fmt::Display for ActuatorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Paused(reason) => write!(f, "{}", reason.description()),
            Self::Aborted(msg) | Self::Failed(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for ActuatorError {}

/// RAII guard ensuring every pressed hotkey/modifier is released in reverse order
/// even if a subsequent key press fails or the kill switch aborts/pauses mid-chord.
struct ModifierGuard<'a> {
    enigo: &'a mut Enigo,
    pressed: Vec<Key>,
}

impl<'a> ModifierGuard<'a> {
    fn new(enigo: &'a mut Enigo) -> Self {
        Self {
            enigo,
            pressed: Vec::new(),
        }
    }

    fn press(&mut self, key: Key) -> Result<(), ActuatorError> {
        self.enigo
            .key(key, Direction::Press)
            .map_err(|e| ActuatorError::Failed(format!("Failed pressing key {key:?}: {e}")))?;
        self.pressed.push(key);
        Ok(())
    }
}

impl Drop for ModifierGuard<'_> {
    fn drop(&mut self) {
        for &key in self.pressed.iter().rev() {
            let _ = self.enigo.key(key, Direction::Release);
        }
    }
}

/// RAII guard ensuring `end_agent_typing()` is always paired with `begin_agent_typing()`.
struct TypingGuard<'a>(&'a KillSwitch);

impl<'a> TypingGuard<'a> {
    fn new(ks: &'a KillSwitch) -> Self {
        ks.begin_agent_typing();
        Self(ks)
    }
}

impl Drop for TypingGuard<'_> {
    fn drop(&mut self) {
        self.0.end_agent_typing();
    }
}

pub struct Actuator {
    killswitch: Arc<KillSwitch>,
    speed: Mutex<MouseSpeed>,
    last_pos: Mutex<(i32, i32)>,
}

impl Actuator {
    pub fn new(killswitch: Arc<KillSwitch>) -> Self {
        Self {
            killswitch,
            speed: Mutex::new(MouseSpeed::Default),
            last_pos: Mutex::new((640, 360)),
        }
    }

    pub fn set_speed(&self, speed: MouseSpeed) {
        if let Ok(mut guard) = self.speed.lock() {
            *guard = speed;
        }
    }

    pub fn speed(&self) -> MouseSpeed {
        self.speed.lock().map(|g| *g).unwrap_or_default()
    }

    fn ensure_ready(&self) -> Result<(), ActuatorError> {
        if self.killswitch.is_aborted() {
            let reason = self
                .killswitch
                .abort_reason()
                .map(|r| r.description().to_string())
                .unwrap_or_else(|| "Action aborted by kill switch".to_string());
            return Err(ActuatorError::Aborted(reason));
        }
        if self.killswitch.is_paused() {
            let reason = self
                .killswitch
                .pause_reason()
                .unwrap_or(PauseReason::ManualPause);
            return Err(ActuatorError::Paused(reason));
        }
        Ok(())
    }

    fn new_enigo() -> Result<Enigo, ActuatorError> {
        Enigo::new(&Settings::default())
            .map_err(|e| ActuatorError::Failed(format!("Failed initializing input driver: {e}")))
    }

    pub fn move_mouse_smooth<F>(
        &self,
        target_x: i32,
        target_y: i32,
        mut on_step: F,
    ) -> Result<(), ActuatorError>
    where
        F: FnMut(i32, i32),
    {
        self.ensure_ready()?;
        let mut enigo = Self::new_enigo()?;

        let start = enigo
            .location()
            .ok()
            .or_else(|| self.last_pos.lock().ok().map(|p| *p))
            .unwrap_or((target_x, target_y));

        let speed = self.speed();
        let steps = speed.step_count().max(1);
        let delay = speed.step_delay();

        self.killswitch
            .begin_agent_motion(start, (target_x, target_y));

        // Cubic Bézier control point with subtle arc for human-like cursor motion
        let dx = (target_x - start.0) as f64;
        let dy = (target_y - start.1) as f64;
        let arc_offset = (dx.hypot(dy) * 0.08).min(42.0);
        let ctrl1 = (
            start.0 as f64 + dx * 0.33,
            start.1 as f64 + dy * 0.33 - arc_offset * 0.5,
        );
        let ctrl2 = (
            start.0 as f64 + dx * 0.68,
            start.1 as f64 + dy * 0.68 - arc_offset * 0.25,
        );

        let result = (|| -> Result<(), ActuatorError> {
            for i in 1..=steps {
                self.ensure_ready()?;
                let raw_t = i as f64 / steps as f64;
                let t = if raw_t < 0.5 {
                    4.0 * raw_t * raw_t * raw_t
                } else {
                    1.0 - (-2.0 * raw_t + 2.0).powi(3) / 2.0
                };
                let inv = 1.0 - t;
                let bx = inv.powi(3) * start.0 as f64
                    + 3.0 * inv.powi(2) * t * ctrl1.0
                    + 3.0 * inv * t.powi(2) * ctrl2.0
                    + t.powi(3) * target_x as f64;
                let by = inv.powi(3) * start.1 as f64
                    + 3.0 * inv.powi(2) * t * ctrl1.1
                    + 3.0 * inv * t.powi(2) * ctrl2.1
                    + t.powi(3) * target_y as f64;

                let px = bx.round() as i32;
                let py = by.round() as i32;

                enigo
                    .move_mouse(px, py, Coordinate::Abs)
                    .map_err(|e| ActuatorError::Failed(format!("Mouse move failed: {e}")))?;
                on_step(px, py);
                thread::sleep(delay);
            }
            if let Ok(mut guard) = self.last_pos.lock() {
                *guard = (target_x, target_y);
            }
            Ok(())
        })();

        self.killswitch.end_agent_motion();
        result
    }

    pub fn click<F>(&self, x: i32, y: i32, button: Button, on_step: F) -> Result<(), ActuatorError>
    where
        F: FnMut(i32, i32),
    {
        self.move_mouse_smooth(x, y, on_step)?;
        self.ensure_ready()?;
        let mut enigo = Self::new_enigo()?;
        enigo
            .button(button, Direction::Click)
            .map_err(|e| ActuatorError::Failed(format!("Mouse click failed: {e}")))
    }

    pub fn double_click<F>(&self, x: i32, y: i32, on_step: F) -> Result<(), ActuatorError>
    where
        F: FnMut(i32, i32),
    {
        self.move_mouse_smooth(x, y, on_step)?;
        self.ensure_ready()?;
        let mut enigo = Self::new_enigo()?;
        enigo
            .button(Button::Left, Direction::Click)
            .map_err(|e| ActuatorError::Failed(format!("Double-click (1) failed: {e}")))?;
        thread::sleep(Duration::from_millis(65));
        self.ensure_ready()?;
        enigo
            .button(Button::Left, Direction::Click)
            .map_err(|e| ActuatorError::Failed(format!("Double-click (2) failed: {e}")))
    }

    pub fn scroll(&self, clicks: i32) -> Result<(), ActuatorError> {
        self.ensure_ready()?;
        let mut enigo = Self::new_enigo()?;
        enigo
            .scroll(clicks, Axis::Vertical)
            .map_err(|e| ActuatorError::Failed(format!("Mouse scroll failed: {e}")))
    }

    pub fn type_text(&self, text: &str) -> Result<(), ActuatorError> {
        self.ensure_ready()?;
        let _typing = TypingGuard::new(&self.killswitch);
        let mut enigo = Self::new_enigo()?;
        enigo
            .text(text)
            .map_err(|e| ActuatorError::Failed(format!("Typing text failed: {e}")))
    }

    pub fn press_hotkey(&self, keys: &[String]) -> Result<(), ActuatorError> {
        self.ensure_ready()?;
        if keys.is_empty() {
            return Err(ActuatorError::Failed(
                "Hotkey list cannot be empty".to_string(),
            ));
        }

        let parsed: Vec<Key> = keys
            .iter()
            .map(|raw| parse_key(raw).map_err(ActuatorError::Failed))
            .collect::<Result<Vec<_>, _>>()?;

        let _typing = TypingGuard::new(&self.killswitch);
        let mut enigo = Self::new_enigo()?;
        let mut guard = ModifierGuard::new(&mut enigo);
        for &k in &parsed {
            self.ensure_ready()?;
            guard.press(k)?;
        }
        thread::sleep(Duration::from_millis(35));
        drop(guard);
        Ok(())
    }
}

pub fn parse_key(raw: &str) -> Result<Key, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Key token cannot be empty".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    let key = match lower.as_str() {
        "ctrl" | "control" => Key::Control,
        "shift" => Key::Shift,
        "alt" | "option" => Key::Alt,
        "meta" | "win" | "windows" | "cmd" | "command" | "super" => Key::Meta,
        "enter" | "return" => Key::Return,
        "esc" | "escape" => Key::Escape,
        "tab" => Key::Tab,
        "backspace" | "bksp" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "space" | "spacebar" => Key::Space,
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
        other => {
            let mut chars = other.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) => Key::Unicode(ch),
                _ => return Err(format!("Unsupported key name: '{raw}'")),
            }
        }
    };
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::{parse_key, Actuator, ActuatorError, MouseSpeed};
    use crate::killswitch::{AbortReason, KillSwitch, PauseReason};
    use enigo::{Button, Key};
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn parses_key_aliases_function_keys_and_rejects_malformed_tokens() {
        assert_eq!(parse_key("Control").unwrap(), Key::Control);
        assert_eq!(parse_key("return").unwrap(), Key::Return);
        assert_eq!(parse_key("del").unwrap(), Key::Delete);
        assert_eq!(parse_key("F12").unwrap(), Key::F12);
        assert_eq!(parse_key("PageDown").unwrap(), Key::PageDown);
        assert_eq!(parse_key("c").unwrap(), Key::Unicode('c'));
        assert!(parse_key("   ").is_err());
        assert!(parse_key("nonexistent_key").is_err());
    }

    #[test]
    fn mouse_speed_inter_action_delays_and_step_profiles_match_spec() {
        assert_eq!(
            MouseSpeed::Deliberate.inter_action_delay(),
            Duration::from_millis(450)
        );
        assert_eq!(
            MouseSpeed::Default.inter_action_delay(),
            Duration::from_millis(150)
        );
        assert_eq!(
            MouseSpeed::Fast.inter_action_delay(),
            Duration::from_millis(30)
        );
        assert_eq!(MouseSpeed::Deliberate.step_count(), 32);
        assert_eq!(MouseSpeed::Default.step_count(), 18);
        assert_eq!(MouseSpeed::Fast.step_count(), 10);
        assert_eq!(
            MouseSpeed::Deliberate.step_delay(),
            Duration::from_millis(18)
        );
        assert_eq!(MouseSpeed::Default.step_delay(), Duration::from_millis(9));
        assert_eq!(MouseSpeed::Fast.step_delay(), Duration::from_millis(5));
    }

    #[test]
    fn aborts_and_pauses_distinctly_when_killswitch_changes_state() {
        let ks = Arc::new(KillSwitch::new());
        let actuator = Actuator::new(Arc::clone(&ks));

        ks.pause(PauseReason::UserMouseOverride);
        assert_eq!(
            actuator.click(200, 200, Button::Left, |_, _| {}),
            Err(ActuatorError::Paused(PauseReason::UserMouseOverride))
        );
        assert_eq!(
            actuator.type_text("hello"),
            Err(ActuatorError::Paused(PauseReason::UserMouseOverride))
        );

        ks.resume();
        ks.trigger(AbortReason::EscapeKey);

        assert!(matches!(
            actuator.click(200, 200, Button::Left, |_, _| {}),
            Err(ActuatorError::Aborted(_))
        ));
        assert!(matches!(
            actuator.type_text("hello"),
            Err(ActuatorError::Aborted(_))
        ));
        assert!(matches!(
            actuator.press_hotkey(&["ctrl".into(), "c".into()]),
            Err(ActuatorError::Aborted(_))
        ));
    }
}
