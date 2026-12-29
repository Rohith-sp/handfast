//! Drives the real desktop, so it only runs when asked for:
//! `cargo test -p handfast-desktop --test live -- --ignored --nocapture`
//!
//! It needs `python3` with PySide6 for the test window. The first run shows a
//! permission dialog.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use handfast_desktop::{Button, Desktop, Frame, Key, Point, open};
use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

const CORNERS: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]];
const TEXT_BOX: [u8; 3] = [255, 0, 255];

struct Window {
    process: Child,
    lines: Receiver<String>,
}

impl Window {
    fn open() -> Self {
        let mut process = Command::new("python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/target_window.py"
            ))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (sender, lines) = channel();
        let output = BufReader::new(process.stdout.take().unwrap());
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
        Self { process, lines }
    }

    /// Waits until the window prints `wanted`. A missed click fails the test.
    fn expect(&self, wanted: &str) {
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut seen = Vec::new();
        while let Ok(line) = self
            .lines
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            assert!(!line.starts_with("missed"), "{line}");
            if line == wanted {
                return;
            }
            seen.push(line);
        }
        panic!("the window did not report {wanted:?}, only {seen:?}");
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// The middle of the area with this colour, in frame pixels.
fn find(frame: &Frame, colour: [u8; 3]) -> Option<(u32, u32)> {
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    let mut count = 0;
    for (index, pixel) in frame.rgba.as_chunks::<4>().0.iter().enumerate() {
        if (0..3).all(|i| pixel[i].abs_diff(colour[i]) < 12) {
            let (x, y) = (
                index as u32 % frame.size.width,
                index as u32 / frame.size.width,
            );
            (left, right) = (left.min(x), right.max(x));
            (top, bottom) = (top.min(y), bottom.max(y));
            count += 1;
        }
    }
    // Most of the box must match, so stray pixels elsewhere are not a target.
    let area =
        u64::from(right.saturating_sub(left) + 1) * u64::from(bottom.saturating_sub(top) + 1);
    (count > 200 && count * 10 > area * 6).then(|| ((left + right) / 2, (top + bottom) / 2))
}

/// Finds a colour on the first screen, waiting for the window to be drawn.
fn locate(desktop: &dyn Desktop, colour: [u8; 3]) -> Point {
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        let frame = desktop.frame(0, None, Duration::from_secs(3)).unwrap();
        if let Some((x, y)) = find(&frame, colour) {
            return desktop.screens()[0]
                .area
                .point_from_image(x, y, frame.size)
                .unwrap();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the test window is not visible: {colour:?} not found");
}

fn click(desktop: &dyn Desktop, colour: [u8; 3]) {
    let point = locate(desktop, colour);
    desktop.move_pointer(point).unwrap();
    desktop.click(Button::Left).unwrap();
}

#[test]
#[ignore = "controls the real desktop"]
fn clicks_corners_and_types() {
    let state = PathBuf::from(std::env::var_os("HOME").unwrap()).join(".local/state/handfast-test");
    let started = Instant::now();
    let desktop = open(&state).unwrap();
    println!("opened in {:?}: {:?}", started.elapsed(), desktop.screens());

    let window = Window::open();
    // The window must be fully drawn before the first click.
    for colour in CORNERS {
        locate(&*desktop, colour);
    }
    for (number, colour) in CORNERS.into_iter().enumerate() {
        let started = Instant::now();
        click(&*desktop, colour);
        window.expect(&format!("click {number}"));
        println!("corner {number} hit in {:?}", started.elapsed());
    }

    let middle = desktop.screens()[0].area;
    let below_box = middle
        .point_from_image(
            500,
            700,
            handfast_desktop::Size {
                width: 1000,
                height: 1000,
            },
        )
        .unwrap();
    desktop.move_pointer(below_box).unwrap();
    desktop.scroll(0, 1).unwrap();
    window.expect("wheel 0 -120");

    click(&*desktop, TEXT_BOX);
    let text = "Hello, World! 42 ~ {x} é ü ₹ 日本 🙂";
    desktop.type_text(text).unwrap();
    window.expect(&format!("text {text}"));

    desktop.shortcut(&[Key::Ctrl, Key::Character('a')]).unwrap();
    desktop.type_text("replaced").unwrap();
    window.expect("text replaced");

    desktop.key(Key::Shift, true).unwrap();
    window.expect("shift down");
    let stopper = desktop.clone();
    std::thread::spawn(move || stopper.release_all().unwrap())
        .join()
        .unwrap();
    window.expect("shift up");
}
