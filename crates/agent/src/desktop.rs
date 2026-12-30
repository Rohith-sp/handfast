//! Works with windows, the pointer and the keyboard.
//!
//! What the model has seen is remembered here. Input is only possible in a
//! window that was seen, and only if it is still the same right before.

use crate::image;
use handfast_desktop::{
    Button, Control, Desktop, Error, Frame, Key, Point, Rect, Size, Window, WindowAction,
};
use handfast_policy::{Action, Change, Permit, Target};
use serde::Deserialize;
use std::{
    fmt::Write,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

/// How long a window may take to come to the front.
const FOCUS_TIME: Duration = Duration::from_millis(1500);
const POLL: Duration = Duration::from_millis(30);
/// Apps need this long to show what an input did.
const SETTLE_TIME: Duration = Duration::from_millis(300);
const FRAME_TIME: Duration = Duration::from_secs(2);
/// Typed at once. After each piece, a stop and the active window are checked.
const PIECE: usize = 50;
const LONGEST_TEXT: usize = 4000;
/// Longest description of a window's controls, in bytes.
const LONGEST_LIST: usize = 24_000;
const LONGEST_VALUE: usize = 2000;
/// What is told about changes after an input: how many, and how much of each.
const MOST_CHANGES: usize = 5;
const LONGEST_CHANGE: usize = 200;
const MOST_SCROLLING: i32 = 50;

/// Opens the desktop session. This can show a permission dialog.
pub type Opener = Box<dyn Fn() -> handfast_desktop::Result<Arc<dyn Desktop>> + Send + Sync>;

/// The connection to the desktop. It starts when the agent first looks at
/// something there, so other tasks never show the permission dialog.
#[derive(Clone)]
pub struct Session(Arc<Inner>);

struct Inner {
    opener: Opener,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    desktop: Option<Arc<dyn Desktop>>,
    /// Why there is no session, and none will be opened again.
    ended: Option<String>,
    windows: Vec<(u32, Window)>,
    /// The last list of windows that the model got.
    told: String,
    /// Each with its number and the number of its window.
    controls: Vec<(u32, u32, Control)>,
    shot: Option<Shot>,
    last_number: u32,
    last_input: Option<Instant>,
}

/// The last image that the model got.
#[derive(Clone)]
struct Shot {
    screen: usize,
    area: Rect,
    frame: Arc<Frame>,
    /// Of the image that was sent, which can be smaller than the frame.
    size: Size,
    /// From front to back.
    windows: Vec<Window>,
}

impl State {
    fn number(&mut self) -> u32 {
        self.last_number += 1;
        self.last_number
    }

    /// Windows keep their numbers, and numbers are never used again.
    fn remember(&mut self, windows: Vec<Window>) {
        let old = std::mem::take(&mut self.windows);
        for window in windows {
            let known = old.iter().find(|(_, other)| other.id == window.id);
            let number = known.map_or_else(|| self.number(), |(number, _)| *number);
            self.windows.push((number, window));
        }
        let windows = &self.windows;
        self.controls
            .retain(|(_, window, _)| windows.iter().any(|(number, _)| number == window));
    }

    fn window(&self, number: u32) -> Result<&Window, String> {
        self.windows
            .iter()
            .find(|(other, _)| *other == number)
            .map(|(_, window)| window)
            .ok_or_else(|| format!("There is no window {number}. Use `list_windows` first."))
    }

    fn list(&self) -> String {
        if self.windows.is_empty() {
            return "No windows are open.".into();
        }
        let mut list = String::from("Windows from front to back:");
        for (number, window) in &self.windows {
            let _ = write!(list, "\n{number}: ");
            if target(window).is_private() {
                list.push_str("(off limits)");
                continue;
            }
            let Rect { x, y, size } = window.area;
            let _ = write!(
                list,
                "{:?}, app {:?}, {}x{} at {x},{y}",
                window.title, window.app, size.width, size.height
            );
            if window.active {
                list.push_str(", active");
            }
            if window.minimized {
                list.push_str(", minimized");
            }
        }
        list
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowChange {
    Focus,
    Minimize,
    Maximize,
    Restore,
    Move,
    Close,
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Area {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

/// A tool call for the desktop.
#[derive(Clone, Debug)]
pub enum Do {
    ListWindows,
    LookAtScreen {
        screen: usize,
    },
    LookAtWindow {
        window: u32,
    },
    UseControl {
        control: u32,
        action: String,
    },
    Click {
        x: u32,
        y: u32,
        button: MouseButton,
        double: bool,
    },
    Scroll {
        window: u32,
        right: i32,
        down: i32,
    },
    TypeText {
        window: u32,
        text: String,
    },
    PressKeys {
        window: u32,
        keys: Vec<String>,
    },
    ChangeWindow {
        window: u32,
        change: WindowChange,
        area: Option<Area>,
    },
}

/// What a tool gives back to the model.
#[derive(Debug, Default)]
pub struct Output {
    pub text: String,
    /// A PNG file as Base64.
    pub image: Option<String>,
    /// Whether an action also shows what came of it.
    pub shows_state: bool,
}

impl From<String> for Output {
    fn from(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

/// Stops the input when the work is dropped, and lets go of all keys.
struct Release {
    stop: CancellationToken,
    session: Session,
    finished: bool,
}

impl Drop for Release {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.stop.cancel();
        let desktop = self.session.state().desktop.clone();
        if let Some(desktop) = desktop {
            // Not here, because this could wait for the system. The work does
            // the same at its end, for a key that it presses in this moment.
            let _ = std::thread::Builder::new()
                .name("handfast-release".into())
                .spawn(move || desktop.release_all());
        }
    }
}

impl Session {
    pub fn new(opener: Opener) -> Self {
        Self(Arc::new(Inner {
            opener,
            state: Mutex::default(),
        }))
    }

    /// Never held while something waits for the desktop.
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the session, which also turns accessibility off again. Waits up to
    /// `limit` for work that has not ended yet. Do not call this from an async
    /// task. Returns false if something still uses the session.
    pub fn close(&self, limit: Duration) -> bool {
        let desktop = {
            let mut state = self.state();
            state.ended = Some("The desktop session is closed.".into());
            state.desktop.take()
        };
        let Some(desktop) = desktop else { return true };
        let _ = desktop.release_all();
        let deadline = Instant::now() + limit;
        // The last owner closes it, and that must be this one, because nobody
        // waits for the others.
        while Arc::strong_count(&desktop) > 1 {
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(POLL);
        }
        true
    }

    /// What to ask the policy for. Fails if the model has not looked yet.
    pub fn action(&self, call: &Do) -> Result<Action, String> {
        let state = self.state();
        let window = |number: u32| state.window(number).map(target);
        Ok(match call {
            Do::ListWindows => Action::SeeWindows,
            Do::LookAtScreen { screen } => Action::SeeScreen(*screen),
            Do::LookAtWindow { window: number } => Action::SeeControls(window(*number)?),
            Do::UseControl { control, action } => {
                let (_, number, control) = state
                    .controls
                    .iter()
                    .find(|(number, ..)| number == control)
                    .ok_or("There is no such control. Use `look_at_window` first.")?;
                if !control.actions.contains(action) {
                    return Err(format!(
                        "This control can only do: {}.",
                        control.actions.join(", ")
                    ));
                }
                Action::UseControl {
                    target: window(*number)?,
                    role: control.role.clone(),
                    name: control.name.clone(),
                    action: action.clone(),
                }
            }
            Do::Click {
                x,
                y,
                button,
                double,
            } => {
                let shot = state
                    .shot
                    .as_ref()
                    .ok_or("Use `look_at_screen` first, positions are in its image.")?;
                let point = shot
                    .area
                    .point_from_image(*x, *y, shot.size)
                    .ok_or("This is outside the image.")?;
                let window = topmost(&shot.windows, point).ok_or("There is no window there.")?;
                Action::Click {
                    target: target(window),
                    button: format!("{button:?}").to_lowercase(),
                    double: *double,
                    x: point.x as i32,
                    y: point.y as i32,
                }
            }
            Do::Scroll {
                window: number,
                right,
                down,
            } => Action::Scroll {
                target: window(*number)?,
                right: (*right).clamp(-MOST_SCROLLING, MOST_SCROLLING),
                down: (*down).clamp(-MOST_SCROLLING, MOST_SCROLLING),
            },
            Do::TypeText {
                window: number,
                text,
            } => {
                let characters = text.chars().count();
                if text.is_empty() || characters > LONGEST_TEXT {
                    return Err(format!(
                        "The text must have 1 to {LONGEST_TEXT} characters."
                    ));
                }
                if text.contains(is_unsafe_to_type) {
                    return Err("The text must be one line of visible characters. \
                                Use `press_keys` for enter and tab."
                        .into());
                }
                let focused = state
                    .controls
                    .iter()
                    // Only what holds text. On a button, a space would press it.
                    .find(|(_, window, control)| {
                        window == number && control.focused && control.value.is_some()
                    });
                Action::Type {
                    target: window(*number)?,
                    into: focused.map(|(.., control)| name(control)),
                    characters,
                }
            }
            Do::PressKeys {
                window: number,
                keys,
            } => {
                let keys: Vec<String> = keys.iter().map(|key| key.to_lowercase()).collect();
                parse_keys(&keys)?;
                Action::Press {
                    target: window(*number)?,
                    keys,
                }
            }
            Do::ChangeWindow {
                window: number,
                change,
                area,
            } => Action::ChangeWindow {
                target: window(*number)?,
                change: match change {
                    WindowChange::Focus => Change::Focus,
                    WindowChange::Minimize => Change::Minimize,
                    WindowChange::Maximize => Change::Maximize,
                    WindowChange::Restore => Change::Restore,
                    WindowChange::Move if area.is_none() => {
                        return Err("`move` needs an `area`.".into());
                    }
                    WindowChange::Move => Change::Move,
                    WindowChange::Close => Change::Close,
                },
            },
        })
    }

    /// Does what the permit allows. Dropping this stops it.
    pub async fn run(&self, permit: Permit, call: &Do) -> Result<Output, String> {
        let stop = CancellationToken::new();
        let mut release = Release {
            stop: stop.clone(),
            session: self.clone(),
            finished: false,
        };
        let (session, call) = (self.clone(), call.clone());
        let work = tokio::task::spawn_blocking(move || {
            let action = permit.redeem();
            let desktop = session.desktop(&action)?;
            let work = Work {
                session: &session,
                desktop: &*desktop,
                stop: &stop,
            };
            let result = work.run(action, &call);
            if result.is_err() || stop.is_cancelled() {
                let _ = desktop.release_all();
            }
            result
        });
        let result = work.await;
        release.finished = true;
        result.unwrap_or_else(|error| Err(error.to_string()))
    }

    /// Only looking opens the session, because input needs something seen.
    fn desktop(&self, action: &Action) -> Result<Arc<dyn Desktop>, String> {
        {
            let state = self.state();
            if let Some(reason) = &state.ended {
                return Err(reason.clone());
            }
            if let Some(desktop) = &state.desktop {
                return Ok(Arc::clone(desktop));
            }
        }
        if !matches!(action, Action::SeeWindows | Action::SeeScreen(_)) {
            return Err("Use `list_windows` first.".into());
        }
        let opened = (self.0.opener)();
        let mut state = self.state();
        match opened {
            // It can have been closed while the user looked at the dialog.
            Ok(desktop) if state.ended.is_none() => {
                state.desktop = Some(Arc::clone(&desktop));
                Ok(desktop)
            }
            Ok(_) => Err("The desktop session is closed.".into()),
            // Asking the user again and again would not help.
            Err(error) => {
                let reason = format!("The desktop cannot be used in this task: {error}.");
                Err(state.ended.insert(reason).clone())
            }
        }
    }
}

/// One action, on a thread that may wait.
struct Work<'a> {
    session: &'a Session,
    desktop: &'a dyn Desktop,
    stop: &'a CancellationToken,
}

impl Work<'_> {
    fn run(&self, action: Action, call: &Do) -> Result<Output, String> {
        match (action, call) {
            (Action::SeeWindows, Do::ListWindows) => {
                self.settle()?;
                self.see_windows().map(Into::into)
            }
            (Action::SeeScreen(screen), Do::LookAtScreen { .. }) => self.see_screen(screen),
            (Action::SeeControls(target), Do::LookAtWindow { window }) => {
                self.see_controls(&target, *window).map(Into::into)
            }
            (action, call) => {
                let what = action.to_string();
                let result = self.input(action, call);
                let mut state = self.session.state();
                state.last_input = Some(Instant::now());
                drop(state);
                result?;
                let _ = self.settle();
                // Titles change with the input, for example to show that a file
                // is not saved. The next input needs the new one.
                let told = self.session.state().told.clone();
                let mut text = format!("Sent: {what}.");
                text.push_str(&self.changes(call));
                text.push_str("\nThis alone does not prove that it worked.");
                if let Ok(list) = self.see_windows()
                    && list != told
                {
                    text.push('\n');
                    text.push_str(&list);
                }
                Ok(text.into())
            }
        }
    }

    fn input(&self, action: Action, call: &Do) -> Result<(), String> {
        match (action, call) {
            (
                Action::UseControl {
                    target,
                    role,
                    name,
                    action,
                },
                Do::UseControl { control, .. },
            ) => {
                self.same_window(&target)?;
                let id = self.control_id(*control)?;
                let now = self.desktop.controls(&target.id).map_err(self.explain())?;
                let found = now.items.iter().find(|one| one.id == id);
                if !found.is_some_and(|one| one.enabled && one.role == role && one.name == name) {
                    return Err("The control changed. Look at the window again.".into());
                }
                self.go_on()?;
                self.desktop.invoke(&id, &action).map_err(self.explain())
            }
            (Action::Click { target, double, .. }, Do::Click { x, y, button, .. }) => {
                let shot = self.session.state().shot.clone();
                let shot = shot.ok_or("Use `look_at_screen` first.")?;
                let point = shot
                    .area
                    .point_from_image(*x, *y, shot.size)
                    .ok_or("This is outside the image.")?;
                self.to_front(&target)?;
                // A menu closes while the user answers in another window. Then
                // something else is at this place.
                std::thread::sleep(SETTLE_TIME);
                let now = self
                    .desktop
                    .frame(shot.screen, None, FRAME_TIME)
                    .map_err(self.explain())?;
                if !image::is_same_around(&shot.frame, &now, (*x, *y), shot.size) {
                    return Err(
                        "The screen looks different there now, so nothing was clicked. \
                                Look at it again. For menus, use `use_control` or keys."
                            .into(),
                    );
                }
                let windows = self.desktop.windows().map_err(self.explain())?;
                let same = topmost(&windows, point).is_some_and(|now| {
                    now.id == target.id
                        && shot
                            .windows
                            .iter()
                            .any(|then| then.id == now.id && then.area == now.area)
                });
                if !same {
                    return Err("The windows moved. Look at the screen again.".into());
                }
                let button = match button {
                    MouseButton::Left => Button::Left,
                    MouseButton::Right => Button::Right,
                    MouseButton::Middle => Button::Middle,
                };
                self.go_on()?;
                self.desktop.move_pointer(point).map_err(self.explain())?;
                for _ in 0..if double { 2 } else { 1 } {
                    self.go_on()?;
                    self.desktop.click(button).map_err(self.explain())?;
                }
                Ok(())
            }
            (
                Action::Scroll {
                    target,
                    right,
                    down,
                },
                Do::Scroll { .. },
            ) => {
                let window = self.to_front(&target)?;
                let Rect { x, y, size } = window.area;
                let middle = Point {
                    x: f64::from(x) + f64::from(size.width) / 2.0,
                    y: f64::from(y) + f64::from(size.height) / 2.0,
                };
                let windows = self.desktop.windows().map_err(self.explain())?;
                if topmost(&windows, middle).is_none_or(|top| top.id != target.id) {
                    return Err("Something covers the middle of the window.".into());
                }
                self.go_on()?;
                self.desktop.move_pointer(middle).map_err(self.explain())?;
                self.desktop.scroll(right, down).map_err(self.explain())
            }
            (Action::Type { target, into, .. }, Do::TypeText { text, .. }) => {
                self.to_front(&target)?;
                self.check_focus(&target, into.as_deref())?;
                let characters: Vec<char> = text.chars().collect();
                for (index, piece) in characters.chunks(PIECE).enumerate() {
                    if !self.is_active(&target)? {
                        return Err(format!(
                            "Another window came to the front after {} of {} characters.",
                            index * PIECE,
                            characters.len()
                        ));
                    }
                    self.go_on()?;
                    let piece: String = piece.iter().collect();
                    self.desktop.type_text(&piece).map_err(self.explain())?;
                }
                Ok(())
            }
            (Action::Press { target, keys }, Do::PressKeys { .. }) => {
                let keys = parse_keys(&keys)?;
                self.to_front(&target)?;
                self.go_on()?;
                self.desktop.shortcut(&keys).map_err(self.explain())
            }
            (Action::ChangeWindow { target, change }, Do::ChangeWindow { area, .. }) => {
                self.same_window(&target)?;
                let action = match (change, area) {
                    (Change::Focus, _) => WindowAction::Focus,
                    (Change::Minimize, _) => WindowAction::Minimize,
                    (Change::Maximize, _) => WindowAction::Maximize,
                    (Change::Restore, _) => WindowAction::Restore,
                    (Change::Close, _) => WindowAction::Close,
                    (Change::Move, Some(area)) => WindowAction::Move(Rect {
                        x: area.x,
                        y: area.y,
                        size: Size {
                            width: area.width,
                            height: area.height,
                        },
                    }),
                    (Change::Move, None) => return Err("`move` needs an `area`.".into()),
                };
                self.go_on()?;
                self.desktop
                    .control_window(&target.id, action)
                    .map_err(self.explain())?;
                std::thread::sleep(SETTLE_TIME);
                Ok(())
            }
            _ => Err("the approval was for something else".into()),
        }
    }

    fn see_windows(&self) -> Result<String, String> {
        let windows = self.desktop.windows().map_err(self.explain())?;
        let mut state = self.session.state();
        state.remember(windows);
        state.told = state.list();
        Ok(state.told.clone())
    }

    /// Which of the controls that the model knows have another value after an
    /// input. A wrong button or key is then noticed at once.
    fn changes(&self, call: &Do) -> String {
        let (window, id) = {
            let state = self.session.state();
            let window = match call {
                Do::UseControl { control, .. } => {
                    let known = state.controls.iter().find(|(number, ..)| number == control);
                    known.map(|(_, window, _)| *window)
                }
                Do::TypeText { window, .. }
                | Do::PressKeys { window, .. }
                | Do::Scroll { window, .. } => Some(*window),
                _ => None,
            };
            // Only if the model has looked into this window.
            let window = window.filter(|window| state.controls.iter().any(|one| one.1 == *window));
            match window.and_then(|window| Some((window, state.window(window).ok()?.id.clone()))) {
                Some(found) => found,
                None => return String::new(),
            }
        };
        let Ok(now) = self.desktop.controls(&id) else {
            return String::new();
        };
        let mut text = String::new();
        let mut count = 0;
        let mut state = self.session.state();
        for (number, _, known) in state.controls.iter_mut().filter(|one| one.1 == window) {
            let Some(new) = now.items.iter().find(|new| new.id == known.id) else {
                continue;
            };
            let old = known.value.as_deref().unwrap_or_default();
            let value = new.value.as_deref().unwrap_or_default();
            if (old == value && known.checked == new.checked) || new.is_password() {
                continue;
            }
            count += 1;
            if count > MOST_CHANGES {
                text.push_str("\nMore changed. Look at the window to see it.");
                break;
            }
            let _ = write!(text, "\nNow {number}: {}", name(new));
            if old != value {
                let short: String = value.chars().take(LONGEST_CHANGE).collect();
                let _ = write!(text, " = {short:?}");
                if short.len() < value.len() {
                    text.push_str(" and more");
                }
            }
            match new.checked {
                Some(true) => text.push_str(", checked"),
                Some(false) => text.push_str(", not checked"),
                None => {}
            }
            known.value.clone_from(&new.value);
            known.checked = new.checked;
        }
        text
    }

    fn see_screen(&self, number: usize) -> Result<Output, String> {
        self.settle()?;
        let screens = self.desktop.screens();
        let screen = screens
            .get(number)
            .ok_or_else(|| format!("There are {} screens, counted from 0.", screens.len()))?;
        // Before and after, because a window can open in between.
        self.visible_windows()?;
        let frame = self
            .desktop
            .frame(number, None, FRAME_TIME)
            .map_err(self.explain())?;
        let windows = self.visible_windows()?;
        self.go_on()?;
        let size = image::fitting(frame.size);
        // The model still has the last image, so the same one is not sent again.
        let last = self.session.state().shot.clone();
        let is_same = last.is_some_and(|last| {
            last.screen == number
                && last.area == screen.area
                && last.frame.size == frame.size
                && last.frame.rgba == frame.rgba
        });
        let image = if is_same {
            None
        } else {
            Some(image::encode(&frame, size)?)
        };
        let mut state = self.session.state();
        state.remember(windows.clone());
        state.shot = Some(Shot {
            screen: number,
            area: screen.area,
            frame: Arc::new(frame),
            size,
            windows,
        });
        Ok(Output {
            text: format!(
                "{} It has {}x{} pixels and shows screen {number} of {}.\n{}",
                if is_same {
                    "Nothing on the screen has changed, so the last image is still right."
                } else {
                    "The image follows."
                },
                size.width,
                size.height,
                screens.len(),
                state.list()
            ),
            image,
            shows_state: true,
        })
    }

    /// Fails if a window is visible that nobody may see.
    fn visible_windows(&self) -> Result<Vec<Window>, String> {
        let windows = self.desktop.windows().map_err(self.explain())?;
        if windows
            .iter()
            .any(|window| !window.minimized && target(window).is_private())
        {
            return Err(
                "A window that is off limits is open, such as a password manager. \
                        Ask the user to close it, or use `look_at_window`."
                    .into(),
            );
        }
        Ok(windows)
    }

    fn see_controls(&self, target: &Target, window: u32) -> Result<String, String> {
        self.settle()?;
        self.same_window(target)?;
        let controls = self.desktop.controls(&target.id).map_err(self.explain())?;
        let mut state = self.session.state();
        state.controls.retain(|(_, other, _)| *other != window);
        let mut list = format!("Controls of window {window}:");
        let mut complete = controls.complete;
        for control in controls.items {
            if list.len() > LONGEST_LIST {
                complete = false;
                break;
            }
            let number = state.number();
            let _ = write!(
                list,
                "\n{}{number}: {}",
                " ".repeat(control.depth.min(20)),
                name(&control)
            );
            if let Some(value) = control.value.as_deref().filter(|value| !value.is_empty()) {
                let short: String = value.chars().take(LONGEST_VALUE).collect();
                complete &= short.len() == value.len();
                let _ = write!(list, " = {short:?}");
            }
            match control.checked {
                Some(true) => list.push_str(", checked"),
                Some(false) => list.push_str(", not checked"),
                None => {}
            }
            if !control.enabled {
                list.push_str(", disabled");
            }
            if control.focused {
                list.push_str(", focused");
            }
            if !control.actions.is_empty() {
                let _ = write!(list, " [{}]", control.actions.join(", "));
            }
            state.controls.push((number, window, control));
        }
        if !complete {
            list.push_str("\n(Some of it is left out.)");
        }
        Ok(list)
    }

    fn control_id(&self, number: u32) -> Result<String, String> {
        let state = self.session.state();
        let found = state.controls.iter().find(|(other, ..)| *other == number);
        found
            .map(|(.., control)| control.id.clone())
            .ok_or_else(|| "The control is gone. Look at the window again.".into())
    }

    /// The window as it is now, if it is still the one that was allowed.
    fn same_window(&self, wanted: &Target) -> Result<Window, String> {
        self.desktop
            .windows()
            .map_err(self.explain())?
            .into_iter()
            .find(|window| target(window) == *wanted)
            .ok_or_else(|| "The window closed or changed. Use `list_windows` again.".into())
    }

    fn is_active(&self, target: &Target) -> Result<bool, String> {
        let windows = self.desktop.windows().map_err(self.explain())?;
        Ok(windows
            .iter()
            .any(|window| window.active && window.id == target.id))
    }

    /// Brings the window to the front and waits until it is there. After an
    /// approval, the terminal with the question is in front.
    fn to_front(&self, target: &Target) -> Result<Window, String> {
        let window = self.same_window(target)?;
        if window.active && !window.minimized {
            return Ok(window);
        }
        self.go_on()?;
        self.desktop
            .control_window(&target.id, WindowAction::Focus)
            .map_err(self.explain())?;
        let deadline = Instant::now() + FOCUS_TIME;
        loop {
            self.go_on()?;
            let window = self.same_window(target)?;
            if window.active && !window.minimized {
                return Ok(window);
            }
            if Instant::now() > deadline {
                return Err("The window did not come to the front, so nothing was sent.".into());
            }
            std::thread::sleep(POLL);
        }
    }

    /// Text must not go into a password box, or into another box than the one
    /// that was allowed.
    fn check_focus(&self, target: &Target, into: Option<&str>) -> Result<(), String> {
        let controls = match self.desktop.controls(&target.id) {
            Ok(controls) => controls.items,
            // The user has approved it without knowing the box.
            Err(_) if into.is_none() => return Ok(()),
            Err(error) => return Err(self.explain()(error)),
        };
        let focused: Vec<&Control> = controls.iter().filter(|control| control.focused).collect();
        if focused.iter().any(|control| control.is_password()) {
            return Err("This is a password box. Only the user types passwords.".into());
        }
        match into {
            Some(into) if !focused.iter().any(|control| name(control) == into) => {
                Err("Another control has the focus now. Look at the window again.".into())
            }
            _ => Ok(()),
        }
    }

    /// Waits until the last input can be seen.
    fn settle(&self) -> Result<(), String> {
        let last = self.session.state().last_input;
        if let Some(wait) = last.and_then(|last| SETTLE_TIME.checked_sub(last.elapsed())) {
            std::thread::sleep(wait);
        }
        self.go_on()
    }

    fn go_on(&self) -> Result<(), String> {
        if self.stop.is_cancelled() {
            return Err("stopped".into());
        }
        Ok(())
    }

    /// Remembers when the session has ended, so that no new permission dialog
    /// appears.
    fn explain(&self) -> impl Fn(Error) -> String {
        |error| {
            if matches!(error, Error::SessionClosed | Error::PermissionDenied) {
                let mut state = self.session.state();
                state.desktop = None;
                state.ended = Some(format!("The desktop cannot be used any more: {error}."));
            }
            format!("{error}.")
        }
    }
}

fn target(window: &Window) -> Target {
    Target {
        id: window.id.clone(),
        app: window.app.clone(),
        title: window.title.clone(),
        pid: window.pid,
    }
}

fn topmost(windows: &[Window], point: Point) -> Option<&Window> {
    windows
        .iter()
        .find(|window| !window.minimized && window.area.contains(point))
}

fn name(control: &Control) -> String {
    format!("{} {:?}", control.role, control.name)
}

/// Line breaks and other control characters could send or run something.
fn is_unsafe_to_type(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

fn parse_keys(names: &[String]) -> Result<Vec<Key>, String> {
    let keys: Vec<Key> = names
        .iter()
        .map(|name| parse_key(name).ok_or_else(|| format!("There is no key {name:?}.")))
        .collect::<Result<_, _>>()?;
    let is_modifier = |key: &Key| matches!(key, Key::Ctrl | Key::Shift | Key::Alt | Key::Meta);
    let (modifiers, others): (Vec<&Key>, Vec<&Key>) = keys.iter().partition(|key| is_modifier(key));
    // Several other keys would be a way to type past the rules for text.
    if others.len() != 1 || !keys.last().is_some_and(|key| !is_modifier(key)) {
        return Err("Use one key, after any of ctrl, shift, alt and meta.".into());
    }
    if matches!(others[..], [Key::Character(_)])
        && !modifiers.iter().any(|key| !matches!(key, Key::Shift))
    {
        return Err("Use `type_text` for text.".into());
    }
    Ok(keys)
}

fn parse_key(name: &str) -> Option<Key> {
    Some(match name {
        "ctrl" => Key::Ctrl,
        "shift" => Key::Shift,
        "alt" => Key::Alt,
        "meta" => Key::Meta,
        "enter" => Key::Enter,
        "escape" => Key::Escape,
        "tab" => Key::Tab,
        "space" => Key::Space,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "insert" => Key::Insert,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        _ => {
            let mut characters = name.chars();
            match (characters.next()?, characters.as_str()) {
                (c, "") if c.is_ascii_graphic() => Key::Character(c),
                ('f', number) => {
                    Key::Function(number.parse().ok().filter(|n| (1..=12).contains(n))?)
                }
                _ => return None,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_one_name_and_an_order() {
        let parse =
            |keys: &str| parse_keys(&keys.split('+').map(str::to_owned).collect::<Vec<_>>());
        assert_eq!(
            parse("ctrl+shift+s"),
            Ok(vec![Key::Ctrl, Key::Shift, Key::Character('s')])
        );
        assert_eq!(parse("f12"), Ok(vec![Key::Function(12)]));
        for keys in [
            "f13", "return", "a", "shift+a", "a+b", "s+ctrl", "ctrl", "f+1",
        ] {
            assert!(parse(keys).is_err(), "{keys}");
        }
    }
}
