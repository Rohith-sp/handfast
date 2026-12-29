//! Mapping between pixels in an image of a screen and positions on the desktop.
//!
//! A captured frame can be larger than the screen's logical size (display
//! scaling) or smaller (an image shrunk for a model). Input always uses logical
//! desktop coordinates, so every click goes through [`Rect::point_from_image`].

/// A position on the desktop, in logical pixels across all screens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// A width and height in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

/// The area one screen covers on the desktop, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub size: Size,
}

impl Rect {
    /// Desktop position of the middle of pixel (`x`, `y`) in an image showing
    /// this whole screen. Returns `None` if the pixel is outside the image.
    pub fn point_from_image(&self, x: u32, y: u32, image: Size) -> Option<Point> {
        if x >= image.width || y >= image.height {
            return None;
        }
        let along = |pixel: u32, pixels: u32, length: u32| {
            (f64::from(pixel) + 0.5) * f64::from(length) / f64::from(pixels)
        };
        Some(Point {
            x: f64::from(self.x) + along(x, image.width, self.size.width),
            y: f64::from(self.y) + along(y, image.height, self.size.height),
        })
    }

    pub fn contains(&self, point: Point) -> bool {
        let inside = |value: f64, start: i32, length: u32| {
            value >= f64::from(start) && value < f64::from(start) + f64::from(length)
        };
        inside(point.x, self.x, self.size.width) && inside(point.y, self.y, self.size.height)
    }
}

/// Windows describes a pointer position as a number from 0 to 65535 along all
/// screens together. Returns the number for the middle of a pixel, so rounding
/// cannot reach the next one.
#[cfg(any(windows, test))]
pub fn absolute(pixel: i32, start: i32, length: i32) -> i32 {
    let along = i64::from(pixel) - i64::from(start);
    let length = i64::from(length.max(1));
    ((2 * along + 1) * 65536 / (2 * length)).clamp(0, 65535) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
        Rect {
            x,
            y,
            size: Size { width, height },
        }
    }

    fn size(width: u32, height: u32) -> Size {
        Size { width, height }
    }

    #[test]
    fn unscaled_pixels_map_to_their_own_centre() {
        let screen = rect(0, 0, 1920, 1080);
        assert_eq!(
            screen.point_from_image(100, 200, size(1920, 1080)),
            Some(Point { x: 100.5, y: 200.5 })
        );
    }

    #[test]
    fn fractional_scaling() {
        // A 2880x1800 panel at 150% covers 1920x1200 logical pixels.
        let screen = rect(0, 0, 1920, 1200);
        let point = screen
            .point_from_image(1440, 900, size(2880, 1800))
            .unwrap();
        assert!((point.x - 960.33).abs() < 0.01);
        assert!((point.y - 600.33).abs() < 0.01);
    }

    #[test]
    fn shrunken_image_on_a_screen_left_of_the_main_one() {
        let screen = rect(-2560, 300, 2560, 1440);
        assert_eq!(
            screen.point_from_image(0, 0, size(1280, 720)),
            Some(Point {
                x: -2559.0,
                y: 301.0
            })
        );
    }

    #[test]
    fn every_corner_stays_on_the_screen() {
        for screen in [
            rect(0, 0, 1920, 1080),
            rect(1920, -200, 1536, 864),
            rect(-1097, 0, 1097, 617),
        ] {
            for image in [
                size(1920, 1080),
                size(3840, 2160),
                size(1024, 576),
                size(1, 1),
            ] {
                for x in [0, image.width - 1] {
                    for y in [0, image.height - 1] {
                        let point = screen.point_from_image(x, y, image).unwrap();
                        assert!(screen.contains(point), "{screen:?} {image:?} {point:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn pixels_outside_the_image_are_refused() {
        let screen = rect(0, 0, 1920, 1080);
        assert_eq!(screen.point_from_image(1920, 0, size(1920, 1080)), None);
        assert_eq!(screen.point_from_image(0, 0, size(0, 0)), None);
    }

    #[test]
    fn absolute_positions_return_to_the_same_pixel() {
        for (start, length) in [(0, 1366), (0, 1920), (-2560, 4480), (-1097, 7680)] {
            for pixel in start..start + length {
                let position = i64::from(absolute(pixel, start, length));
                let along = i64::from(pixel - start);
                assert_eq!(position * i64::from(length) / 65536, along);
            }
        }
    }
}
