//! One desktop portal session that carries both screen images and input.

use super::{
    accessibility::Accessibility, capture::Capture, input::Input, kwin::Kwin, lock::LockWatch,
    system,
};
use crate::{
    Button, Controls, Desktop, Error, Frame, Key, Point, Rect, Result, Screen, Size, Window,
    WindowAction,
};
use ashpd::desktop::{
    PersistMode, ResponseError, Session,
    remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions},
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
};
use futures_util::StreamExt;
use reis::{ei, tokio::EiConvertEventStream};
use std::{
    fs,
    io::{ErrorKind, Write},
    os::unix::{fs::OpenOptionsExt, net::UnixStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::Duration,
};
use tokio::sync::oneshot;

pub struct Portal {
    screens: Vec<Screen>,
    capture: Capture,
    input: Arc<Input>,
    kwin: Option<Kwin>,
    accessibility: Accessibility,
    /// Missing if the system does not report it.
    locked: Option<Arc<AtomicBool>>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

struct Opened {
    screens: Vec<Screen>,
    capture: Capture,
    input: Arc<Input>,
    kwin: Option<Kwin>,
    accessibility: Accessibility,
    /// Missing if the system does not report it.
    locked: Option<Arc<AtomicBool>>,
}

impl Portal {
    pub fn open(state_dir: &Path) -> Result<Self> {
        let token = state_dir.join("portal-token");
        let (stop, stopped) = oneshot::channel();
        let (opened, result) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("handfast-portal".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                match runtime {
                    Ok(runtime) => runtime.block_on(serve(token, opened, stopped)),
                    Err(error) => {
                        let _ = opened.send(Err(system("could not start the portal", error)));
                    }
                }
            })
            .map_err(|error| system("could not start the portal thread", error))?;
        let opened = result.recv().map_err(|_| Error::SessionClosed)??;
        Ok(Self {
            screens: opened.screens,
            capture: opened.capture,
            input: opened.input,
            kwin: opened.kwin,
            accessibility: opened.accessibility,
            locked: opened.locked,
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

impl Portal {
    /// Keeps the contents of windows hidden behind the lock screen. `Input`
    /// makes its own check.
    fn unlocked(&self) -> Result<()> {
        match &self.locked {
            Some(locked) if locked.load(Ordering::SeqCst) => Err(Error::Locked),
            _ => Ok(()),
        }
    }

    fn window_control(&self) -> Result<&Kwin> {
        self.kwin
            .as_ref()
            .ok_or(Error::Missing("window control, which needs KDE on Wayland"))
    }
}

impl Drop for Portal {
    fn drop(&mut self) {
        let _ = self.input.release_all();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Desktop for Portal {
    fn screens(&self) -> &[Screen] {
        &self.screens
    }
    fn locked(&self) -> Result<bool> {
        self.locked
            .as_ref()
            .map(|locked| locked.load(Ordering::SeqCst))
            .ok_or(Error::Missing("the state of the lock screen"))
    }
    fn frame(&self, screen: usize, after: Option<u64>, timeout: Duration) -> Result<Frame> {
        self.capture.frame(screen, after, timeout)
    }
    fn move_pointer(&self, to: Point) -> Result<()> {
        self.input.move_pointer(to)
    }
    fn button(&self, button: Button, pressed: bool) -> Result<()> {
        self.input.button(button, pressed)
    }
    fn scroll(&self, right: i32, down: i32) -> Result<()> {
        self.input.scroll(right, down)
    }
    fn key(&self, key: Key, pressed: bool) -> Result<()> {
        self.input.key(key, pressed)
    }
    fn type_text(&self, text: &str) -> Result<()> {
        self.input.type_text(text)
    }
    fn release_all(&self) -> Result<()> {
        self.input.release_all()
    }
    fn windows(&self) -> Result<Vec<Window>> {
        self.unlocked()?;
        self.window_control()?.windows()
    }
    fn control_window(&self, id: &str, action: WindowAction) -> Result<()> {
        self.unlocked()?;
        self.window_control()?.control(id, action)
    }
    fn controls(&self, window: &str) -> Result<Controls> {
        let mut open = self.windows()?;
        let index = open.iter().position(|open| open.id == window);
        let window = open.swap_remove(index.ok_or(Error::Missing("that window"))?);
        open.retain(|other| other.pid == window.pid);
        let others = open.into_iter().map(|other| other.title).collect();
        let controls = self.accessibility.controls(window, others)?;
        // Reading takes a while, so the screen may have been locked meanwhile.
        self.unlocked()?;
        Ok(controls)
    }
    fn invoke(&self, control: &str, action: &str) -> Result<()> {
        self.unlocked()?;
        self.accessibility.invoke(control, action)
    }
}

/// Opens the session, reports the outcome, then follows input devices until the
/// session ends or `stopped` fires.
async fn serve(
    token: PathBuf,
    opened: mpsc::Sender<Result<Opened>>,
    mut stopped: oneshot::Receiver<()>,
) {
    let mut lock = LockWatch::start().await.ok();
    let locked = lock.as_ref().map(LockWatch::state);
    let (ready, session, mut events) = match connect(&token, locked).await {
        Ok(parts) => parts,
        Err(error) => {
            let _ = opened.send(Err(error));
            return;
        }
    };
    let input = ready.input.clone();
    let accessibility = ready.accessibility.clone();
    let closed = session.receive_closed().await;
    if opened.send(Ok(ready)).is_ok()
        && let Ok(mut closed) = closed
    {
        loop {
            tokio::select! {
                _ = &mut stopped => break,
                _ = closed.next() => break,
                locked = async {
                    match &mut lock {
                        Some(lock) => lock.changed().await,
                        None => std::future::pending().await,
                    }
                } => match locked {
                    Some(true) => { let _ = input.release_all(); }
                    Some(false) => {}
                    None => break,
                },
                event = events.next() => match event {
                    Some(Ok(event)) => if input.handle(event).is_err() { break },
                    _ => break,
                },
            }
        }
    }
    input.close();
    let _ = tokio::time::timeout(Duration::from_secs(8), accessibility.close()).await;
    let _ = session.close().await;
}

async fn connect(
    token: &Path,
    locked: Option<Arc<AtomicBool>>,
) -> Result<(Opened, Session<RemoteDesktop>, EiConvertEventStream)> {
    let portal = |error| match error {
        ashpd::Error::Response(ResponseError::Cancelled) => Error::PermissionDenied,
        error => system("the desktop portal failed", error),
    };
    // `RemoteDesktop::new` would share one connection for the whole process,
    // tied to the runtime of the first session. A later session would hang.
    let bus = zbus::Connection::session()
        .await
        .map_err(|error| system("could not reach the session bus", error))?;
    let remote = RemoteDesktop::with_connection(bus.clone())
        .await
        .map_err(portal)?;
    let screencast = Screencast::with_connection(bus).await.map_err(portal)?;
    let session = remote
        .create_session(Default::default())
        .await
        .map_err(portal)?;
    let saved = match fs::read_to_string(token) {
        Ok(saved) => Some(saved),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(system("could not read the saved permission", error)),
    };
    // Persistence for a combined session belongs to the RemoteDesktop portal.
    let devices = SelectDevicesOptions::default()
        .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER)
        .set_persist_mode(PersistMode::ExplicitlyRevoked)
        .set_restore_token(saved.as_deref());
    remote
        .select_devices(&session, devices)
        .await
        .map_err(portal)?;
    let sources = SelectSourcesOptions::default()
        .set_cursor_mode(CursorMode::EMBEDDED)
        .set_sources(SourceType::MONITOR)
        .set_multiple(true);
    screencast
        .select_sources(&session, sources)
        .await
        .map_err(portal)?;
    let granted = remote
        .start(&session, None, Default::default())
        .await
        .and_then(|request| request.response())
        .map_err(portal)?;
    // Each token works once, so the new one replaces the old one.
    if let Some(new) = granted.restore_token() {
        save_private(token, new).map_err(|error| system("could not save the permission", error))?;
    }
    if !granted
        .devices()
        .contains(DeviceType::KEYBOARD | DeviceType::POINTER)
    {
        return Err(Error::PermissionDenied);
    }

    let mut screens = Vec::new();
    let mut nodes = Vec::new();
    for (index, stream) in granted.streams().iter().enumerate() {
        let (x, y) = stream.position().unwrap_or((0, 0));
        let (width, height) = stream.size().ok_or(Error::Missing("the screen size"))?;
        screens.push(Screen {
            name: stream
                .mapping_id()
                .map_or_else(|| format!("screen-{}", index + 1), str::to_owned),
            area: Rect {
                x,
                y,
                size: Size {
                    width: width.try_into().unwrap_or(0),
                    height: height.try_into().unwrap_or(0),
                },
            },
        });
        nodes.push(stream.pipe_wire_node_id());
    }
    if screens.is_empty() {
        return Err(Error::PermissionDenied);
    }
    let pipewire = screencast
        .open_pipe_wire_remote(&session, Default::default())
        .await
        .map_err(portal)?;
    let capture = Capture::start(pipewire, nodes)?;

    let socket = remote
        .connect_to_eis(&session, Default::default())
        .await
        .map_err(portal)?;
    let input_error = |error: &dyn std::fmt::Display| system("could not open input", error);
    let context = ei::Context::new(UnixStream::from(socket)).map_err(|e| input_error(&e))?;
    let (connection, mut events) = context
        .handshake_tokio("handfast", ei::handshake::ContextType::Sender)
        .await
        .map_err(|e| input_error(&e))?;
    let input = Arc::new(Input::new(connection, locked.clone()));
    let devices = async {
        while !input.ready() {
            let event = events.next().await.ok_or(Error::SessionClosed)?;
            input.handle(event.map_err(|e| input_error(&e))?)?;
        }
        Ok(())
    };
    tokio::time::timeout(Duration::from_secs(5), devices)
        .await
        .map_err(|_| Error::Missing("a pointer and keyboard"))??;
    let kde = std::env::var("XDG_CURRENT_DESKTOP")
        .is_ok_and(|names| names.split(':').any(|name| name == "KDE"));
    let kwin = if kde {
        Some(Kwin::connect().await?)
    } else {
        None
    };
    let opened = Opened {
        screens,
        capture,
        input,
        kwin,
        accessibility: Accessibility::new(),
        locked,
    };
    Ok((opened, session, events))
}

/// Writes a file only this user can read, replacing any old one in one step.
fn save_private(path: &Path, contents: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("new");
    match fs::remove_file(&temporary) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&temporary)?
        .write_all(contents.as_bytes())?;
    fs::rename(temporary, path)
}
