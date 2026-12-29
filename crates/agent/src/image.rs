//! Makes screen images small enough for a model.

use base64::{Engine, prelude::BASE64_STANDARD};
use handfast_desktop::{Frame, Size};

/// Models shrink larger images themselves, and then the positions in their
/// answers would not fit.
const LONGEST_SIDE: u32 = 1568;
/// Claude models also shrink images with more squares of 28 pixels than this.
/// See <https://platform.claude.com/docs/en/build-with-claude/vision>.
const MOST_SQUARES: u32 = 1568;
/// How far around a place an image is compared, in pixels.
const AROUND: (u32, u32) = (60, 30);

/// The size to send an image in. It never grows.
pub fn fitting(size: Size) -> Size {
    let longest = size.width.max(size.height);
    let scaled = |to: u32| {
        let side = |side: u32| {
            let side = u64::from(side) * u64::from(to) / u64::from(longest.max(1));
            (side as u32).max(1)
        };
        Size {
            width: side(size.width),
            height: side(size.height),
        }
    };
    let fits = |size: &Size| size.width.div_ceil(28) * size.height.div_ceil(28) <= MOST_SQUARES;
    (1..=longest.min(LONGEST_SIDE))
        .rev()
        .map(scaled)
        .find(fits)
        .unwrap_or(size)
}

/// Whether two images of a screen show the same around a place. `at` is a pixel
/// in an image of the size `sent`. Allows for small changes, such as the pointer
/// or a blinking cursor.
pub fn is_same_around(then: &Frame, now: &Frame, at: (u32, u32), sent: Size) -> bool {
    if then.size != now.size || sent.width == 0 || sent.height == 0 {
        return false;
    }
    let Size { width, height } = then.size;
    let place = |pixel: u32, sent: u32, full: u32| {
        (u64::from(pixel) * u64::from(full) / u64::from(sent)) as u32
    };
    let (x, y) = (
        place(at.0, sent.width, width),
        place(at.1, sent.height, height),
    );
    let (mut all, mut different) = (0, 0);
    for row in y.saturating_sub(AROUND.1)..(y + AROUND.1).min(height) {
        for column in x.saturating_sub(AROUND.0)..(x + AROUND.0).min(width) {
            let start = (row as usize * width as usize + column as usize) * 4;
            let pixel = |frame: &Frame| frame.rgba.get(start..start + 3).map(<[u8]>::to_vec);
            let (Some(then), Some(now)) = (pixel(then), pixel(now)) else {
                return false;
            };
            all += 1;
            if then.iter().zip(&now).any(|(a, b)| a.abs_diff(*b) > 40) {
                different += 1;
            }
        }
    }
    all > 0 && different * 20 <= all
}

/// A PNG file as Base64.
pub fn encode(frame: &Frame, size: Size) -> Result<String, String> {
    let pixels = shrink(frame, size).ok_or("the screen image is damaged")?;
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, size.width, size.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let written = encoder.write_header().and_then(|mut writer| {
        writer.write_image_data(&pixels)?;
        writer.finish()
    });
    written.map_err(|error| format!("could not save the screen image: {error}"))?;
    Ok(BASE64_STANDARD.encode(file))
}

/// Each new pixel is the average of the pixels it covers, so thin lines and
/// text do not disappear. Returns RGB, or `None` if pixels are missing.
fn shrink(frame: &Frame, to: Size) -> Option<Vec<u8>> {
    let from = frame.size;
    let covered = |index: u32, from: u32, to: u32| {
        let edge = |index: u32| (u64::from(index) * u64::from(from) / u64::from(to)) as usize;
        edge(index)..edge(index + 1).max(edge(index) + 1)
    };
    let mut pixels = Vec::with_capacity(to.width as usize * to.height as usize * 3);
    for y in 0..to.height {
        let rows = covered(y, from.height, to.height);
        for x in 0..to.width {
            let columns = covered(x, from.width, to.width);
            let (mut sum, mut count) = ([0u32; 3], 0);
            for row in rows.clone() {
                let start = row * from.width as usize;
                let line = frame
                    .rgba
                    .get((start + columns.start) * 4..(start + columns.end) * 4)?;
                for pixel in line.as_chunks::<4>().0 {
                    for (sum, value) in sum.iter_mut().zip(pixel) {
                        *sum += u32::from(*value);
                    }
                    count += 1;
                }
            }
            pixels.extend(sum.map(|sum| (sum / count) as u8));
        }
    }
    Some(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_shrink_by_averaging() {
        let size = |width, height| Size { width, height };
        assert_eq!(fitting(size(1920, 1080)), size(1456, 819));
        assert_eq!(fitting(size(1024, 768)), size(1024, 768));
        let frame = Frame {
            size: size(4, 2),
            rgba: [[0, 0, 0, 255], [100, 200, 40, 255]].repeat(4).concat(),
            sequence: 1,
        };
        assert_eq!(shrink(&frame, size(2, 1)).unwrap(), [50, 100, 20].repeat(2));
        assert_eq!(shrink(&frame, size(3, 2)).unwrap().len(), 18);
        let damaged = Frame {
            rgba: vec![0; 5],
            ..frame
        };
        assert!(encode(&damaged, size(4, 2)).is_err());
    }
}
