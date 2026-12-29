//! Pointer and keyboard input through `SendInput`.

use super::{lock::Lock, system};
use crate::{
    Button, Error, Key, Point, Result,
    geometry::absolute,
    key::{key_code, scan_code, track},
};
use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use windows::Win32::UI::{
    Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
        KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE,
        MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
        MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
        MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
        MOUSEINPUT, SendInput,
    },
    WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_SWAPBUTTON, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    },
};

/// Windows counts one wheel step as 120 units.
const WHEEL_STEP: i32 = 120;
/// Apps receive the distance as a 16-bit number.
const MAX_STEPS: u32 = 100;
/// Text is sent in pieces, so that a lock or a stop request can come between
/// them and apps can keep up.
const TEXT_PIECE: usize = 32;
const TEXT_DELAY: Duration = Duration::from_millis(5);

const LEFT: u32 = 1;
const RIGHT: u32 = 2;
const MIDDLE: u32 = 3;

pub struct Input {
    pub lock: Lock,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    /// Codes from [`key_code`] in the order they were pressed.
    keys: Vec<u32>,
    /// Physical buttons.
    buttons: Vec<u32>,
    /// The screen was locked while something was held. Windows may ignore a
    /// release then, so everything is released again after the unlock.
    interrupted: bool,
}

impl Held {
    fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.buttons.is_empty()
    }

    /// Forgets only what was released while the screen was not locked.
    fn release(&mut self, locked: bool) -> Result<()> {
        self.interrupted |= locked && !self.is_empty();
        let mut result = Ok(());
        for (codes, press) in [
            (&mut self.keys, press_key as fn(u32, bool) -> Result<()>),
            (&mut self.buttons, press_button),
        ] {
            for code in codes.clone().into_iter().rev() {
                let released = press(code, false);
                if released.is_ok() && !locked {
                    track(codes, code, false);
                }
                result = result.and(released);
            }
        }
        self.interrupted &= !self.is_empty();
        result
    }
}

impl Input {
    pub fn new() -> Self {
        Self {
            lock: Lock::new(),
            held: Mutex::default(),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The held keys, for sending input while the screen is not locked.
    fn unlocked(&self) -> Result<MutexGuard<'_, Held>> {
        let mut held = self.held();
        self.lock.check()?;
        // First, so that this cannot release a key that is pressed next.
        if held.interrupted {
            held.release(false)?;
        }
        Ok(held)
    }

    /// `to` must be on a screen.
    pub fn move_pointer(&self, to: Point) -> Result<()> {
        let _held = self.unlocked()?;
        // SAFETY: these calls only read numbers.
        let [left, top, width, height] = [
            SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
            SM_CXVIRTUALSCREEN,
            SM_CYVIRTUALSCREEN,
        ]
        .map(|index| unsafe { GetSystemMetrics(index) });
        send(&[mouse(
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            absolute(to.x.floor() as i32, left, width),
            absolute(to.y.floor() as i32, top, height),
            0,
        )])
    }

    pub fn button(&self, button: Button, pressed: bool) -> Result<()> {
        // SAFETY: only reads a number.
        let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
        // Input is physical. For left-handed users the right button clicks.
        let code = match button {
            Button::Left if swapped => RIGHT,
            Button::Right if swapped => LEFT,
            Button::Left => LEFT,
            Button::Right => RIGHT,
            Button::Middle => MIDDLE,
        };
        let mut held = self.unlocked()?;
        change(&mut held.buttons, code, pressed, press_button)
    }

    pub fn scroll(&self, right: i32, down: i32) -> Result<()> {
        let _held = self.unlocked()?;
        // The vertical wheel counts upwards.
        for (steps, kind, sign) in [
            (down, MOUSEEVENTF_WHEEL, -1),
            (right, MOUSEEVENTF_HWHEEL, 1),
        ] {
            let mut left = steps.unsigned_abs();
            while left > 0 {
                let now = left.min(MAX_STEPS);
                let distance = now as i32 * WHEEL_STEP * sign * steps.signum();
                send(&[mouse(kind, 0, 0, distance)])?;
                left -= now;
            }
        }
        Ok(())
    }

    pub fn key(&self, key: Key, pressed: bool) -> Result<()> {
        let code = key_code(key).ok_or(Error::UnknownKey(key))?;
        let mut held = self.unlocked()?;
        change(&mut held.keys, code, pressed, press_key)
    }

    pub fn type_text(&self, text: &str) -> Result<()> {
        let text: Vec<char> = text.chars().collect();
        for (index, piece) in text.chunks(TEXT_PIECE).enumerate() {
            if index > 0 {
                std::thread::sleep(TEXT_DELAY);
            }
            let events: Vec<INPUT> = piece.iter().flat_map(|c| character(*c)).collect();
            let _held = self.unlocked()?;
            send(&events)?;
        }
        Ok(())
    }

    /// Keeps what could not be released, so that a later call tries again.
    pub fn release_all(&self) -> Result<()> {
        let mut held = self.held();
        let locked = self.lock.check().is_err();
        held.release(locked)
    }

    /// Releases everything when the screen is locked, and again after the
    /// unlock. Called repeatedly, so this goes on until it succeeds.
    pub fn release_if_locked(&self) {
        let mut held = self.held();
        if !held.is_empty() {
            let locked = self.lock.check().is_err();
            if locked || held.interrupted {
                let _ = held.release(locked);
            }
        }
    }

    /// Windows lets a program change the active window only after it had input,
    /// and an empty mouse event counts.
    pub fn allow_focus(&self) -> Result<()> {
        let _held = self.unlocked()?;
        send(&[mouse(MOUSE_EVENT_FLAGS(0), 0, 0, 0)])
    }
}

/// Records a press before it is sent and a release after it was sent, so
/// nothing that may be down is forgotten.
fn change(
    held: &mut Vec<u32>,
    code: u32,
    pressed: bool,
    press: fn(u32, bool) -> Result<()>,
) -> Result<()> {
    if pressed {
        track(held, code, true);
    }
    press(code, pressed)?;
    track(held, code, pressed);
    Ok(())
}

fn press_key(code: u32, pressed: bool) -> Result<()> {
    let (scan, extended) = scan_code(code).ok_or(Error::Missing("that key"))?;
    send(&[scan_event(scan, extended, pressed)])
}

fn press_button(code: u32, pressed: bool) -> Result<()> {
    let kind = match (code, pressed) {
        (LEFT, true) => MOUSEEVENTF_LEFTDOWN,
        (LEFT, false) => MOUSEEVENTF_LEFTUP,
        (RIGHT, true) => MOUSEEVENTF_RIGHTDOWN,
        (RIGHT, false) => MOUSEEVENTF_RIGHTUP,
        (_, true) => MOUSEEVENTF_MIDDLEDOWN,
        (_, false) => MOUSEEVENTF_MIDDLEUP,
    };
    send(&[mouse(kind, 0, 0, 0)])
}

fn scan_event(scan: u16, extended: bool, pressed: bool) -> INPUT {
    let mut flags = KEYEVENTF_SCANCODE;
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    keyboard(scan, flags, pressed)
}

/// Presses and releases for one character. Apps expect real keys for a new line
/// and a tab.
fn character(c: char) -> Vec<INPUT> {
    let key = match c {
        '\n' | '\r' => Some(Key::Enter),
        '\t' => Some(Key::Tab),
        _ => None,
    };
    if let Some((scan, extended)) = key.and_then(key_code).and_then(scan_code) {
        return [true, false]
            .map(|pressed| scan_event(scan, extended, pressed))
            .into();
    }
    c.encode_utf16(&mut [0; 2])
        .iter()
        .flat_map(|unit| [true, false].map(|pressed| keyboard(*unit, KEYEVENTF_UNICODE, pressed)))
        .collect()
}

fn keyboard(scan: u16, mut flags: KEYBD_EVENT_FLAGS, pressed: bool) -> INPUT {
    if !pressed {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn mouse(flags: MOUSE_EVENT_FLAGS, x: i32, y: i32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: x,
                dy: y,
                // Windows reads the wheel distance as a signed number.
                mouseData: data as u32,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn send(events: &[INPUT]) -> Result<()> {
    // SAFETY: every event was built by `keyboard` or `mouse`, whose type and
    // union member match, and the size is that of one event.
    let sent = unsafe { SendInput(events, size_of::<INPUT>() as i32) };
    if sent as usize == events.len() {
        Ok(())
    } else {
        Err(system(
            "Windows blocked the input",
            windows::core::Error::from_thread(),
        ))
    }
}
