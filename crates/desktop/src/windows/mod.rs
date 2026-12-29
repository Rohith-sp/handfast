//! The Windows backend. Needs Windows 10 version 1703 or later.
#![allow(unsafe_code)]

mod accessibility;
mod capture;
mod input;
mod lock;
mod window;

use crate::{
    Button, Controls, Desktop, Error, Frame, Key, Point, Result, Screen, Window, WindowAction,
    holding::{Holding, Watcher},
    key::key_code,
    polling::Frames,
};
use accessibility::Accessibility;
use input::Input;
use std::{sync::Arc, time::Duration};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};

pub fn open() -> Result<Arc<dyn Desktop>> {
    let _pixels = Pixels::real()?;
    let screens = capture::screens()?;
    let input = Arc::new(Holding::new(Input));
    Ok(Arc::new(Windows {
        frames: Frames::new(screens.len()),
        screens,
        accessibility: Accessibility::start()?,
        _watcher: Watcher::start(input.clone())?,
        input,
    }))
}

fn system(context: &'static str, error: impl std::fmt::Display) -> Error {
    Error::System {
        context,
        message: error.to_string(),
    }
}

/// While this exists, Windows gives this thread real pixels. Otherwise it would
/// scale positions and sizes on screens that are not at 100%. The setting
/// belongs to a thread, and any thread may call the backend.
struct Pixels(DPI_AWARENESS_CONTEXT);

impl Pixels {
    fn real() -> Result<Self> {
        // SAFETY: takes a constant and changes only this thread.
        let before =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if before.0.is_null() {
            return Err(Error::Unsupported("Windows before version 10, 1703".into()));
        }
        Ok(Self(before))
    }
}

impl Drop for Pixels {
    fn drop(&mut self) {
        // SAFETY: the value came from the same function.
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

struct Windows {
    screens: Vec<Screen>,
    frames: Frames,
    input: Arc<Holding<Input>>,
    accessibility: Accessibility,
    _watcher: Watcher<Input>,
}

impl Desktop for Windows {
    fn screens(&self) -> &[Screen] {
        &self.screens
    }
    fn locked(&self) -> Result<bool> {
        self.input.locked()
    }

    fn frame(&self, screen: usize, after: Option<u64>, timeout: Duration) -> Result<Frame> {
        let _pixels = Pixels::real()?;
        let shared = self.screens.get(screen);
        let area = shared
            .ok_or_else(|| Error::OffScreen(format!("screen {screen}")))?
            .area;
        self.frames.next(screen, after, timeout, || {
            let rgba = capture::capture(area);
            // A failure is often caused by the lock, so report that first.
            self.input.check()?;
            Ok((area.size, rgba?))
        })
    }

    fn move_pointer(&self, to: Point) -> Result<()> {
        let _pixels = Pixels::real()?;
        if !self.screens.iter().any(|screen| screen.area.contains(to)) {
            return Err(Error::OffScreen(format!("{}, {}", to.x, to.y)));
        }
        self.input.move_pointer(to)
    }
    fn button(&self, button: Button, pressed: bool) -> Result<()> {
        self.input.press(button, pressed)
    }
    fn scroll(&self, right: i32, down: i32) -> Result<()> {
        self.input.scroll(right, down)
    }
    fn key(&self, key: Key, pressed: bool) -> Result<()> {
        let code = key_code(key).ok_or(Error::UnknownKey(key))?;
        self.input.key(code, pressed)
    }
    fn type_text(&self, text: &str) -> Result<()> {
        self.input.type_text(text)
    }
    fn release_all(&self) -> Result<()> {
        self.input.release_all()
    }

    fn windows(&self) -> Result<Vec<Window>> {
        let _pixels = Pixels::real()?;
        self.input.check()?;
        window::windows()
    }

    fn control_window(&self, id: &str, action: WindowAction) -> Result<()> {
        let _pixels = Pixels::real()?;
        self.input.check()?;
        let window = window::find(id)?;
        if action == WindowAction::Focus {
            self.input.allow_focus()?;
        }
        window::control(window, action)
    }

    fn controls(&self, window: &str) -> Result<Controls> {
        self.input.check()?;
        let controls = self.accessibility.controls(window::find(window)?)?;
        // Reading takes a while, so the screen may have been locked meanwhile.
        self.input.check()?;
        Ok(controls)
    }
    fn invoke(&self, control: &str, action: &str) -> Result<()> {
        self.input.check()?;
        self.accessibility.invoke(control, action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};

    #[test]
    #[ignore = "controls the real desktop"]
    fn the_pointer_lands_on_the_exact_pixel() {
        let desktop = open().unwrap();
        let _pixels = Pixels::real().unwrap();
        let mut wrong = Vec::new();
        for screen in desktop.screens() {
            println!("{screen:?}, locked: {:?}", desktop.locked());
            let (width, height) = (
                screen.area.size.width as i32,
                screen.area.size.height as i32,
            );
            // Every column and row, along a diagonal.
            for step in 0..width.max(height) {
                let x = screen.area.x + step.min(width - 1);
                let y = screen.area.y + step.min(height - 1);
                let to = Point {
                    x: f64::from(x) + 0.5,
                    y: f64::from(y) + 0.5,
                };
                desktop.move_pointer(to).unwrap();
                let mut at = POINT::default();
                // SAFETY: the pointer is to a local variable.
                unsafe { GetCursorPos(&mut at) }.unwrap();
                if (at.x, at.y) != (x, y) {
                    wrong.push(((x, y), (at.x, at.y)));
                }
            }
        }
        let some = &wrong[..wrong.len().min(10)];
        assert!(wrong.is_empty(), "{} wrong: {some:?}", wrong.len());
    }
}
