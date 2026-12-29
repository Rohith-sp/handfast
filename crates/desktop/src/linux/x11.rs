//! Screen images, input and window control on X11 desktops.

use super::{
    accessibility::Accessibility,
    input::{key_code, track},
    lock::{LockState, LockWatch},
    system,
};
use crate::{
    Button, Controls, Desktop, Error, Frame, Key, Point, Rect, Result, Screen, Size, Window,
    WindowAction,
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread::JoinHandle,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    errors::{ConnectionError, ReplyError},
    protocol::{
        randr::ConnectionExt as _,
        xfixes::ConnectionExt as _,
        xproto::{
            Atom, AtomEnum, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ClientMessageEvent,
            ConnectionExt as _, EventMask, ImageFormat, ImageOrder, KEY_PRESS_EVENT,
            KEY_RELEASE_EVENT, KeyButMask, MOTION_NOTIFY_EVENT,
        },
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

/// How often to look for a change while waiting for a new image.
const FRAME_INTERVAL: Duration = Duration::from_millis(30);
/// Apps look up what a key means only when they handle its press, so a key gets
/// a new meaning only after they had time to catch up.
const REMAP_DELAY: Duration = Duration::from_millis(100);
/// X11 key codes are the kernel's codes plus this.
const KEY_OFFSET: u32 = 8;
const SHIFT: u8 = 42 + KEY_OFFSET as u8;
const CAPS_LOCK: u8 = 58 + KEY_OFFSET as u8;
/// From the window manager specification: a request on behalf of the user.
const FROM_USER: u32 = 2;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        UTF8_STRING,
        WM_CHANGE_STATE,
        _NET_ACTIVE_WINDOW,
        _NET_CLIENT_LIST_STACKING,
        _NET_CLOSE_WINDOW,
        _NET_FRAME_EXTENTS,
        _NET_MOVERESIZE_WINDOW,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_WM_STATE,
        _NET_WM_STATE_HIDDEN,
        _NET_WM_STATE_MAXIMIZED_HORZ,
        _NET_WM_STATE_MAXIMIZED_VERT,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DESKTOP,
        _NET_WM_WINDOW_TYPE_DOCK,
    }
}

fn failed(error: impl Into<ReplyError>) -> Error {
    match error.into() {
        ReplyError::ConnectionError(ConnectionError::IoError(_)) => Error::SessionClosed,
        error => system("the X server refused a request", error),
    }
}

pub struct X11 {
    screens: Vec<Screen>,
    /// The newest image of each screen.
    frames: Vec<Mutex<Option<Frame>>>,
    server: Arc<Server>,
    accessibility: Accessibility,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

struct Server {
    connection: RustConnection,
    root: u32,
    atoms: Atoms,
    held: Mutex<Held>,
    locked: LockState,
}

#[derive(Default)]
struct Held {
    /// Kernel key codes in the order they were pressed.
    keys: Vec<u32>,
    buttons: Vec<u32>,
    /// Spare key codes that handfast gave a character, least recent first.
    borrowed: Vec<u8>,
}

impl X11 {
    pub fn open() -> Result<Self> {
        let (connection, number) =
            x11rb::connect(None).map_err(|error| system("could not reach the X server", error))?;
        let setup = connection.setup();
        let screen = &setup.roots[number];
        let root = screen.root;
        let plain = setup.image_byte_order == ImageOrder::LSB_FIRST
            && setup
                .pixmap_formats
                .iter()
                .any(|format| format.depth == screen.root_depth && format.bits_per_pixel == 32)
            && screen
                .allowed_depths
                .iter()
                .flat_map(|depth| &depth.visuals)
                .any(|visual| {
                    visual.visual_id == screen.root_visual && visual.red_mask == 0xff0000
                });
        if !plain {
            return Err(Error::Unsupported("this X11 color format".into()));
        }
        let atoms = Atoms::new(&connection)
            .map_err(failed)?
            .reply()
            .map_err(failed)?;
        let versions = || -> std::result::Result<(), ReplyError> {
            connection.xtest_get_version(2, 2)?.reply()?;
            connection.xfixes_query_version(4, 0)?.reply()?;
            connection.randr_query_version(1, 5)?.reply()?;
            Ok(())
        };
        versions().map_err(|error| system("the X server lacks an extension", error))?;
        let mut screens = Vec::new();
        let monitors = connection
            .randr_get_monitors(root, true)
            .map_err(failed)?
            .reply()
            .map_err(failed)?;
        for monitor in monitors.monitors {
            let name = connection
                .get_atom_name(monitor.name)
                .map_err(failed)?
                .reply()
                .map_err(failed)?;
            screens.push(Screen {
                name: String::from_utf8_lossy(&name.name).into_owned(),
                area: Rect {
                    x: monitor.x.into(),
                    y: monitor.y.into(),
                    size: Size {
                        width: monitor.width.into(),
                        height: monitor.height.into(),
                    },
                },
            });
        }
        if screens.is_empty() {
            return Err(Error::Missing("a screen"));
        }

        let (stop, stopped) = oneshot::channel();
        let (opened, result) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("handfast-x11".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                match runtime {
                    Ok(runtime) => runtime.block_on(async {
                        let watch = LockWatch::start().await.ok();
                        let server = Arc::new(Server {
                            connection,
                            root,
                            atoms,
                            held: Mutex::default(),
                            locked: watch.as_ref().map(LockWatch::state).unwrap_or_default(),
                        });
                        serve(server, watch, opened, stopped).await;
                    }),
                    Err(error) => {
                        let _ = opened.send(Err(system("could not start the session", error)));
                    }
                }
            })
            .map_err(|error| system("could not start the session thread", error))?;
        let (server, accessibility) = result.recv().map_err(|_| Error::SessionClosed)??;
        Ok(Self {
            frames: screens.iter().map(|_| Mutex::default()).collect(),
            screens,
            server,
            accessibility,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    fn capture(&self, area: Rect) -> Result<Vec<u8>> {
        let Size { width, height } = area.size;
        let connection = &self.server.connection;
        // Monitor sizes and positions came from 16-bit numbers.
        let image = connection.get_image(
            ImageFormat::Z_PIXMAP,
            self.server.root,
            area.x as i16,
            area.y as i16,
            width as u16,
            height as u16,
            u32::MAX,
        );
        let cursor = connection.xfixes_get_cursor_image().map_err(failed)?;
        let mut rgba = image.map_err(failed)?.reply().map_err(failed)?.data;
        let (pixels, _) = rgba.as_chunks_mut::<4>();
        for pixel in &mut *pixels {
            let [blue, green, red, _] = *pixel;
            *pixel = [red, green, blue, 255];
        }
        // The server leaves the cursor out of images.
        let cursor = cursor.reply().map_err(failed)?;
        let left = i32::from(cursor.x) - i32::from(cursor.xhot) - area.x;
        let top = i32::from(cursor.y) - i32::from(cursor.yhot) - area.y;
        let row = usize::from(cursor.width).max(1);
        for (index, color) in cursor.cursor_image.iter().enumerate() {
            let (x, y) = (left + (index % row) as i32, top + (index / row) as i32);
            if (0..width as i32).contains(&x) && (0..height as i32).contains(&y) {
                let [blue, green, red, alpha] = color.to_le_bytes();
                if let Some(under) = pixels.get_mut(y as usize * width as usize + x as usize) {
                    // The cursor's colours are already multiplied by its alpha.
                    for (under, over) in under.iter_mut().zip([red, green, blue]) {
                        let kept = u16::from(*under) * u16::from(255 - alpha) / 255;
                        *under = over.saturating_add(kept as u8);
                    }
                }
            }
        }
        Ok(rgba)
    }
}

/// Watches the lock state until `stopped` fires, then cleans up.
async fn serve(
    server: Arc<Server>,
    mut watch: Option<LockWatch>,
    opened: mpsc::Sender<Result<(Arc<Server>, Accessibility)>>,
    mut stopped: oneshot::Receiver<()>,
) {
    let accessibility = Accessibility::new();
    if opened
        .send(Ok((server.clone(), accessibility.clone())))
        .is_err()
    {
        return;
    }
    loop {
        tokio::select! {
            _ = &mut stopped => break,
            locked = LockWatch::next(&mut watch) => match locked {
                Some(true) => { let _ = server.release_all(); }
                Some(false) => {}
                None => {
                    // Without news, assume the worst.
                    server.locked.assume_locked();
                    watch = None;
                }
            },
        }
    }
    accessibility.close_in_time().await;
}

impl Drop for X11 {
    fn drop(&mut self) {
        let _ = self.server.release_all();
        let _ = self.server.return_keys();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Desktop for X11 {
    fn screens(&self) -> &[Screen] {
        &self.screens
    }
    fn locked(&self) -> Result<bool> {
        self.server.locked.reported()
    }

    fn frame(&self, screen: usize, after: Option<u64>, timeout: Duration) -> Result<Frame> {
        let deadline = Instant::now() + timeout;
        let missing = || Error::OffScreen(format!("screen {screen}"));
        let area = self.screens.get(screen).ok_or_else(missing)?.area;
        let newest = self.frames.get(screen).ok_or_else(missing)?;
        loop {
            {
                let mut newest = newest.lock().unwrap_or_else(PoisonError::into_inner);
                let rgba = self.capture(area)?;
                let sequence = match &*newest {
                    Some(last) if last.rgba == rgba => last.sequence,
                    Some(last) => last.sequence + 1,
                    None => 1,
                };
                let frame = Frame {
                    size: area.size,
                    rgba,
                    sequence,
                };
                *newest = Some(frame.clone());
                if after.is_none_or(|after| sequence > after) {
                    return Ok(frame);
                }
            }
            if Instant::now() + FRAME_INTERVAL > deadline {
                return Err(Error::NoFrame);
            }
            std::thread::sleep(FRAME_INTERVAL);
        }
    }

    fn move_pointer(&self, to: Point) -> Result<()> {
        let _held = self.server.unlocked()?;
        if !self.screens.iter().any(|screen| screen.area.contains(to)) {
            return Err(Error::OffScreen(format!("{}, {}", to.x, to.y)));
        }
        let (x, y) = (to.x.floor() as i16, to.y.floor() as i16);
        self.server.fake(MOTION_NOTIFY_EVENT, 0, x, y)?;
        self.server.finish()
    }

    fn button(&self, button: Button, pressed: bool) -> Result<()> {
        let code = match button {
            Button::Left => 1,
            Button::Middle => 2,
            Button::Right => 3,
        };
        let mut held = self.server.unlocked()?;
        track(&mut held.buttons, code, pressed);
        self.server.press_button(code, pressed)?;
        self.server.finish()
    }

    fn scroll(&self, right: i32, down: i32) -> Result<()> {
        // X11 reports wheel steps as clicks of buttons 4 to 7.
        let _held = self.server.unlocked()?;
        for (steps, back, forward) in [(down, 4, 5), (right, 6, 7)] {
            let button = if steps < 0 { back } else { forward };
            for _ in 0..steps.unsigned_abs() {
                self.server.press_button(button, true)?;
                self.server.press_button(button, false)?;
            }
        }
        self.server.finish()
    }

    fn key(&self, key: Key, pressed: bool) -> Result<()> {
        let code = key_code(key).ok_or(Error::UnknownKey(key))?;
        let mut held = self.server.unlocked()?;
        track(&mut held.keys, code, pressed);
        self.server.press_key((code + KEY_OFFSET) as u8, pressed)?;
        self.server.finish()
    }

    fn type_text(&self, text: &str) -> Result<()> {
        self.server.type_text(text)
    }
    fn release_all(&self) -> Result<()> {
        self.server.release_all()
    }

    fn windows(&self) -> Result<Vec<Window>> {
        self.server.locked.check()?;
        self.server.windows()
    }
    fn control_window(&self, id: &str, action: WindowAction) -> Result<()> {
        self.server.locked.check()?;
        self.server.control(id, action)
    }
    fn controls(&self, window: &str) -> Result<Controls> {
        let controls = self.accessibility.controls(self.windows()?, window)?;
        // Reading takes a while, so the screen may have been locked meanwhile.
        self.server.locked.check()?;
        Ok(controls)
    }
    fn invoke(&self, control: &str, action: &str) -> Result<()> {
        self.server.locked.check()?;
        self.accessibility.invoke(control, action)
    }
}

impl Server {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The held keys, for sending input. The lock flag is set before
    /// `release_all` runs and is read here while holding the keys, so nothing
    /// can be pressed on the lock screen after that.
    fn unlocked(&self) -> Result<MutexGuard<'_, Held>> {
        let held = self.held();
        self.locked.check()?;
        Ok(held)
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<()> {
        self.connection
            .xtest_fake_input(kind, detail, CURRENT_TIME, self.root, x, y, 0)
            .map(drop)
            .map_err(failed)
    }

    fn press_key(&self, code: u8, pressed: bool) -> Result<()> {
        let kind = if pressed {
            KEY_PRESS_EVENT
        } else {
            KEY_RELEASE_EVENT
        };
        self.fake(kind, code, 0, 0)
    }

    fn press_button(&self, button: u32, pressed: bool) -> Result<()> {
        let kind = if pressed {
            BUTTON_PRESS_EVENT
        } else {
            BUTTON_RELEASE_EVENT
        };
        self.fake(kind, button as u8, 0, 0)
    }

    /// Waits until the server has handled everything sent so far.
    fn finish(&self) -> Result<()> {
        self.connection.sync().map_err(failed)
    }

    fn release_all(&self) -> Result<()> {
        let mut held = self.held();
        for code in std::mem::take(&mut held.keys).into_iter().rev() {
            self.press_key((code + KEY_OFFSET) as u8, false)?;
        }
        for button in std::mem::take(&mut held.buttons).into_iter().rev() {
            self.press_button(button, false)?;
        }
        self.finish()
    }

    /// X11 can only press keys. Characters that the current layout has are typed
    /// with their own keys. The others are put on key codes that the keyboard
    /// does not use.
    fn type_text(&self, text: &str) -> Result<()> {
        let symbols: Vec<u32> = text.chars().map(key_symbol).collect();
        let mut rest = symbols.as_slice();
        while !rest.is_empty() {
            let mut held = self.unlocked()?;
            let modifiers = self
                .connection
                .query_pointer(self.root)
                .map_err(failed)?
                .reply()
                .map_err(failed)?
                .mask;
            // Bits 13 and 14 number the active layout. The list of keys that
            // the server gives out starts with the first one.
            let first_layout = u16::from(modifiers) >> 13 & 0b11 == 0;
            // A held Shift would change the layout's keys, but not spare ones.
            let own_keys = first_layout && !modifiers.contains(KeyButMask::SHIFT);
            let keys = self.assign(&mut held.borrowed, rest, own_keys)?;
            let toggle_caps = || -> Result<()> {
                if modifiers.contains(KeyButMask::LOCK) {
                    self.press_key(CAPS_LOCK, true)?;
                    self.press_key(CAPS_LOCK, false)?;
                }
                Ok(())
            };
            toggle_caps()?;
            for (code, shift) in &keys {
                if *shift {
                    self.press_key(SHIFT, true)?;
                }
                self.press_key(*code, true)?;
                self.press_key(*code, false)?;
                if *shift {
                    self.press_key(SHIFT, false)?;
                }
            }
            toggle_caps()?;
            self.finish()?;
            drop(held);
            rest = &rest[keys.len()..];
            if !rest.is_empty() {
                // Sleep without the lock, so a stop request is never held up.
                std::thread::sleep(REMAP_DELAY);
            }
        }
        Ok(())
    }

    /// Key codes, and whether they need Shift, for as many of the first
    /// `symbols` as the spare keys allow. `own_keys` allows the layout's keys.
    fn assign(
        &self,
        borrowed: &mut Vec<u8>,
        symbols: &[u32],
        own_keys: bool,
    ) -> Result<Vec<(u8, bool)>> {
        let (first, last) = {
            let setup = self.connection.setup();
            (setup.min_keycode, setup.max_keycode)
        };
        // Read every time, because the user can switch layouts.
        let map = self
            .connection
            .get_keyboard_mapping(first, last - first + 1)
            .map_err(failed)?
            .reply()
            .map_err(failed)?;
        let width = usize::from(map.keysyms_per_keycode).max(1);
        let mut layout = HashMap::new();
        let mut spare: Vec<(u8, u32)> = Vec::new();
        for (code, symbols) in (first..=last).zip(map.keysyms.chunks(width)) {
            if symbols.iter().all(|symbol| *symbol == NONE) {
                borrowed.retain(|other| *other != code);
                borrowed.insert(0, code);
                spare.push((code, NONE));
            } else if borrowed.contains(&code) {
                spare.push((code, symbols[0]));
            } else if own_keys {
                for (symbol, shift) in symbols.iter().zip([false, true]) {
                    layout.entry(*symbol).or_insert((code, shift));
                }
            }
        }
        borrowed.retain(|code| spare.iter().any(|(other, _)| other == code));

        let mut keys = Vec::new();
        let mut used = Vec::new();
        let mut changed = BTreeMap::new();
        for symbol in symbols {
            if let Some(key) = layout.get(symbol) {
                keys.push(*key);
                continue;
            }
            let code = match spare.iter().find(|(_, has)| has == symbol) {
                Some((code, _)) => *code,
                None => {
                    let free = borrowed.iter().copied().find(|code| !used.contains(code));
                    let Some(code) = free else { break };
                    if let Some(entry) = spare.iter_mut().find(|(other, _)| *other == code) {
                        entry.1 = *symbol;
                    }
                    changed.insert(code, *symbol);
                    code
                }
            };
            borrowed.retain(|other| *other != code);
            borrowed.push(code);
            used.push(code);
            keys.push((code, false));
        }
        if keys.is_empty() {
            return Err(Error::Missing("a spare key for typing text"));
        }
        self.give_meanings(&changed)?;
        Ok(keys)
    }

    /// Changes what keys mean. Every request makes every app read the whole
    /// keyboard again, so neighbouring keys go together.
    fn give_meanings(&self, keys: &BTreeMap<u8, u32>) -> Result<()> {
        let keys: Vec<_> = keys.iter().collect();
        for run in keys.chunk_by(|(one, _), (next, _)| **one + 1 == **next) {
            let symbols: Vec<u32> = run.iter().flat_map(|(_, s)| [**s, **s]).collect();
            self.connection
                .change_keyboard_mapping(run.len() as u8, *run[0].0, 2, &symbols)
                .map_err(failed)?;
        }
        Ok(())
    }

    /// Makes the borrowed key codes unused again.
    fn return_keys(&self) -> Result<()> {
        let borrowed = std::mem::take(&mut self.held().borrowed);
        if borrowed.is_empty() {
            return Ok(());
        }
        std::thread::sleep(REMAP_DELAY);
        self.give_meanings(&borrowed.into_iter().map(|code| (code, NONE)).collect())?;
        self.finish()
    }

    /// Reads a list property, or an empty list if the window lacks it.
    fn numbers(
        &self,
        window: u32,
        name: Atom,
        kind: AtomEnum,
    ) -> std::result::Result<Vec<u32>, ReplyError> {
        let reply = self
            .connection
            .get_property(false, window, name, kind, 0, 4096)?
            .reply()?;
        Ok(reply.value32().map(Iterator::collect).unwrap_or_default())
    }

    fn text(
        &self,
        window: u32,
        name: impl Into<Atom>,
        kind: impl Into<Atom>,
    ) -> std::result::Result<Vec<u8>, ReplyError> {
        let reply = self
            .connection
            .get_property(false, window, name, kind, 0, 4096)?
            .reply()?;
        Ok(reply.value)
    }

    /// Client windows from back to front.
    fn clients(&self) -> Result<Vec<u32>> {
        let atoms = &self.atoms;
        let clients = self
            .numbers(self.root, atoms._NET_CLIENT_LIST_STACKING, AtomEnum::WINDOW)
            .map_err(failed)?;
        if clients.is_empty() {
            // An empty desktop still has the property that names the active one.
            let active = self
                .connection
                .get_property(
                    false,
                    self.root,
                    atoms._NET_ACTIVE_WINDOW,
                    AtomEnum::ANY,
                    0,
                    1,
                )
                .map_err(failed)?
                .reply()
                .map_err(failed)?;
            if active.type_ == NONE {
                return Err(Error::Missing("window control"));
            }
        }
        Ok(clients)
    }

    /// Windows from front to back.
    fn windows(&self) -> Result<Vec<Window>> {
        let active = self
            .numbers(self.root, self.atoms._NET_ACTIVE_WINDOW, AtomEnum::WINDOW)
            .map_err(failed)?;
        let mut windows = Vec::new();
        for id in self.clients()?.into_iter().rev() {
            match self.describe(id, active.contains(&id)) {
                Ok(window) => windows.extend(window),
                // It closed in the meantime.
                Err(ReplyError::X11Error(_)) => {}
                Err(error) => return Err(failed(error)),
            }
        }
        Ok(windows)
    }

    fn describe(&self, id: u32, active: bool) -> std::result::Result<Option<Window>, ReplyError> {
        let atoms = &self.atoms;
        let kinds = self.numbers(id, atoms._NET_WM_WINDOW_TYPE, AtomEnum::ATOM)?;
        if kinds.iter().any(|kind| {
            [
                atoms._NET_WM_WINDOW_TYPE_DESKTOP,
                atoms._NET_WM_WINDOW_TYPE_DOCK,
            ]
            .contains(kind)
        }) {
            return Ok(None);
        }
        let mut title = self.text(id, atoms._NET_WM_NAME, atoms.UTF8_STRING)?;
        if title.is_empty() {
            title = self.text(id, AtomEnum::WM_NAME, AtomEnum::ANY)?;
        }
        // Two names, each ending in a zero byte. The second is the app.
        let class = self.text(id, AtomEnum::WM_CLASS, AtomEnum::STRING)?;
        let app = class.split(|byte| *byte == 0).nth(1).unwrap_or_default();
        let state = self.numbers(id, atoms._NET_WM_STATE, AtomEnum::ATOM)?;
        let size = self.connection.get_geometry(id)?.reply()?;
        let corner = self
            .connection
            .translate_coordinates(id, self.root, 0, 0)?
            .reply()?;
        let [left, right, top, bottom] = self.borders(id)?;
        Ok(Some(Window {
            id: id.to_string(),
            title: String::from_utf8_lossy(&title).into_owned(),
            app: String::from_utf8_lossy(app).into_owned(),
            pid: self
                .numbers(id, atoms._NET_WM_PID, AtomEnum::CARDINAL)?
                .first()
                .copied(),
            area: Rect {
                x: i32::from(corner.dst_x) - left as i32,
                y: i32::from(corner.dst_y) - top as i32,
                size: Size {
                    width: u32::from(size.width) + left + right,
                    height: u32::from(size.height) + top + bottom,
                },
            },
            active,
            minimized: state.contains(&atoms._NET_WM_STATE_HIDDEN),
        }))
    }

    /// The widths of the title bar and edges: left, right, top, bottom.
    fn borders(&self, id: u32) -> std::result::Result<[u32; 4], ReplyError> {
        let borders = self.numbers(id, self.atoms._NET_FRAME_EXTENTS, AtomEnum::CARDINAL)?;
        let borders = <[u32; 4]>::try_from(borders).unwrap_or_default();
        // Window coordinates are 16-bit, so anything larger is nonsense.
        Ok(borders.map(|border| border.min(i16::MAX as u32)))
    }

    fn control(&self, id: &str, action: WindowAction) -> Result<()> {
        let window = id
            .parse()
            .ok()
            .filter(|id| self.clients().is_ok_and(|open| open.contains(id)))
            .ok_or(Error::Missing("that window"))?;
        let atoms = &self.atoms;
        let ask = |kind, data| self.ask(window, kind, data);
        let focus = || ask(atoms._NET_ACTIVE_WINDOW, [FROM_USER, CURRENT_TIME, 0, 0, 0]);
        let maximize = |on: bool| {
            let (vertical, horizontal) = (
                atoms._NET_WM_STATE_MAXIMIZED_VERT,
                atoms._NET_WM_STATE_MAXIMIZED_HORZ,
            );
            ask(
                atoms._NET_WM_STATE,
                [on.into(), vertical, horizontal, FROM_USER, 0],
            )
        };
        let unminimize = || -> Result<()> {
            let state = self
                .numbers(window, atoms._NET_WM_STATE, AtomEnum::ATOM)
                .map_err(failed)?;
            if state.contains(&atoms._NET_WM_STATE_HIDDEN) {
                focus()?;
            }
            Ok(())
        };
        match action {
            WindowAction::Focus => focus()?,
            // 3 is the "iconic" state.
            WindowAction::Minimize => ask(atoms.WM_CHANGE_STATE, [3, 0, 0, 0, 0])?,
            WindowAction::Maximize => {
                unminimize()?;
                maximize(true)?;
            }
            WindowAction::Restore => {
                unminimize()?;
                maximize(false)?;
            }
            WindowAction::Close => {
                ask(atoms._NET_CLOSE_WINDOW, [CURRENT_TIME, FROM_USER, 0, 0, 0])?;
            }
            WindowAction::Move(area) => {
                maximize(false)?;
                let [left, right, top, bottom] = self.borders(window).map_err(failed)?;
                // Both the size and the position are those of the inside.
                // Openbox gets positions of the outer corner wrong.
                let width = area.size.width.saturating_sub(left + right).max(1);
                let height = area.size.height.saturating_sub(top + bottom).max(1);
                let x = area.x.saturating_add(left as i32);
                let y = area.y.saturating_add(top as i32);
                // 10 means the inside. The next four bits set all four numbers.
                let flags = 10 | 0b1111 << 8 | FROM_USER << 12;
                ask(
                    atoms._NET_MOVERESIZE_WINDOW,
                    [flags, x as u32, y as u32, width, height],
                )?;
            }
        }
        self.finish()
    }

    /// Sends a request about a window to the window manager.
    fn ask(&self, window: u32, kind: Atom, data: [u32; 5]) -> Result<()> {
        let event = ClientMessageEvent::new(32, window, kind, data);
        self.connection
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                event,
            )
            .map(drop)
            .map_err(failed)
    }
}

/// The X11 number for a character.
fn key_symbol(c: char) -> u32 {
    match c {
        '\n' | '\r' => 0xff0d,
        '\t' => 0xff09,
        ' '..='~' | '\u{a0}'..='\u{ff}' => c.into(),
        _ => 0x0100_0000 | u32::from(c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_become_key_symbols() {
        for (c, symbol) in [
            ('a', 0x61),
            ('é', 0xe9),
            ('₹', 0x0100_20b9),
            ('🙂', 0x0101_f642),
            ('\n', 0xff0d),
        ] {
            assert_eq!(key_symbol(c), symbol, "{c:?}");
        }
    }
}
