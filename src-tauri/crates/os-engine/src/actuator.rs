use crate::killswitch::KillSwitch;
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseSpeed {
    Slow,
    Normal,
    Fast,
}

impl Default for MouseSpeed {
    fn default() -> Self {
        Self::Normal
    }
}

impl MouseSpeed {
    fn step_count(self) -> usize {
        match self {
            Self::Slow => 28,
            Self::Normal => 18,
            Self::Fast => 10,
        }
    }

    fn step_delay(self) -> Duration {
        match self {
            Self::Slow => Duration::from_millis(14),
            Self::Normal => Duration::from_millis(9),
            Self::Fast => Duration::from_millis(6),
        }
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
            speed: Mutex::new(MouseSpeed::Normal),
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

    fn ensure_not_aborted(&self) -> Result<(), String> {
        if self.killswitch.is_aborted() {
            let reason = self
                .killswitch
                .abort_reason()
                .map(|r| r.description().to_string())
                .unwrap_or_else(|| "Action aborted by kill switch".to_string());
            return Err(reason);
        }
        Ok(())
    }

    fn new_enigo() -> Result<Enigo, String> {
        Enigo::new(&Settings::default()).map_err(|e| format!("Failed initializing input driver: {e}"))
    }

    pub fn move_mouse_smooth<F>(&self, target_x: i32, target_y: i32, mut on_step: F) -> Result<(), String>
    where
        F: FnMut(i32, i32),
    {
        self.ensure_not_aborted()?;
        let mut enigo = Self::new_enigo()?;

        let start = enigo
            .location()
            .ok()
            .or_else(|| self.last_pos.lock().ok().map(|p| *p))
            .unwrap_or((target_x, target_y));

        let speed = self.speed();
        let steps = speed.step_count().max(1);
        let delay = speed.step_delay();

        self.killswitch.begin_agent_motion(start, (target_x, target_y));

        let result = (|| -> Result<(), String> {
            for i in 1..=steps {
                self.ensure_not_aborted()?;
                let t = i as f64 / steps as f64;
                // Smooth ease-in-out cubic curve
                let eased = if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                };
                let px = (start.0 as f64 + (target_x - start.0) as f64 * eased).round() as i32;
                let py = (start.1 as f64 + (target_y - start.1) as f64 * eased).round() as i32;

                enigo
                    .move_mouse(px, py, Coordinate::Abs)
                    .map_err(|e| format!("Mouse move failed: {e}"))?;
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

    pub fn click<F>(&self, x: i32, y: i32, button: Button, on_step: F) -> Result<(), String>
    where
        F: FnMut(i32, i32),
    {
        self.move_mouse_smooth(x, y, on_step)?;
        self.ensure_not_aborted()?;
        let mut enigo = Self::new_enigo()?;
        enigo
            .button(button, Direction::Click)
            .map_err(|e| format!("Mouse click failed: {e}"))
    }

    pub fn double_click<F>(&self, x: i32, y: i32, on_step: F) -> Result<(), String>
    where
        F: FnMut(i32, i32),
    {
        self.move_mouse_smooth(x, y, on_step)?;
        self.ensure_not_aborted()?;
        let mut enigo = Self::new_enigo()?;
        enigo
            .button(Button::Left, Direction::Click)
            .map_err(|e| format!("Double-click (1) failed: {e}"))?;
        thread::sleep(Duration::from_millis(65));
        self.ensure_not_aborted()?;
        enigo
            .button(Button::Left, Direction::Click)
            .map_err(|e| format!("Double-click (2) failed: {e}"))
    }

    pub fn scroll(&self, clicks: i32) -> Result<(), String> {
        self.ensure_not_aborted()?;
        let mut enigo = Self::new_enigo()?;
        enigo
            .scroll(clicks, Axis::Vertical)
            .map_err(|e| format!("Mouse scroll failed: {e}"))
    }

    pub fn type_text(&self, text: &str) -> Result<(), String> {
        self.ensure_not_aborted()?;
        let mut enigo = Self::new_enigo()?;
        enigo
            .text(text)
            .map_err(|e| format!("Typing text failed: {e}"))
    }

    pub fn press_hotkey(&self, keys: &[String]) -> Result<(), String> {
        self.ensure_not_aborted()?;
        if keys.is_empty() {
            return Err("Hotkey list cannot be empty".to_string());
        }

        let parsed: Vec<Key> = keys
            .iter()
            .map(|raw| parse_key(raw))
            .collect::<Result<Vec<_>, _>>()?;

        let mut enigo = Self::new_enigo()?;
        for &k in &parsed {
            enigo
                .key(k, Direction::Press)
                .map_err(|e| format!("Failed pressing key {k:?}: {e}"))?;
        }
        thread::sleep(Duration::from_millis(35));
        for &k in parsed.iter().rev() {
            let _ = enigo.key(k, Direction::Release);
        }
        Ok(())
    }
}

pub fn parse_key(raw: &str) -> Result<Key, String> {
    let lower = raw.trim().to_ascii_lowercase();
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
    use super::parse_key;
    use enigo::Key;

    #[test]
    fn parses_key_aliases_and_unicode() {
        assert_eq!(parse_key("Control").unwrap(), Key::Control);
        assert_eq!(parse_key("return").unwrap(), Key::Return);
        assert_eq!(parse_key("del").unwrap(), Key::Delete);
        assert_eq!(parse_key("c").unwrap(), Key::Unicode('c'));
        assert!(parse_key("nonexistent_key").is_err());
    }
}