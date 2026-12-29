//! The macOS backend. Needs macOS 14 or later.
#![allow(unsafe_code)]

mod accessibility;
mod capture;
mod element;
mod input;
mod window;

use crate::{
    Button, Controls, Desktop, Error, Frame, Key, Point, Result, Screen, Window, WindowAction,
    holding::{Holding, Watcher},
    key::key_code,
    polling::Frames,
    worker::Worker,
};
use accessibility::Reader;
use capture::Display;
use input::Input;
use objc2_application_services::{AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFString};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

/// macOS keeps the permission itself. It shows its own dialogs, and an app must
/// be started again after screen recording was allowed.
pub fn open() -> Result<Arc<dyn Desktop>> {
    // Ask for both, so the user sees everything that is needed at once.
    let screen = CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess();
    // SAFETY: the key is a constant, and the dictionary has the documented types.
    let control = unsafe {
        let ask = CFDictionary::<CFString, CFBoolean>::from_slices(
            &[kAXTrustedCheckOptionPrompt],
            &[CFBoolean::new(true)],
        );
        AXIsProcessTrustedWithOptions(Some(ask.as_opaque()))
    };
    if !screen || !control {
        return Err(Error::PermissionDenied);
    }
    let (screens, displays) = capture::displays()?;
    let input = Arc::new(Holding::new(Input::default()));
    Ok(Arc::new(Mac {
        frames: Frames::new(screens.len()),
        screens,
        displays,
        maximized: Mutex::default(),
        reader: Worker::start(|| Ok(Reader::default()))?,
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

struct Mac {
    screens: Vec<Screen>,
    displays: Vec<Display>,
    frames: Frames,
    maximized: Mutex<window::Maximized>,
    input: Arc<Holding<Input>>,
    reader: Worker<Reader>,
    _watcher: Watcher<Input>,
}

impl Desktop for Mac {
    fn screens(&self) -> &[Screen] {
        &self.screens
    }
    fn locked(&self) -> Result<bool> {
        self.input.locked()
    }

    fn frame(&self, screen: usize, after: Option<u64>, timeout: Duration) -> Result<Frame> {
        let display = self
            .displays
            .get(screen)
            .ok_or_else(|| Error::OffScreen(format!("screen {screen}")))?;
        self.frames
            .next(screen, after, timeout, || display.capture())
    }

    fn move_pointer(&self, to: Point) -> Result<()> {
        if !self.screens.iter().any(|screen| screen.area.contains(to)) {
            return Err(Error::OffScreen(format!("{}, {}", to.x, to.y)));
        }
        self.input.move_pointer(to)
    }
    fn button(&self, button: Button, pressed: bool) -> Result<()> {
        self.input.button(input::button_code(button), pressed)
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
        self.input.check()?;
        let windows = window::windows()?;
        Ok(windows.into_iter().map(|(window, _)| window).collect())
    }
    fn control_window(&self, id: &str, action: WindowAction) -> Result<()> {
        self.input.check()?;
        window::control(id, action, &self.screens, &self.maximized)
    }

    fn controls(&self, window: &str) -> Result<Controls> {
        self.input.check()?;
        let id = window.to_owned();
        let controls = self.reader.run(move |reader| reader.controls(&id))?;
        // Reading takes a while, so the screen may have been locked meanwhile.
        self.input.check()?;
        Ok(controls)
    }
    fn invoke(&self, control: &str, action: &str) -> Result<()> {
        self.input.check()?;
        let (control, action) = (control.to_owned(), action.to_owned());
        self.reader
            .run(move |reader| reader.invoke(&control, &action))
    }
}
