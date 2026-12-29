//! Listing and controlling the windows of other apps.

use super::{capture::area, system};
use crate::{Error, Rect, Result, Window, WindowAction};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM},
        Graphics::Dwm::{
            DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWINDOWATTRIBUTE, DwmGetWindowAttribute,
        },
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetWindowLongW,
            GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
            IsZoomed, PostMessageW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SWP_ASYNCWINDOWPOS,
            SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindowAsync,
            WM_CLOSE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        },
    },
    core::{BOOL, PWSTR},
};

/// How long an app gets to restore its window before it is moved.
const RESTORE_TIMEOUT: Duration = Duration::from_secs(1);
/// The desktop and the taskbars.
const SHELL_CLASSES: [&str; 4] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
];

/// Windows from front to back. The caller must see real pixels, see
/// [`super::Pixels`].
pub fn windows() -> Result<Vec<Window>> {
    // SAFETY: no input.
    let active = unsafe { GetForegroundWindow() };
    let windows = handles()?.into_iter().filter(|window| is_listed(*window));
    Ok(windows
        .map(|window| {
            let pid = process(window);
            Window {
                id: id(window, pid),
                title: title(window),
                app: pid.and_then(app).unwrap_or_default(),
                pid,
                area: visible_area(window),
                active: window == active,
                // SAFETY: a closed window only gives a wrong answer.
                minimized: unsafe { IsIconic(window) }.as_bool(),
            }
        })
        .collect())
}

/// The open window with this id. Windows reuses its numbers, so the id has the
/// process in it as well.
pub fn find(wanted: &str) -> Result<HWND> {
    handles()?
        .into_iter()
        .find(|window| id(*window, process(*window)) == wanted && is_listed(*window))
        .ok_or(Error::Missing("that window"))
}

fn id(window: HWND, pid: Option<u32>) -> String {
    format!("{:x}-{}", window.0 as usize, pid.unwrap_or_default())
}

fn handles() -> Result<Vec<HWND>> {
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the vector below. It outlives the enumeration, which
        // runs on this thread, and nothing else uses it meanwhile.
        unsafe { &mut *(list.0 as *mut Vec<HWND>) }.push(window);
        true.into()
    }
    let mut windows: Vec<HWND> = Vec::new();
    // SAFETY: `add` matches the expected signature and gets the vector it needs.
    unsafe { EnumWindows(Some(add), LPARAM(&raw mut windows as isize)) }
        .map_err(|error| system("could not list windows", error))?;
    Ok(windows)
}

/// Whether this is a window that a user would call one.
fn is_listed(window: HWND) -> bool {
    // SAFETY: a closed window only gives a wrong answer.
    let (visible, style) = unsafe {
        (
            IsWindowVisible(window).as_bool(),
            GetWindowLongW(window, GWL_EXSTYLE) as u32,
        )
    };
    let has = |flag: u32| style & flag != 0;
    let helper = has(WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) && !has(WS_EX_APPWINDOW.0);
    // Suspended store apps and windows on other virtual desktops are "cloaked".
    let cloaked = attribute::<u32>(window, DWMWA_CLOAKED).is_some_and(|cloaked| cloaked != 0);
    visible && !helper && !cloaked && !SHELL_CLASSES.contains(&class(window).as_str())
}

/// Values that the window manager can fill in: any bytes are valid for them.
trait Plain: Default {}
impl Plain for u32 {}
impl Plain for RECT {}

fn attribute<T: Plain>(window: HWND, name: DWMWINDOWATTRIBUTE) -> Option<T> {
    let mut value = T::default();
    // SAFETY: the pointer and size describe a local variable, and any bytes are
    // valid for it.
    unsafe { DwmGetWindowAttribute(window, name, (&raw mut value).cast(), size_of::<T>() as u32) }
        .ok()
        .map(|()| value)
}

fn process(window: HWND) -> Option<u32> {
    let mut pid = 0;
    // SAFETY: the pointer is to a local variable. A closed window gives 0.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// The name of the program file, such as `notepad`.
fn app(pid: u32) -> Option<String> {
    // SAFETY: only takes numbers. The handle is closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut path = [0; 1024];
    let mut length = path.len() as u32;
    // SAFETY: the pointer and length describe a local array.
    let read = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut length,
        )
    };
    // SAFETY: the handle was opened above and is not used again.
    let _ = unsafe { CloseHandle(process) };
    read.ok()?;
    let path = String::from_utf16_lossy(path.get(..length as usize)?);
    Some(program_name(&path).to_owned())
}

fn program_name(path: &str) -> &str {
    let file = path.rsplit('\\').next().unwrap_or(path);
    match file.rsplit_once('.') {
        Some((name, extension)) if extension.eq_ignore_ascii_case("exe") => name,
        _ => file,
    }
}

fn title(window: HWND) -> String {
    let mut text = [0; 1024];
    // SAFETY: the array is local. For other apps' windows this reads a stored
    // copy, so an app that hangs cannot block it.
    let length = unsafe { GetWindowTextW(window, &mut text) };
    String::from_utf16_lossy(&text[..length.max(0) as usize])
}

fn class(window: HWND) -> String {
    let mut text = [0; 256];
    // SAFETY: the array is local.
    let length = unsafe { GetClassNameW(window, &mut text) };
    String::from_utf16_lossy(&text[..length.max(0) as usize])
}

/// The window with its invisible edges, which are used for resizing.
fn whole_area(window: HWND) -> Rect {
    let mut rect = RECT::default();
    // SAFETY: the pointer is to a local variable. On failure it stays empty.
    let _ = unsafe { GetWindowRect(window, &mut rect) };
    area(rect)
}

/// The window as the user sees it.
fn visible_area(window: HWND) -> Rect {
    attribute(window, DWMWA_EXTENDED_FRAME_BOUNDS).map_or_else(|| whole_area(window), area)
}

/// The area to ask for, so that the visible part ends up at `wanted`.
fn with_edges(wanted: Rect, whole: Rect, visible: Rect) -> Rect {
    let mut area = wanted;
    area.x = wanted.x.saturating_add(whole.x - visible.x);
    area.y = wanted.y.saturating_add(whole.y - visible.y);
    let grow = |wanted: u32, whole: u32, visible: u32| {
        wanted
            .saturating_add(whole.saturating_sub(visible))
            .clamp(1, i32::MAX as u32)
    };
    area.size.width = grow(wanted.size.width, whole.size.width, visible.size.width);
    area.size.height = grow(wanted.size.height, whole.size.height, visible.size.height);
    area
}

/// Requests are queued for the app, so one that hangs cannot block this. The
/// caller must see real pixels, see [`super::Pixels`].
pub fn control(window: HWND, action: WindowAction) -> Result<()> {
    let failed = |error| system("Windows refused to change that window", error);
    let show = |command| {
        // SAFETY: takes no pointers. A closed window only fails.
        if unsafe { ShowWindowAsync(window, command) }.as_bool() {
            Ok(())
        } else {
            Err(failed(windows::core::Error::from_thread()))
        }
    };
    // SAFETY: a closed window only gives a wrong answer.
    let state = || unsafe { (IsIconic(window).as_bool(), IsZoomed(window).as_bool()) };
    // Restoring a minimized window can bring back a maximized one, so this can
    // take two steps.
    let restore = || {
        let deadline = Instant::now() + RESTORE_TIMEOUT;
        let mut asked = None;
        loop {
            let now = state();
            if now == (false, false) {
                return Ok(());
            }
            if asked != Some(now) {
                show(SW_RESTORE)?;
                asked = Some(now);
            }
            if Instant::now() > deadline {
                return Err(Error::Missing("an answer from that window's app"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    match action {
        WindowAction::Focus => {
            if state().0 {
                show(SW_RESTORE)?;
            }
            // SAFETY: takes no pointers. A closed window only fails.
            if !unsafe { SetForegroundWindow(window) }.as_bool() {
                return Err(system(
                    "Windows refused to change that window",
                    "another window keeps the focus",
                ));
            }
            Ok(())
        }
        WindowAction::Minimize => show(SW_MINIMIZE),
        WindowAction::Maximize => show(SW_MAXIMIZE),
        WindowAction::Restore => restore(),
        WindowAction::Move(wanted) => {
            restore()?;
            let to = with_edges(wanted, whole_area(window), visible_area(window));
            // SAFETY: takes no pointers. A closed window only fails.
            unsafe {
                SetWindowPos(
                    window,
                    None,
                    to.x,
                    to.y,
                    to.size.width as i32,
                    to.size.height as i32,
                    SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOZORDER,
                )
            }
            .map_err(failed)
        }
        WindowAction::Close => {
            // SAFETY: this message carries no pointers.
            unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.map_err(failed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Size;

    #[test]
    fn program_names_leave_out_the_folder_and_exe() {
        assert_eq!(program_name(r"C:\Windows\notepad.exe"), "notepad");
        assert_eq!(program_name(r"C:\a.b\My App.EXE"), "My App");
        assert_eq!(program_name("odd.bin"), "odd.bin");
    }

    #[test]
    fn invisible_edges_are_added_around_the_wanted_area() {
        let rect = |x, y, width, height| Rect {
            x,
            y,
            size: Size { width, height },
        };
        // Windows 10 and 11 add 7 pixels left, right and below at 100%.
        assert_eq!(
            with_edges(
                rect(120, 90, 640, 480),
                rect(-7, 0, 814, 607),
                rect(0, 0, 800, 600)
            ),
            rect(113, 90, 654, 487)
        );
    }
}
