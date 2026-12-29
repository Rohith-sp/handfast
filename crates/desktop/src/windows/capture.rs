//! Screens and their images through GDI.

use super::system;
use crate::{Error, Rect, Result, Screen, Size};
use std::ffi::c_void;
use windows::{
    Win32::{
        Foundation::{LPARAM, RECT},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GdiFlush, GetDC,
            GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITORINFOEXW, ReleaseDC, SRCCOPY,
            SelectObject,
        },
        UI::WindowsAndMessaging::{
            CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, ICONINFO,
        },
    },
    core::BOOL,
};

pub fn area(rect: RECT) -> Rect {
    let length = |start: i32, end: i32| end.saturating_sub(start).max(0) as u32;
    Rect {
        x: rect.left,
        y: rect.top,
        size: Size {
            width: length(rect.left, rect.right),
            height: length(rect.top, rect.bottom),
        },
    }
}

/// The caller must see real pixels, see [`super::Pixels`].
pub fn screens() -> Result<Vec<Screen>> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the vector below. It outlives the enumeration, which
        // runs on this thread, and nothing else uses it meanwhile.
        unsafe { &mut *(list.0 as *mut Vec<HMONITOR>) }.push(monitor);
        true.into()
    }
    let mut monitors: Vec<HMONITOR> = Vec::new();
    // SAFETY: `add` matches the expected signature and gets the vector it needs.
    let listed =
        unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut monitors as isize)) };
    let mut screens = Vec::new();
    for monitor in monitors {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: the size tells Windows that this is the longer structure, and
        // the pointer covers all of it.
        if unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) }.as_bool() {
            let name = String::from_utf16_lossy(&info.szDevice);
            screens.push(Screen {
                name: name.trim_end_matches('\0').to_owned(),
                area: area(info.monitorInfo.rcMonitor),
            });
        }
    }
    if !listed.as_bool() || screens.is_empty() {
        return Err(Error::Missing("a screen"));
    }
    Ok(screens)
}

/// The device context of the whole desktop.
struct Desktop(HDC);

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: it came from `GetDC(None)` on this thread.
        unsafe { ReleaseDC(None, self.0) };
    }
}

/// An image in memory that GDI can draw on.
struct Canvas {
    context: HDC,
    bitmap: HBITMAP,
    before: HGDIOBJ,
    pixels: *mut c_void,
    length: usize,
}

impl Canvas {
    fn new(size: Size) -> Result<Self> {
        let failed = |error| system("could not make room for an image", error);
        let (Ok(width), Ok(height)) = (i32::try_from(size.width), i32::try_from(size.height))
        else {
            return Err(Error::Missing("a usable screen size"));
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative means that the first row is at the top.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: no input. The result is checked.
        let context = unsafe { CreateCompatibleDC(None) };
        if context.is_invalid() {
            return Err(failed(windows::core::Error::from_thread()));
        }
        let mut pixels = std::ptr::null_mut();
        // SAFETY: both pointers are to local variables that outlive the call.
        let bitmap = unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut pixels, None, 0) };
        match bitmap {
            Ok(bitmap) if !pixels.is_null() => Ok(Self {
                context,
                bitmap,
                // SAFETY: both were just created and are used nowhere else.
                before: unsafe { SelectObject(context, bitmap.into()) },
                pixels,
                length: size.width as usize * size.height as usize * 4,
            }),
            other => {
                // SAFETY: the context was just created and is not used again.
                let _ = unsafe { DeleteDC(context) };
                Err(other.map_or_else(failed, |_| Error::Missing("memory for an image")))
            }
        }
    }

    /// Four bytes per pixel: blue, green, red and one unused.
    fn bytes(&self) -> &[u8] {
        // SAFETY: a 32-bit image has exactly this many bytes without padding,
        // and they stay valid while the bitmap exists. GDI has finished drawing
        // after the flush, and drawing again needs this `Canvas`.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.pixels.cast(), self.length)
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: this owns the context and the bitmap. The bitmap is taken out
        // of the context first, as GDI requires.
        unsafe {
            SelectObject(self.context, self.before);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.context);
        }
    }
}

/// The caller must see real pixels, see [`super::Pixels`].
pub fn capture(area: Rect) -> Result<Vec<u8>> {
    let canvas = Canvas::new(area.size)?;
    // SAFETY: no input. The result is checked.
    let desktop = Desktop(unsafe { GetDC(None) });
    if desktop.0.is_invalid() {
        return Err(Error::Missing("access to the screen"));
    }
    // SAFETY: both contexts are valid until the end of this function, and
    // `Canvas::new` checked that the size fits.
    unsafe {
        BitBlt(
            canvas.context,
            0,
            0,
            area.size.width as i32,
            area.size.height as i32,
            Some(desktop.0),
            area.x,
            area.y,
            SRCCOPY,
        )
    }
    .map_err(|error| system("could not read the screen", error))?;
    draw_cursor(&canvas, area);
    let mut rgba = canvas.bytes().to_vec();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let [blue, green, red, _] = *pixel;
        *pixel = [red, green, blue, 255];
    }
    Ok(rgba)
}

/// Windows leaves the cursor out of images. An image without it is still useful,
/// so failures are ignored.
fn draw_cursor(canvas: &Canvas, area: Rect) {
    let mut cursor = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the pointer is to a local variable with its size filled in.
    if unsafe { GetCursorInfo(&mut cursor) }.is_err() || cursor.flags != CURSOR_SHOWING {
        return;
    }
    let mut icon = ICONINFO::default();
    // SAFETY: the pointer is to a local variable. A stale cursor only fails.
    if unsafe { GetIconInfo(cursor.hCursor.into(), &mut icon) }.is_err() {
        return;
    }
    // SAFETY: `GetIconInfo` made these copies for the caller to delete. The
    // context is valid while `canvas` exists.
    unsafe {
        let _ = DeleteObject(icon.hbmMask.into());
        let _ = DeleteObject(icon.hbmColor.into());
        let _ = DrawIconEx(
            canvas.context,
            cursor.ptScreenPos.x - icon.xHotspot as i32 - area.x,
            cursor.ptScreenPos.y - icon.yHotspot as i32 - area.y,
            cursor.hCursor.into(),
            0,
            0,
            0,
            None,
            DI_NORMAL,
        );
    }
}
