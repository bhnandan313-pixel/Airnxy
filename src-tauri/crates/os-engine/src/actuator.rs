use crate::killswitch::KillSwitch;
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use serde::{Deserialize, Serialize};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MouseSpeed {
    Slow,
    #[default]
    Normal,
    Fast,
}

impl MouseSpeed {
    fn duration_ms(self) -> u64 {
        match self {
            Self::Slow => 650,
            Self::Normal => 320,
            Self::Fast => 140,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClickButton {
    Left,
    Right,
    Middle,
}

impl From<ClickButton> for Button {
    fn from(b: ClickButton) -> Self {
        match b {
            ClickButton::Left => Button::Left,
            ClickButton::Right => Button::Right,
            ClickButton::Middle => Button::Middle,
        }
    }
}

/// Ensures `agent_active` always resets to false even if an error or abort returns early.
struct ActiveGuard<'a>(&'a KillSwitch);
impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.set_agent_active(false);
    }
}

struct ModifierGuard<'a> {
    enigo: &'a mut Enigo,
    pressed: Vec<Key>,
}

impl Drop for ModifierGuard<'_> {
    fn drop(&mut self) {
        for &key in self.pressed.iter().rev() {
            let _ = self.enigo.key(key, Direction::Release);
        }
    }
}

pub struct Actuator {
    kill_switch: KillSwitch,
}

impl Actuator {
    pub fn new(kill_switch: KillSwitch) -> Self {
        Self { kill_switch }
    }

    fn new_enigo() -> Result<Enigo, String> {
        Enigo::new(&Settings::default()).map_err(|e| format!("Failed to init Enigo: {e}"))
    }

    fn check_abort(&self) -> Result<(), String> {
        if self.kill_switch.is_aborted() {
            Err("Action aborted by kill switch".to_string())
        } else {
            Ok(())
        }
    }

    /// Moves the cursor smoothly along an eased cubic Bezier curve to `(target_x, target_y)`.
    pub fn move_mouse_smooth<F>(
        &self,
        target_x: i32,
        target_y: i32,
        speed: MouseSpeed,
        mut on_step: F,
    ) -> Result<(), String>
    where
        F: FnMut(i32, i32),
    {
        self.check_abort()?;
        let mut enigo = Self::new_enigo()?;

        let (start_x, start_y) = enigo
            .location()
            .map_err(|e| format!("Failed to read cursor location: {e}"))?;

        // Prime expected position BEFORE arming human-override detection
        self.kill_switch.set_expected_cursor(start_x, start_y);
        self.kill_switch.set_agent_active(true);
        let _guard = ActiveGuard(&self.kill_switch);

        let x0 = start_x as f64;
        let y0 = start_y as f64;
        let x3 = target_x as f64;
        let y3 = target_y as f64;

        let dx = x3 - x0;
        let dy = y3 - y0;
        let dist = (dx * dx + dy * dy).sqrt();

        if dist < 2.0 {
            return Ok(());
        }

        // Subtle perpendicular bow so cursor movement feels natural
        let arc_offset = (dist * 0.08).clamp(12.0, 55.0);
        let nx = -dy / dist;
        let ny = dx / dist;

        let x1 = x0 + dx * 0.30 + nx * arc_offset;
        let y1 = y0 + dy * 0.30 + ny * arc_offset;
        let x2 = x0 + dx * 0.72 + nx * (arc_offset * 0.5);
        let y2 = y0 + dy * 0.72 + ny * (arc_offset * 0.5);

        let total_ms = speed.duration_ms();
        let steps = (total_ms / 8).max(12); // ~125 Hz smooth steps
        let step_delay = Duration::from_millis(total_ms / steps);

        for i in 1..=steps {
            self.check_abort()?;

            let raw_t = i as f64 / steps as f64;
            // Smoothstep ease-in-out
            let t = raw_t * raw_t * (3.0 - 2.0 * raw_t);
            let omt = 1.0 - t;

            let bx = omt.powi(3) * x0
                + 3.0 * omt.powi(2) * t * x1
                + 3.0 * omt * t.powi(2) * x2
                + t.powi(3) * x3;
            let by = omt.powi(3) * y0
                + 3.0 * omt.powi(2) * t * y1
                + 3.0 * omt * t.powi(2) * y2
                + t.powi(3) * y3;

            let px = bx.round() as i32;
            let py = by.round() as i32;

            self.kill_switch.set_expected_cursor(px, py);
            enigo
                .move_mouse(px, py, Coordinate::Abs)
                .map_err(|e| format!("move_mouse failed: {e}"))?;

            on_step(px, py);
            thread::sleep(step_delay);
        }

        Ok(())
    }

    pub fn click_at<F>(
        &self,
        x: i32,
        y: i32,
        button: ClickButton,
        double_click: bool,
        speed: MouseSpeed,
        on_step: F,
    ) -> Result<(), String>
    where
        F: FnMut(i32, i32),
    {
        self.move_mouse_smooth(x, y, speed, on_step)?;
        self.check_abort()?;

        let mut enigo = Self::new_enigo()?;
        let btn: Button = button.into();
        enigo
            .button(btn, Direction::Click)
            .map_err(|e| format!("click failed: {e}"))?;

        if double_click {
            thread::sleep(Duration::from_millis(70));
            self.check_abort()?;
            enigo
                .button(btn, Direction::Click)
                .map_err(|e| format!("double_click failed: {e}"))?;
        }

        Ok(())
    }

    pub fn type_text(&self, text: &str, press_enter: bool) -> Result<(), String> {
        self.check_abort()?;
        let mut enigo = Self::new_enigo()?;
        enigo
            .text(text)
            .map_err(|e| format!("type_text failed: {e}"))?;

        if press_enter {
            self.check_abort()?;
            enigo
                .key(Key::Return, Direction::Click)
                .map_err(|e| format!("enter key failed: {e}"))?;
        }
        Ok(())
    }

    pub fn press_hotkey(&self, keys: &[String]) -> Result<(), String> {
        self.check_abort()?;
        if keys.is_empty() {
            return Ok(());
        }

        let parsed: Vec<Key> = keys
            .iter()
            .map(|k| parse_key(k))
            .collect::<Result<Vec<_>, _>>()?;

        let mut enigo = Self::new_enigo()?;
        let (mods, trigger) = parsed.split_at(parsed.len() - 1);

        let mut guard = ModifierGuard {
            enigo: &mut enigo,
            pressed: Vec::with_capacity(mods.len()),
        };

        for &m in mods {
            self.check_abort()?;
            guard
                .enigo
                .key(m, Direction::Press)
                .map_err(|e| format!("hotkey press failed: {e}"))?;
            guard.pressed.push(m);
        }

        self.check_abort()?;
        guard
            .enigo
            .key(trigger[0], Direction::Click)
            .map_err(|e| format!("hotkey trigger click failed: {e}"))
    }

    pub fn scroll(&self, delta_y: i32) -> Result<(), String> {
        self.check_abort()?;
        let mut enigo = Self::new_enigo()?;
        enigo
            .scroll(delta_y, Axis::Vertical)
            .map_err(|e| format!("scroll failed: {e}"))
    }
}

pub fn parse_key(raw: &str) -> Result<Key, String> {
    match raw.trim().to_lowercase().as_str() {
        "ctrl" | "control" => Ok(Key::Control),
        "shift" => Ok(Key::Shift),
        "alt" | "option" => Ok(Key::Alt),
        "win" | "meta" | "cmd" | "super" => Ok(Key::Meta),
        "enter" | "return" => Ok(Key::Return),
        "esc" | "escape" => Ok(Key::Escape),
        "tab" => Ok(Key::Tab),
        "backspace" => Ok(Key::Backspace),
        "delete" | "del" => Ok(Key::Delete),
        "space" => Ok(Key::Space),
        "up" | "arrowup" => Ok(Key::UpArrow),
        "down" | "arrowdown" => Ok(Key::DownArrow),
        "left" | "arrowleft" => Ok(Key::LeftArrow),
        "right" | "arrowright" => Ok(Key::RightArrow),
        "home" => Ok(Key::Home),
        "end" => Ok(Key::End),
        "pageup" | "pgup" => Ok(Key::PageUp),
        "pagedown" | "pgdn" => Ok(Key::PageDown),
        "capslock" => Ok(Key::CapsLock),
        "f1" => Ok(Key::F1),
        "f2" => Ok(Key::F2),
        "f3" => Ok(Key::F3),
        "f4" => Ok(Key::F4),
        "f5" => Ok(Key::F5),
        "f6" => Ok(Key::F6),
        "f7" => Ok(Key::F7),
        "f8" => Ok(Key::F8),
        "f9" => Ok(Key::F9),
        "f10" => Ok(Key::F10),
        "f11" => Ok(Key::F11),
        "f12" => Ok(Key::F12),
        single if single.chars().count() == 1 => Ok(Key::Unicode(single.chars().next().unwrap())),
        other => Err(format!("Unsupported hotkey token: '{other}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::parse_key;
    use enigo::Key;

    #[test]
    fn parses_navigation_and_function_keys() {
        assert!(matches!(parse_key("home"), Ok(Key::Home)));
        assert!(matches!(parse_key("PageUp"), Ok(Key::PageUp)));
        assert!(matches!(parse_key("arrowleft"), Ok(Key::LeftArrow)));
        assert!(matches!(parse_key("f12"), Ok(Key::F12)));
        assert!(matches!(parse_key("capslock"), Ok(Key::CapsLock)));
        assert!(parse_key("f13").is_err());
    }
}
