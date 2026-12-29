//! Input through the EI protocol, spoken over a connection from the portal.

use super::{lock::LockState, system};
use crate::{
    Button, Error, Key, Point, Rect, Result, Size,
    key::{key_code, track},
};
use reis::{
    ei::{self, button::ButtonState, keyboard::KeyState},
    event::{Connection, Device, DeviceCapability, EiEvent},
};
use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// The protocol counts one wheel step as 120 units.
const WHEEL_STEP: i32 = 120;

/// Apps receive text and key presses through separate channels, and text sent
/// right after a key press can arrive first. On KDE the first key press after a
/// window gets the focus took up to 85 ms to arrive.
const TEXT_DELAY: Duration = Duration::from_millis(120);

/// The protocol's limit for one piece of text. KWin drops longer ones silently.
const MAX_TEXT_BYTES: usize = 254;

pub struct Input {
    locked: LockState,
    connection: Connection,
    started: Instant,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    closed: bool,
    sequence: u32,
    pointer: Option<Device>,
    keyboard: Option<Device>,
    text: Option<Device>,
    /// Evdev codes in the order they were pressed.
    keys: Vec<u32>,
    buttons: Vec<u32>,
    last_press: Option<Instant>,
}

impl Input {
    pub fn new(connection: Connection, locked: LockState) -> Self {
        Self {
            locked,
            connection,
            started: Instant::now(),
            state: Mutex::default(),
        }
    }

    /// A panic elsewhere must not stop held keys from being released.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Follows devices as the desktop adds, pauses and removes them.
    pub fn handle(&self, event: EiEvent) -> Result<()> {
        let mut state = self.state();
        match event {
            EiEvent::SeatAdded(event) => {
                event.seat.bind_capabilities(
                    DeviceCapability::PointerAbsolute
                        | DeviceCapability::Button
                        | DeviceCapability::Scroll
                        | DeviceCapability::Keyboard
                        | DeviceCapability::Text,
                );
            }
            EiEvent::DeviceResumed(event) => {
                let device = event.device;
                state.sequence = state.sequence.wrapping_add(1);
                device
                    .device()
                    .start_emulating(self.connection.serial(), state.sequence);
                if device.has_capability(DeviceCapability::PointerAbsolute) {
                    state.pointer = Some(device.clone());
                }
                if device.has_capability(DeviceCapability::Keyboard) {
                    state.keyboard = Some(device.clone());
                }
                if device.has_capability(DeviceCapability::Text) {
                    state.text = Some(device);
                }
            }
            EiEvent::DevicePaused(event) => state.forget(&event.device),
            EiEvent::DeviceRemoved(event) => state.forget(&event.device),
            _ => {}
        }
        self.flush()
    }

    pub fn ready(&self) -> bool {
        let state = self.state();
        state.pointer.is_some() && state.keyboard.is_some()
    }

    pub fn close(&self) {
        *self.state() = State {
            closed: true,
            ..State::default()
        };
    }

    /// The state, for sending input. Input must not reach the lock screen's
    /// password box. The flag is set before `release_all` runs, and it is read
    /// here while holding the state, so no key can be pressed after that.
    fn unlocked(&self) -> Result<MutexGuard<'_, State>> {
        let state = self.state();
        self.locked.check()?;
        Ok(state)
    }

    pub fn move_pointer(&self, to: Point) -> Result<()> {
        let state = self.unlocked()?;
        let device = state.device(&state.pointer, "a pointer")?;
        let on_screen = device.regions().iter().any(|region| {
            Rect {
                x: region.x as i32,
                y: region.y as i32,
                size: Size {
                    width: region.width,
                    height: region.height,
                },
            }
            .contains(to)
        });
        if !on_screen {
            return Err(Error::OffScreen(format!("{}, {}", to.x, to.y)));
        }
        interface::<ei::PointerAbsolute>(device, "a pointer")?
            .motion_absolute(to.x as f32, to.y as f32);
        self.send(device)
    }

    pub fn button(&self, button: Button, pressed: bool) -> Result<()> {
        let code = match button {
            Button::Left => 0x110,
            Button::Right => 0x111,
            Button::Middle => 0x112,
        };
        let mut state = self.unlocked()?;
        let device = state.device(&state.pointer, "a pointer")?.clone();
        let buttons = interface::<ei::Button>(&device, "mouse buttons")?;
        track(&mut state.buttons, code, pressed);
        state.last_press = Some(Instant::now());
        buttons.button(code, button_state(pressed));
        self.send(&device)
    }

    pub fn scroll(&self, right: i32, down: i32) -> Result<()> {
        let state = self.unlocked()?;
        let device = state.device(&state.pointer, "a pointer")?;
        interface::<ei::Scroll>(device, "scrolling")?.scroll_discrete(
            right.saturating_mul(WHEEL_STEP),
            down.saturating_mul(WHEEL_STEP),
        );
        self.send(device)
    }

    pub fn key(&self, key: Key, pressed: bool) -> Result<()> {
        let code = key_code(key).ok_or(Error::UnknownKey(key))?;
        let mut state = self.unlocked()?;
        let device = state.device(&state.keyboard, "a keyboard")?.clone();
        let keyboard = interface::<ei::Keyboard>(&device, "a keyboard")?;
        track(&mut state.keys, code, pressed);
        state.last_press = Some(Instant::now());
        keyboard.key(code, key_state(pressed));
        self.send(&device)
    }

    pub fn type_text(&self, text: &str) -> Result<()> {
        // Sleep without the lock, so a stop request is never held up.
        let last_press = self.unlocked()?.last_press;
        if let Some(wait) = last_press.and_then(|at| TEXT_DELAY.checked_sub(at.elapsed())) {
            std::thread::sleep(wait);
        }
        let state = self.unlocked()?;
        let device = state.device(&state.text, "text input")?;
        let input = interface::<ei::Text>(device, "text input")?;
        for piece in pieces(text) {
            input.utf8(piece);
            self.send(device)?;
        }
        Ok(())
    }

    pub fn release_all(&self) -> Result<()> {
        let mut state = self.state();
        if !state.keys.is_empty() || !state.buttons.is_empty() {
            state.last_press = Some(Instant::now());
        }
        let keys = std::mem::take(&mut state.keys);
        let buttons = std::mem::take(&mut state.buttons);
        // A closed session or a paused device has already released everything.
        if let (false, Some(device)) = (keys.is_empty(), &state.keyboard) {
            let keyboard = interface::<ei::Keyboard>(device, "a keyboard")?;
            for code in keys.into_iter().rev() {
                keyboard.key(code, key_state(false));
                self.send(device)?;
            }
        }
        if let (false, Some(device)) = (buttons.is_empty(), &state.pointer) {
            let pointer = interface::<ei::Button>(device, "mouse buttons")?;
            for code in buttons.into_iter().rev() {
                pointer.button(code, button_state(false));
                self.send(device)?;
            }
        }
        Ok(())
    }

    fn send(&self, device: &Device) -> Result<()> {
        let time = self.started.elapsed().as_micros() as u64;
        device.device().frame(self.connection.serial(), time);
        self.flush()
    }

    fn flush(&self) -> Result<()> {
        self.connection
            .flush()
            .map_err(|error| system("could not send input", error))
    }
}

impl State {
    fn device<'a>(&self, device: &'a Option<Device>, name: &'static str) -> Result<&'a Device> {
        if self.closed {
            return Err(Error::SessionClosed);
        }
        device.as_ref().ok_or(Error::Missing(name))
    }

    fn forget(&mut self, device: &Device) {
        if self.pointer.as_ref() == Some(device) {
            self.pointer = None;
            self.buttons.clear();
        }
        if self.keyboard.as_ref() == Some(device) {
            self.keyboard = None;
            self.keys.clear();
        }
        if self.text.as_ref() == Some(device) {
            self.text = None;
        }
    }
}

fn interface<T: ei::Interface>(device: &Device, name: &'static str) -> Result<T> {
    device.interface::<T>().ok_or(Error::Missing(name))
}

fn button_state(pressed: bool) -> ButtonState {
    if pressed {
        ButtonState::Press
    } else {
        ButtonState::Released
    }
}

fn key_state(pressed: bool) -> KeyState {
    if pressed {
        KeyState::Press
    } else {
        KeyState::Released
    }
}

/// Splits text into pieces that fit in one message, never inside a character.
fn pieces(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        let (piece, rest) = text.split_at(text.floor_char_boundary(MAX_TEXT_BYTES));
        text = rest;
        (!piece.is_empty()).then_some(piece)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_split_between_characters() {
        // Three bytes each, so 254 falls inside a character.
        let text = "丁".repeat(200);
        let split: Vec<_> = pieces(&text).collect();
        assert_eq!(split.concat(), text);
        assert_eq!(
            split.iter().map(|p| p.len()).collect::<Vec<_>>(),
            [252, 252, 96]
        );
        assert_eq!(pieces("short").collect::<Vec<_>>(), ["short"]);
        assert_eq!(pieces("").count(), 0);
    }
}
