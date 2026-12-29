//! Drives the real desktop, so it only runs when asked for:
//! `cargo test -p handfast-desktop --test live -- --ignored --nocapture`
//!
//! It needs `python3` with PySide6 for the test window. The first run shows a
//! permission dialog.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use handfast_desktop::{
    Button, Desktop, Frame, Key, Point, Rect, Size, Window as Listed, WindowAction, open,
};
use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

const CORNERS: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]];
const TEXT_BOX: [u8; 3] = [255, 0, 255];

struct Window {
    process: Child,
    lines: Receiver<String>,
}

impl Window {
    fn open(arguments: &[&str]) -> Self {
        let mut process = Command::new("python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/target_window.py"
            ))
            .args(arguments)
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

/// Only one test may use the desktop at a time.
fn connect() -> (MutexGuard<'static, ()>, Arc<dyn Desktop>) {
    static DESKTOP: Mutex<()> = Mutex::new(());
    let turn = DESKTOP.lock().unwrap_or_else(PoisonError::into_inner);
    let state = PathBuf::from(std::env::var_os("HOME").unwrap()).join(".local/state/handfast-test");
    let started = Instant::now();
    let desktop = open(&state).unwrap();
    println!("opened in {:?}: {:?}", started.elapsed(), desktop.screens());
    // Locals drop in reverse order, so the session closes before the turn ends.
    (turn, desktop)
}

#[test]
#[ignore = "controls the real desktop"]
fn clicks_corners_and_types() {
    let (_turn, desktop) = connect();

    let window = Window::open(&[]);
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
            Size {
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

/// Waits until the test window with this title satisfies `check`.
fn wait_for(desktop: &dyn Desktop, title: &str, check: impl Fn(&Listed) -> bool) -> Listed {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let windows = desktop.windows().unwrap();
        let found = windows.into_iter().find(|window| window.title == title);
        match found {
            Some(window) if check(&window) => return window,
            other if Instant::now() > deadline => panic!("{title}: last seen as {other:?}"),
            _ => std::thread::sleep(Duration::from_millis(30)),
        }
    }
}

#[test]
#[ignore = "controls the real desktop"]
fn controls_windows() {
    let (_turn, desktop) = connect();
    let desktop = &*desktop;
    let (one, two) = ("handfast test one", "handfast \"quoted\" ₹ two");
    let first = Window::open(&["--small", one]);
    let mut second = Window::open(&["--small", two]);
    let first_id = wait_for(desktop, one, |_| true).id;
    let listed = wait_for(desktop, two, |w| w.pid == Some(second.process.id()));

    let started = Instant::now();
    let count = desktop.windows().unwrap().len();
    println!("listed {count} windows in {:?}", started.elapsed());

    let control = |id: &str, action| desktop.control_window(id, action).unwrap();
    control(&first_id, WindowAction::Focus);
    wait_for(desktop, one, |w| w.active);
    control(&listed.id, WindowAction::Focus);
    wait_for(desktop, two, |w| w.active);
    wait_for(desktop, one, |w| !w.active);

    let area = Rect {
        x: 120,
        y: 90,
        size: Size {
            width: 640,
            height: 480,
        },
    };
    control(&listed.id, WindowAction::Move(area));
    wait_for(desktop, two, |w| w.area == area);
    control(&listed.id, WindowAction::Maximize);
    wait_for(desktop, two, |w| w.area.size.width > 1000);
    control(&listed.id, WindowAction::Restore);
    wait_for(desktop, two, |w| w.area == area);
    control(&listed.id, WindowAction::Minimize);
    wait_for(desktop, two, |w| w.minimized);
    control(&listed.id, WindowAction::Focus);
    wait_for(desktop, two, |w| w.active && !w.minimized);

    control(&listed.id, WindowAction::Close);
    let deadline = Instant::now() + Duration::from_secs(4);
    while second.process.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "the window did not close");
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(
        desktop
            .control_window(&listed.id, WindowAction::Focus)
            .is_err()
    );
    // Script code in an id must be treated as a plain, unknown id.
    let attack = "\"; w.closeWindow(); \"";
    assert!(desktop.control_window(attack, WindowAction::Focus).is_err());
    wait_for(desktop, one, |_| true);
    drop(first);
}
