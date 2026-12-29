//! Makes screen images small enough for a model.

use base64::{Engine, prelude::BASE64_STANDARD};
use handfast_desktop::{Frame, Size};

/// Models shrink larger images themselves, and then the positions in their
/// answers would not fit.
const LONGEST_SIDE: u32 = 1568;

/// The size to send an image in. It never grows.
pub fn fitting(size: Size) -> Size {
    let longest = size.width.max(size.height);
    if longest <= LONGEST_SIDE {
        return size;
    }
    let scaled = |side: u32| {
        let side = u64::from(side) * u64::from(LONGEST_SIDE) / u64::from(longest);
        (side as u32).max(1)
    };
    Size {
        width: scaled(size.width),
        height: scaled(size.height),
    }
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
        assert_eq!(fitting(size(1920, 1080)), size(1568, 882));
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
