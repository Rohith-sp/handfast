//! Pointer and keyboard input through Quartz events, and the lock state.

use super::system;
use crate::{
    Button, Error, Key, Point, Result,
    holding::{Holding, System},
    key::{key_code, mac_code},
};
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventType, CGMouseButton, CGScrollEventUnit, CGSessionCopyCurrentDictionary,
};
use std::{
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Text is sent in pieces, so that a lock or a stop request can come between
/// them and apps can keep up.
const TEXT_PIECE: usize = 16;
const TEXT_DELAY: Duration = Duration::from_millis(5);
/// Presses closer together than this count as a double click.
const DOUBLE_CLICK_TIME: Duration = Duration::from_millis(500);
const DOUBLE_CLICK_DISTANCE: f64 = 4.0;

const LEFT: u32 = 0;
const RIGHT: u32 = 1;
const MIDDLE: u32 = 2;

pub fn button_code(button: Button) -> u32 {
    match button {
        Button::Left => LEFT,
        Button::Right => RIGHT,
        Button::Middle => MIDDLE,
    }
}

#[derive(Default)]
pub struct Input {
    last: Mutex<Option<Press>>,
}

/// macOS leaves counting clicks to the sender.
struct Press {
    code: u32,
    at: CGPoint,
    when: Instant,
    count: i64,
}

impl System for Input {
    fn locked(&self) -> Result<bool> {
        let session = CGSessionCopyCurrentDictionary()
            .ok_or(Error::Missing("the state of the lock screen"))?;
        // SAFETY: the keys are strings and the values are objects.
        let session =
            unsafe { CFRetained::cast_unchecked::<CFDictionary<CFString, CFType>>(session) };
        // This key is not in Apple's documentation. It exists only while locked.
        let locked = session.get(&CFString::from_static_str("CGSSessionScreenIsLocked"));
        Ok(locked.is_some_and(|value| {
            let value: &CFType = &value;
            match value.downcast_ref::<CFBoolean>() {
                Some(flag) => flag.as_bool(),
                None => value
                    .downcast_ref::<CFNumber>()
                    .and_then(CFNumber::as_i64)
                    .is_none_or(|number| number != 0),
            }
        }))
    }

    fn press_key(&self, code: u32, pressed: bool, held: &[u32]) -> Result<()> {
        let code = mac_code(code).ok_or(Error::Missing("that key"))?;
        let event = made(CGEvent::new_keyboard_event(
            source()?.as_deref(),
            code,
            pressed,
        ))?;
        // The event already has the flags that belong to the key itself.
        let own = CGEvent::flags(Some(&event)) - all_modifiers();
        CGEvent::set_flags(Some(&event), own | modifiers(held));
        post(&event);
        Ok(())
    }

    fn press_button(&self, code: u32, pressed: bool, keys: &[u32]) -> Result<()> {
        let kind = match (code, pressed) {
            (LEFT, true) => CGEventType::LeftMouseDown,
            (LEFT, false) => CGEventType::LeftMouseUp,
            (RIGHT, true) => CGEventType::RightMouseDown,
            (RIGHT, false) => CGEventType::RightMouseUp,
            (_, true) => CGEventType::OtherMouseDown,
            (_, false) => CGEventType::OtherMouseUp,
        };
        let at = pointer()?;
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let near = |press: &Press| {
            press.code == code
                && (press.at.x - at.x).hypot(press.at.y - at.y) <= DOUBLE_CLICK_DISTANCE
                && press.when.elapsed() < DOUBLE_CLICK_TIME
        };
        let count = match &*last {
            Some(press) if pressed && near(press) => press.count + 1,
            Some(press) if !pressed && press.code == code => press.count,
            _ => 1,
        };
        if pressed {
            *last = Some(Press {
                code,
                at,
                when: Instant::now(),
                count,
            });
        }
        let event = mouse(kind, at, code, keys)?;
        CGEvent::set_integer_value_field(Some(&event), CGEventField::MouseEventClickState, count);
        post(&event);
        Ok(())
    }
}

impl Holding<Input> {
    /// `to` must be on a screen.
    pub fn move_pointer(&self, to: Point) -> Result<()> {
        let held = self.unlocked()?;
        // Apps ignore plain movement while a button is down.
        let button = held.buttons.last().copied();
        let kind = match button {
            None => CGEventType::MouseMoved,
            Some(LEFT) => CGEventType::LeftMouseDragged,
            Some(RIGHT) => CGEventType::RightMouseDragged,
            Some(_) => CGEventType::OtherMouseDragged,
        };
        let to = CGPoint { x: to.x, y: to.y };
        post(&*mouse(kind, to, button.unwrap_or(LEFT), &held.keys)?);
        Ok(())
    }

    pub fn scroll(&self, right: i32, down: i32) -> Result<()> {
        let held = self.unlocked()?;
        // Both wheels count the other way. One event for each step, because
        // macOS speeds up large ones.
        for (steps, wheels) in [(down, (1, 0)), (right, (0, 1))] {
            let step = -steps.signum();
            for _ in 0..steps.unsigned_abs() {
                let event = made(CGEvent::new_scroll_wheel_event2(
                    source()?.as_deref(),
                    CGScrollEventUnit::Line,
                    2,
                    wheels.0 * step,
                    wheels.1 * step,
                    0,
                ))?;
                CGEvent::set_flags(Some(&event), modifiers(&held.keys));
                post(&event);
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
            let _held = self.unlocked()?;
            for c in piece {
                type_character(*c)?;
            }
        }
        Ok(())
    }
}

/// Apps expect real keys for a new line and a tab.
fn type_character(c: char) -> Result<()> {
    let key = match c {
        '\n' | '\r' => Some(Key::Enter),
        '\t' => Some(Key::Tab),
        _ => None,
    };
    let code = key.and_then(key_code).and_then(mac_code);
    let source = source()?;
    for pressed in [true, false] {
        let event = made(CGEvent::new_keyboard_event(
            source.as_deref(),
            code.unwrap_or(0),
            pressed,
        ))?;
        if code.is_none() {
            let mut units = [0; 2];
            let units = c.encode_utf16(&mut units);
            // SAFETY: the pointer and length describe a local array.
            unsafe {
                CGEvent::keyboard_set_unicode_string(
                    Some(&event),
                    units.len() as _,
                    units.as_ptr(),
                );
            }
        }
        CGEvent::set_flags(Some(&event), CGEventFlags::empty());
        post(&event);
    }
    Ok(())
}

fn source() -> Result<Option<CFRetained<CGEventSource>>> {
    let source = made(CGEventSource::new(CGEventSourceStateID::HIDSystemState))?;
    // Otherwise the user's own mouse and keyboard stop for a moment after each
    // event, just when they may want to step in.
    CGEventSource::set_local_events_suppression_interval(Some(&source), 0.0);
    Ok(Some(source))
}

fn made<T>(object: Option<T>) -> Result<T> {
    object.ok_or_else(|| system("macOS refused to create input", "no reason given"))
}

fn post(event: &CGEvent) {
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(event));
}

fn pointer() -> Result<CGPoint> {
    let event = made(CGEvent::new(None))?;
    Ok(CGEvent::location(Some(&event)))
}

fn mouse(kind: CGEventType, at: CGPoint, code: u32, keys: &[u32]) -> Result<CFRetained<CGEvent>> {
    let source = source()?;
    let event = CGEvent::new_mouse_event(source.as_deref(), kind, at, CGMouseButton(code));
    let event = made(event)?;
    CGEvent::set_flags(Some(&event), modifiers(keys));
    Ok(event)
}

fn all_modifiers() -> CGEventFlags {
    CGEventFlags::MaskShift
        | CGEventFlags::MaskControl
        | CGEventFlags::MaskAlternate
        | CGEventFlags::MaskCommand
}

/// Apps look at these flags on each event and not at earlier key presses.
fn modifiers(held: &[u32]) -> CGEventFlags {
    let mut flags = CGEventFlags::empty();
    for (key, flag) in [
        (Key::Shift, CGEventFlags::MaskShift),
        (Key::Ctrl, CGEventFlags::MaskControl),
        (Key::Alt, CGEventFlags::MaskAlternate),
        (Key::Meta, CGEventFlags::MaskCommand),
    ] {
        if key_code(key).is_some_and(|code| held.contains(&code)) {
            flags |= flag;
        }
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "controls the real desktop"]
    fn the_pointer_lands_on_the_exact_point() {
        let desktop = super::super::open().unwrap();
        for screen in desktop.screens() {
            println!("{screen:?}, locked: {:?}", desktop.locked());
            let (x, y) = (f64::from(screen.area.x), f64::from(screen.area.y));
            let (width, height) = (screen.area.size.width, screen.area.size.height);
            for step in (0..width.max(height)).step_by(7) {
                let to = Point {
                    x: x + f64::from(step.min(width - 1)) + 0.5,
                    y: y + f64::from(step.min(height - 1)) + 0.5,
                };
                desktop.move_pointer(to).unwrap();
                let deadline = Instant::now() + Duration::from_secs(1);
                loop {
                    let at = pointer().unwrap();
                    if (at.x - to.x).abs() < 0.6 && (at.y - to.y).abs() < 0.6 {
                        break;
                    }
                    assert!(Instant::now() < deadline, "{to:?} became {at:?}");
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }
}
