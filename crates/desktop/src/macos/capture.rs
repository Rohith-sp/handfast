//! Screens and their images through ScreenCaptureKit.

use super::system;
use crate::{Error, Rect, Result, Screen, Size};
use block2::RcBlock;
use objc2::{AnyThread, rc::Retained, runtime::AnyClass};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGDisplayBounds, CGError,
    CGGetActiveDisplayList, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};
use std::{sync::mpsc, time::Duration};

const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_DISPLAYS: u32 = 32;

/// What to capture for one screen, and how.
pub struct Display {
    filter: Retained<SCContentFilter>,
    configuration: Retained<SCStreamConfiguration>,
}

// SAFETY: nothing changes these objects after `displays` has made them. They
// are only passed to ScreenCaptureKit, which reads them on its own threads.
unsafe impl Send for Display {}
// SAFETY: as above.
unsafe impl Sync for Display {}

/// Carries an object from ScreenCaptureKit's thread to the one that waits.
struct Carried<T>(T);

// SAFETY: only used for a list of screens that nothing changes, and only one
// thread has it at a time.
unsafe impl<T> Send for Carried<T> {}

pub fn area(at: CGPoint, size: CGSize) -> Rect {
    Rect {
        x: at.x.round() as i32,
        y: at.y.round() as i32,
        size: Size {
            width: size.width.round() as u32,
            height: size.height.round() as u32,
        },
    }
}

/// The main screen comes first.
pub fn displays() -> Result<(Vec<Screen>, Vec<Display>)> {
    if AnyClass::get(c"SCScreenshotManager").is_none() {
        return Err(Error::Unsupported("macOS before version 14".into()));
    }
    let mut ids = [0; MAX_DISPLAYS as usize];
    let mut count = 0;
    // SAFETY: the pointers and the length describe local variables.
    let listed = unsafe { CGGetActiveDisplayList(MAX_DISPLAYS, ids.as_mut_ptr(), &mut count) };
    let shared = shareable()?;
    let (mut screens, mut displays) = (Vec::new(), Vec::new());
    for id in ids.into_iter().take(count as usize) {
        // SAFETY: a call on a valid object.
        let Some(display) = shared.iter().find(|one| unsafe { one.displayID() } == id) else {
            continue;
        };
        let bounds = CGDisplayBounds(id);
        screens.push(Screen {
            name: format!("display-{id}"),
            area: area(bounds.origin, bounds.size),
        });
        // SAFETY: calls on valid objects with plain numbers.
        displays.push(unsafe {
            let filter = SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                &display,
                &NSArray::new(),
            );
            let scale = f64::from(filter.pointPixelScale());
            let configuration = SCStreamConfiguration::new();
            configuration.setWidth((bounds.size.width * scale).round() as usize);
            configuration.setHeight((bounds.size.height * scale).round() as usize);
            configuration.setShowsCursor(true);
            Display {
                filter,
                configuration,
            }
        });
    }
    if listed != CGError::Success || screens.is_empty() {
        return Err(Error::Missing("a screen"));
    }
    Ok((screens, displays))
}

fn reason(error: *mut NSError) -> String {
    // SAFETY: the system passes null or an object that is valid for this call.
    unsafe { error.as_ref() }.map_or_else(
        || "no reason given".into(),
        |error| error.localizedDescription().to_string(),
    )
}

/// The screens that ScreenCaptureKit offers.
fn shareable() -> Result<Retained<NSArray<SCDisplay>>> {
    let (done, result) = mpsc::channel();
    let handler = RcBlock::new(move |content: *mut SCShareableContent, error| {
        // SAFETY: the system passes null or an object that is valid for this
        // call. The list is kept with a reference of its own.
        let displays = unsafe { content.as_ref().map(|content| content.displays()) };
        let _ = done.send(displays.map(Carried).ok_or_else(|| reason(error)));
    });
    // SAFETY: the handler takes the documented arguments.
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };
    let displays = result
        .recv_timeout(TIMEOUT)
        .map_err(|_| Error::Missing("a list of screens in time"))?
        .map_err(|error| system("could not list the screens", error))?;
    Ok(displays.0)
}

impl Display {
    pub fn capture(&self) -> Result<(Size, Vec<u8>)> {
        let (done, result) = mpsc::channel();
        let handler = RcBlock::new(move |image: *mut CGImage, error| {
            // SAFETY: the system passes null or an object that is valid for this
            // call. The pixels are copied before it returns.
            let copied = match unsafe { image.as_ref() } {
                Some(image) => pixels(image).ok_or_else(|| "could not read the image".into()),
                None => Err(reason(error)),
            };
            let _ = done.send(copied);
        });
        // SAFETY: the handler takes the documented arguments.
        unsafe {
            SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                &self.filter,
                &self.configuration,
                Some(&handler),
            );
        }
        result
            .recv_timeout(TIMEOUT)
            .map_err(|_| Error::NoFrame)?
            .map_err(|error| system("could not read the screen", error))
    }
}

/// Draws the image into memory in a known format, because the one it has
/// depends on the screen.
fn pixels(image: &CGImage) -> Option<(Size, Vec<u8>)> {
    let (width, height) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    let size = Size {
        width: width.try_into().ok()?,
        height: height.try_into().ok()?,
    };
    let row = width.checked_mul(4)?;
    let mut rgba = vec![0; row.checked_mul(height)?];
    // SAFETY: the name is a constant.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    // SAFETY: the pointer covers `height` rows of `row` bytes, and the context
    // is dropped before `rgba` is used again.
    let context: CFRetained<CGContext> = unsafe {
        CGBitmapContextCreate(
            rgba.as_mut_ptr().cast(),
            width,
            height,
            8,
            row,
            Some(&space),
            CGImageAlphaInfo::NoneSkipLast.0 | CGImageByteOrderInfo::Order32Big.0,
        )
    }?;
    let whole = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize {
            width: width as f64,
            height: height as f64,
        },
    };
    CGContext::draw_image(Some(&context), whole, Some(image));
    drop(context);
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    Some((size, rgba))
}
