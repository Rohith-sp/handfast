//! Pointer and keyboard input through `SendInput`.

use super::{lock::is_locked, system};
use crate::{
    Button, Error, Key, Point, Result,
    geometry::absolute,
    holding::{Holding, System},
    key::{key_code, scan_code},
};
use std::time::Duration;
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

pub struct Input;

impl System for Input {
    fn locked(&self) -> Result<bool> {
        is_locked()
    }

    fn press_key(&self, code: u32, pressed: bool, _: &[u32]) -> Result<()> {
        let (scan, extended) = scan_code(code).ok_or(Error::Missing("that key"))?;
        send(&[scan_event(scan, extended, pressed)])
    }

    /// `code` is a physical button.
    fn press_button(&self, code: u32, pressed: bool, _: &[u32]) -> Result<()> {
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
}

impl Holding<Input> {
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

    pub fn press(&self, button: Button, pressed: bool) -> Result<()> {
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
        self.button(code, pressed)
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

    /// Windows lets a program change the active window only after it had input,
    /// and an empty mouse event counts.
    pub fn allow_focus(&self) -> Result<()> {
        let _held = self.unlocked()?;
        send(&[mouse(MOUSE_EVENT_FLAGS(0), 0, 0, 0)])
    }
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
