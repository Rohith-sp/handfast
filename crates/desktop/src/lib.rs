//! Screen capture and input behind one interface for every desktop system.

mod geometry;
#[cfg(any(windows, target_os = "macos", test))]
mod holding;
mod key;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod polling;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, target_os = "macos", test))]
mod worker;

pub use geometry::{Point, Rect, Size};
pub use key::Key;
use std::{path::Path, sync::Arc, time::Duration};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("this desktop is not supported yet: {0}")]
    Unsupported(String),
    #[error("permission to view and control the screen was not granted")]
    PermissionDenied,
    #[error("the desktop session ended, so screen and input access must be requested again")]
    SessionClosed,
    #[error("the screen is locked")]
    Locked,
    #[error("the desktop did not offer {0}")]
    Missing(&'static str),
    #[error("{0} is outside every shared screen")]
    OffScreen(String),
    #[error("no screen image arrived in time")]
    NoFrame,
    #[error("there is no key for {0:?}")]
    UnknownKey(Key),
    #[error("{context}: {message}")]
    System {
        context: &'static str,
        message: String,
    },
}

pub type Result<T> = std::result::Result<T, Error>;

/// One screen that handfast may see and control.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub name: String,
    pub area: Rect,
}

/// An image of one screen: RGBA, four bytes per pixel, no padding.
#[derive(Clone)]
pub struct Frame {
    pub size: Size,
    pub rgba: Vec<u8>,
    /// Increases each time the screen content changes.
    pub sequence: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// An open window of an app.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// Stays the same for as long as the window is open.
    pub id: String,
    pub title: String,
    /// The app's desktop name, such as `org.kde.dolphin`.
    pub app: String,
    pub pid: Option<u32>,
    pub area: Rect,
    pub active: bool,
    pub minimized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowAction {
    Focus,
    Minimize,
    Maximize,
    /// Undoes minimizing and maximizing.
    Restore,
    /// Moves and resizes the window. It ends up restored.
    Move(Rect),
    /// Asks the app to close the window. The app may ask about unsaved work.
    Close,
}

/// The role of a password box, whatever the app calls it.
const PASSWORD: &str = "password text";

/// Something inside a window that an app describes, such as a button or a text
/// box.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    /// Valid until the control disappears.
    pub id: String,
    /// How many controls contain this one. The window itself is 0.
    pub depth: usize,
    /// The app's name for the kind of control, such as `push button`.
    pub role: String,
    pub name: String,
    /// Text or a number. Always empty for passwords.
    pub value: Option<String>,
    pub enabled: bool,
    pub focused: bool,
    /// `None` if it cannot be checked.
    pub checked: Option<bool>,
    /// What [`Desktop::invoke`] can do. The names come from the app and can be
    /// in the user's language.
    pub actions: Vec<String>,
}

impl Control {
    /// Every backend uses this role for password boxes.
    pub fn is_password(&self) -> bool {
        self.role == PASSWORD
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Controls {
    /// Visible controls. Each one is followed by the controls inside it.
    pub items: Vec<Control>,
    /// False if some controls or part of a long text had to be left out.
    pub complete: bool,
}

/// Screen and input access. All methods may be called from any thread, so a
/// stop request can call [`Desktop::release_all`] while another thread works.
pub trait Desktop: Send + Sync {
    fn screens(&self) -> &[Screen];

    /// Whether the screen is locked. While it is, only [`Desktop::frame`] and
    /// [`Desktop::release_all`] work, and the rest fails with
    /// [`Error::Locked`]. If the system does not report its lock state, this
    /// fails and nothing is held back.
    ///
    /// Windows keeps apps away from its lock screen. There, `frame` fails with
    /// [`Error::Locked`] too, and `release_all` can fail. Keys that could not be
    /// released are released after the unlock.
    fn locked(&self) -> Result<bool>;

    /// The newest image of `screens()[screen]`. With `after`, waits up to
    /// `timeout` for a frame with a higher sequence number.
    fn frame(&self, screen: usize, after: Option<u64>, timeout: Duration) -> Result<Frame>;

    fn move_pointer(&self, to: Point) -> Result<()>;
    fn button(&self, button: Button, pressed: bool) -> Result<()>;
    /// Scrolls by wheel steps. Positive values go right and down.
    fn scroll(&self, right: i32, down: i32) -> Result<()>;
    fn key(&self, key: Key, pressed: bool) -> Result<()>;
    fn type_text(&self, text: &str) -> Result<()>;

    /// Releases every key and button that handfast is holding.
    fn release_all(&self) -> Result<()>;

    /// Open windows from front to back.
    fn windows(&self) -> Result<Vec<Window>>;

    /// Asks the desktop to change a window. Apps can take a moment to respond
    /// or can refuse, so check the outcome with [`Desktop::windows`].
    fn control_window(&self, id: &str, action: WindowAction) -> Result<()>;

    /// Reads the controls of a window from [`Desktop::windows`]. Not every app
    /// shares them. The first call can turn accessibility on for the whole
    /// desktop, and closing the session turns it off again.
    fn controls(&self, window: &str) -> Result<Controls>;

    /// Performs one of a control's actions, without using the pointer. Check
    /// the outcome by reading the controls again. After an error the action may
    /// still have happened.
    fn invoke(&self, control: &str, action: &str) -> Result<()>;

    fn click(&self, button: Button) -> Result<()> {
        self.button(button, true)?;
        self.button(button, false)
    }

    /// Presses `keys` in order, then releases them in reverse.
    fn shortcut(&self, keys: &[Key]) -> Result<()> {
        let pressed = keys.iter().try_for_each(|key| self.key(*key, true));
        let released = self.release_all();
        pressed.and(released)
    }
}

/// Asks the system for screen and input access. The first call may show a
/// permission dialog and waits for the answer, so do not call it from an async
/// task. `state_dir` stores the grant so later calls need no dialog.
pub fn open(state_dir: &Path) -> Result<Arc<dyn Desktop>> {
    #[cfg(target_os = "linux")]
    return linux::open(state_dir);
    #[cfg(not(target_os = "linux"))]
    let _ = state_dir;
    #[cfg(windows)]
    return windows::open();
    #[cfg(target_os = "macos")]
    return macos::open();
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    Err(Error::Unsupported(std::env::consts::OS.into()))
}
