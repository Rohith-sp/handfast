//! Listing and controlling the windows of other apps.

use super::{
    capture::area,
    element::{Element, name},
    system,
};
use crate::{Error, Rect, Result, Screen, Window, WindowAction};
use objc2_application_services::AXError;
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGSize,
};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowLayer, kCGWindowNumber,
    kCGWindowOwnerName, kCGWindowOwnerPID,
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Mutex, PoisonError},
};

/// The area of each maximized window before and after. macOS does not keep it.
pub type Maximized = HashMap<String, (Rect, Rect)>;

/// A window as the window server sees it.
struct Listed {
    number: u32,
    pid: i32,
    app: String,
}

/// Ordinary windows from front to back.
fn listed(option: CGWindowListOption) -> Result<Vec<Listed>> {
    let option = option | CGWindowListOption::ExcludeDesktopElements;
    let list = CGWindowListCopyWindowInfo(option, 0).ok_or(Error::Missing("a list of windows"))?;
    // SAFETY: this is documented to be an array of dictionaries with strings as
    // keys and objects as values.
    let list =
        unsafe { CFRetained::cast_unchecked::<CFArray<CFDictionary<CFString, CFType>>>(list) };
    let number = |window: &CFDictionary<CFString, CFType>, key: &CFString| {
        let value = window.get(key)?;
        value.downcast::<CFNumber>().ok()?.as_i64()
    };
    // SAFETY: the keys are constants.
    let (layer, id, owner, app) = unsafe {
        (
            kCGWindowLayer,
            kCGWindowNumber,
            kCGWindowOwnerPID,
            kCGWindowOwnerName,
        )
    };
    let windows = list.iter().filter_map(|window| {
        // Other layers hold menus, the Dock and the like.
        if number(&window, layer)? != 0 {
            return None;
        }
        let app = window
            .get(app)
            .and_then(|name| name.downcast::<CFString>().ok());
        Some(Listed {
            number: number(&window, id)?.try_into().ok()?,
            pid: number(&window, owner)?.try_into().ok()?,
            app: app.map(|name| name.to_string()).unwrap_or_default(),
        })
    });
    Ok(windows.collect())
}

/// Windows from front to back, and then those that are not on the screen.
pub fn windows() -> Result<Vec<(Window, Element)>> {
    let order: Vec<u32> = listed(CGWindowListOption::OptionOnScreenOnly)?
        .into_iter()
        .map(|window| window.number)
        .collect();
    // Minimized windows are only in the full list.
    let apps: BTreeMap<i32, String> = listed(CGWindowListOption::OptionAll)?
        .into_iter()
        .map(|window| (window.pid, window.app))
        .collect();
    let active = Element::everything()
        .element("AXFocusedApplication")
        .and_then(|app| app.pid())
        .ok()
        .and_then(|pid| Element::app(pid).element("AXFocusedWindow").ok())
        .and_then(|window| window.window_number().ok())
        .or_else(|| order.first().copied());
    let mut found = Vec::new();
    for (pid, app) in apps {
        // An app cannot ask itself from this thread.
        if pid.cast_unsigned() == std::process::id() {
            continue;
        }
        // Apps can close at any time or not answer, so failures only skip them.
        for element in Element::app(pid).elements("AXWindows").unwrap_or_default() {
            let (Ok(number), Ok(at), Ok(size)) =
                (element.window_number(), element.point(), element.size())
            else {
                continue;
            };
            let window = Window {
                id: number.to_string(),
                title: element.text("AXTitle").unwrap_or_default(),
                app: app.clone(),
                pid: Some(pid.cast_unsigned()),
                area: area(at, size),
                active: active == Some(number),
                minimized: element.flag("AXMinimized").unwrap_or(false),
            };
            let place = order.iter().position(|other| *other == number);
            found.push((place.unwrap_or(usize::MAX), (window, element)));
        }
    }
    found.sort_by_key(|(place, _)| *place);
    Ok(found.into_iter().map(|(_, window)| window).collect())
}

pub fn find(id: &str) -> Result<(Window, Element)> {
    windows()?
        .into_iter()
        .find(|(window, _)| window.id == id)
        .ok_or(Error::Missing("that window"))
}

fn failed(error: AXError) -> Error {
    system("the app did not change that window", name(error))
}

/// Apps can limit the size or the position, for example below the menu bar.
fn place(element: &Element, to: Rect) -> std::result::Result<(), AXError> {
    let size = CGSize {
        width: f64::from(to.size.width),
        height: f64::from(to.size.height),
    };
    // The size is limited by the screen that the window is on, so it is set
    // again after moving.
    element.set_size(size)?;
    element.set_point(CGPoint {
        x: f64::from(to.x),
        y: f64::from(to.y),
    })?;
    element.set_size(size)
}

fn current(element: &Element) -> Result<Rect> {
    let at = element.point().map_err(failed)?;
    Ok(area(at, element.size().map_err(failed)?))
}

pub fn control(
    id: &str,
    action: WindowAction,
    screens: &[Screen],
    maximized: &Mutex<Maximized>,
) -> Result<()> {
    let (window, element) = find(id)?;
    let mut maximized = maximized.lock().unwrap_or_else(PoisonError::into_inner);
    let show = || {
        if window.minimized {
            element.set_flag("AXMinimized", false).map_err(failed)?;
        }
        Ok(())
    };
    match action {
        WindowAction::Focus => {
            show()?;
            element.perform("AXRaise").map_err(failed)?;
            // Not every app has a main window.
            let _ = element.set_flag("AXMain", true);
            let pid = element.pid().map_err(failed)?;
            Element::app(pid)
                .set_flag("AXFrontmost", true)
                .map_err(failed)
        }
        WindowAction::Minimize => element.set_flag("AXMinimized", true).map_err(failed),
        WindowAction::Maximize => {
            show()?;
            let before = current(&element)?;
            if maximized.get(id).is_some_and(|(_, after)| *after == before) {
                return Ok(());
            }
            let screen = screens
                .iter()
                .find(|screen| screen.area.contains(middle(before)))
                .or(screens.first())
                .ok_or(Error::Missing("a screen"))?
                .area;
            element
                .set_point(CGPoint {
                    x: f64::from(screen.x),
                    y: f64::from(screen.y),
                })
                .map_err(failed)?;
            // The menu bar can push the window down.
            let top = current(&element)?.y.max(screen.y);
            let mut to = screen;
            to.y = top;
            to.size.height = screen.size.height.saturating_sub(top.abs_diff(screen.y));
            place(&element, to).map_err(failed)?;
            maximized.insert(id.to_owned(), (before, current(&element)?));
            Ok(())
        }
        WindowAction::Restore => {
            show()?;
            match maximized.remove(id) {
                // If it was moved in the meantime, it is not maximized any more.
                Some((before, after)) if current(&element)? == after => {
                    place(&element, before).map_err(failed)
                }
                _ => Ok(()),
            }
        }
        WindowAction::Move(to) => {
            show()?;
            maximized.remove(id);
            place(&element, to).map_err(failed)
        }
        WindowAction::Close => {
            maximized.remove(id);
            element
                .element("AXCloseButton")
                .and_then(|button| button.perform("AXPress"))
                .map_err(failed)
        }
    }
}

fn middle(area: Rect) -> crate::Point {
    crate::Point {
        x: f64::from(area.x) + f64::from(area.size.width) / 2.0,
        y: f64::from(area.y) + f64::from(area.size.height) / 2.0,
    }
}
