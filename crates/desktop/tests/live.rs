//! Drives the real desktop, so it only runs when asked for:
//! `cargo test -p handfast-desktop --test live -- --ignored --nocapture`
//!
//! It needs Python with PySide6 for the test window. On Wayland the first run
//! shows a permission dialog. macOS needs permission for screen recording and
//! accessibility.
#![cfg(any(target_os = "linux", windows, target_os = "macos"))]
#![allow(clippy::unwrap_used)]

#[cfg(target_os = "linux")]
use handfast_desktop::Error;
use handfast_desktop::{
    Button, Control, Desktop, Frame, Key, Point, Rect, Size, Window as Listed, WindowAction, open,
};
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

const CORNERS: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]];
const SELECT_ALL: [Key; 2] = [
    if cfg!(target_os = "macos") {
        Key::Meta
    } else {
        Key::Ctrl
    },
    Key::Character('a'),
];
const TEXT_BOX: [u8; 3] = [255, 0, 255];

struct Window {
    process: Child,
    lines: Receiver<String>,
}

impl Window {
    fn open(arguments: &[&str]) -> Self {
        let mut process = Command::new(if cfg!(windows) { "python" } else { "python3" })
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/target_window.py"
            ))
            .args(arguments)
            // The backend itself must get the app to share its controls.
            .env_remove("QT_LINUX_ACCESSIBILITY_ALWAYS_ON")
            // Windows would use an old character set for the output.
            .env("PYTHONUTF8", "1")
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
    if let Some(path) = std::env::var_os("HANDFAST_FAILED_FRAME") {
        let frame = desktop.frame(0, None, Duration::from_secs(3)).unwrap();
        let mut image = format!("P6 {} {} 255\n", frame.size.width, frame.size.height).into_bytes();
        for pixel in frame.rgba.as_chunks::<4>().0 {
            image.extend(&pixel[..3]);
        }
        std::fs::write(path, image).unwrap();
    }
    let open = desktop.windows();
    panic!("the test window is not visible: {colour:?} not found among {open:#?}");
}

fn click(desktop: &dyn Desktop, colour: [u8; 3]) {
    let point = locate(desktop, colour);
    desktop.move_pointer(point).unwrap();
    desktop.click(Button::Left).unwrap();
}

/// Opens the full-screen window and waits until it is fully drawn. Clicks
/// during its opening animation do not reach it.
fn full_screen(desktop: &dyn Desktop) -> Window {
    let window = Window::open(&[]);
    // Windows inverts the colours under a text cursor, and the text box would
    // then have the colour of a corner in it.
    let Rect { x, y, size } = desktop.screens()[0].area;
    let background = Point {
        x: f64::from(x) + f64::from(size.width) * 0.5,
        y: f64::from(y) + f64::from(size.height) * 0.75,
    };
    desktop.move_pointer(background).unwrap();
    for colour in CORNERS {
        locate(desktop, colour);
    }
    // While an app goes full screen, macOS puts a second window over it that
    // takes the clicks.
    #[cfg(target_os = "macos")]
    {
        let deadline = Instant::now() + Duration::from_secs(6);
        let pid = Some(window.process.id());
        while desktop
            .windows()
            .unwrap()
            .iter()
            .filter(|w| w.pid == pid)
            .count()
            != 1
        {
            assert!(Instant::now() < deadline, "still going full screen");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    window
}

/// Only one test may use the desktop at a time.
fn connect() -> (MutexGuard<'static, ()>, Arc<dyn Desktop>) {
    static DESKTOP: Mutex<()> = Mutex::new(());
    let turn = DESKTOP.lock().unwrap_or_else(PoisonError::into_inner);
    // Windows needs no saved permission.
    let state = std::env::home_dir()
        .unwrap()
        .join(".local/state/handfast-test");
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

    let window = full_screen(&*desktop);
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

    desktop.shortcut(&SELECT_ALL).unwrap();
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

/// X11 has few spare keys, so long text has to reuse them while the app is
/// still reading. Caps Lock must not change the text.
#[test]
#[ignore = "controls the real desktop"]
fn types_many_different_characters() {
    let (_turn, desktop) = connect();
    let window = full_screen(&*desktop);
    click(&*desktop, TEXT_BOX);
    let mut text: String = ('!'..='~').chain('à'..='ö').chain('一'..='丿').collect();
    text += "The End";
    desktop.type_text(&text).unwrap();
    window.expect(&format!("text {text}"));

    desktop.shortcut(&SELECT_ALL).unwrap();
    desktop.type_text("Mixed Case").unwrap();
    window.expect("text Mixed Case");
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

/// Only Linux has such a setting.
#[cfg(not(target_os = "linux"))]
fn accessibility_on() -> bool {
    true
}

/// Whether the desktop's accessibility setting is on.
#[cfg(target_os = "linux")]
fn accessibility_on() -> bool {
    let output = Command::new("busctl")
        .args(["--user", "get-property", "org.a11y.Bus", "/org/a11y/bus"])
        .args(["org.a11y.Status", "IsEnabled"])
        .output()
        .unwrap();
    match output.stdout.as_slice() {
        b"b true\n" => true,
        b"b false\n" => false,
        other => panic!("unexpected answer {:?}", String::from_utf8_lossy(other)),
    }
}

#[test]
#[ignore = "controls the real desktop"]
fn reads_and_invokes_controls() {
    let (_turn, desktop) = connect();
    let was_on = accessibility_on();
    let title = "handfast test form";
    let window = Window::open(&["--form", title]);
    let id = wait_for(&*desktop, title, |_| true).id;

    let started = Instant::now();
    let controls = desktop.controls(&id).unwrap();
    println!("first read in {:?}, was on: {was_on}", started.elapsed());
    assert!(accessibility_on());
    assert!(controls.complete);
    let started = Instant::now();
    let count = desktop.controls(&id).unwrap().items.len();
    println!("read {count} controls in {:?}", started.elapsed());

    let named = |name: &str| -> Option<Control> {
        let items = desktop.controls(&id).unwrap().items;
        items.into_iter().find(|control| control.name == name)
    };
    let get = |name: &str| named(name).unwrap();
    let act = |name: &str, action: &str| desktop.invoke(&get(name).id, action).unwrap();

    act("Save", "Press");
    window.expect("saved");

    assert_eq!(get("Agree").checked, Some(false));
    act("Agree", "Toggle");
    let deadline = Instant::now() + Duration::from_secs(2);
    while get("Agree").checked != Some(true) {
        assert!(Instant::now() < deadline, "the box was not checked");
    }

    assert_eq!(get("Volume").value.as_deref(), Some("30"));
    assert!(!get("Off").enabled && get("Save").enabled);
    assert_eq!(get("Save").checked, None);
    assert_eq!(named("Hidden"), None);
    assert_eq!(get("Password").value, None);
    assert_eq!(get("Password").role, "password text");

    assert_eq!(get("Name").value.as_deref(), Some("abc"));
    desktop.control_window(&id, WindowAction::Focus).unwrap();
    wait_for(&*desktop, title, |w| w.active);
    act("Name", "SetFocus");
    // Typing goes to whatever has the focus, so be sure first.
    let deadline = Instant::now() + Duration::from_secs(2);
    while !get("Name").focused {
        assert!(Instant::now() < deadline, "the text box has no focus");
    }
    desktop.shortcut(&SELECT_ALL).unwrap();
    desktop.type_text("typed").unwrap();
    window.expect("name typed");
    assert_eq!(get("Name").value.as_deref(), Some("typed"));

    let save = get("Save").id;
    assert!(desktop.invoke(&save, "No such action").is_err());
    drop(window);
    assert!(desktop.invoke(&save, "Press").is_err());
    drop(desktop);
    assert_eq!(accessibility_on(), was_on);
}

/// Reports the session as locked without locking it. Desktops only write this
/// value, so nothing else happens. Dropping it reports unlocked again.
#[cfg(target_os = "linux")]
struct PretendLocked;

#[cfg(target_os = "linux")]
impl PretendLocked {
    fn set(locked: bool) {
        let status = Command::new("busctl")
            .args(["call", "org.freedesktop.login1"])
            .arg("/org/freedesktop/login1/session/auto")
            .args(["org.freedesktop.login1.Session", "SetLockedHint", "b"])
            .arg(locked.to_string())
            .status()
            .unwrap();
        assert!(status.success());
    }
}

#[cfg(target_os = "linux")]
impl Drop for PretendLocked {
    fn drop(&mut self) {
        Self::set(false);
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "controls the real desktop"]
fn stops_at_the_lock_screen() {
    let (_turn, desktop) = connect();
    let desktop = &*desktop;
    assert!(!desktop.locked().unwrap(), "unlock the screen first");
    let wait = |locked| {
        let deadline = Instant::now() + Duration::from_secs(2);
        while desktop.locked().unwrap() != locked {
            assert!(Instant::now() < deadline, "still not locked: {locked}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let window = full_screen(desktop);
    click(desktop, TEXT_BOX);
    desktop.key(Key::Shift, true).unwrap();
    window.expect("shift down");

    PretendLocked::set(true);
    let pretend = PretendLocked;
    wait(true);
    window.expect("shift up");
    let blocked = |result: Result<(), Error>| assert!(matches!(result, Err(Error::Locked)));
    blocked(desktop.type_text("no"));
    blocked(desktop.key(Key::Enter, true));
    blocked(desktop.click(Button::Left));
    blocked(desktop.scroll(0, 1));
    blocked(desktop.move_pointer(Point { x: 5.0, y: 5.0 }));
    blocked(desktop.windows().map(drop));
    blocked(desktop.control_window("any", WindowAction::Focus));
    blocked(desktop.controls("any").map(drop));
    blocked(desktop.invoke(":1.1/any", "Press"));
    desktop.release_all().unwrap();
    desktop.frame(0, None, Duration::from_secs(3)).unwrap();

    drop(pretend);
    wait(false);
    // Locking during the wait before typing must stop the text as well.
    desktop.key(Key::Shift, true).unwrap();
    let typing = std::thread::scope(|scope| {
        let typing = scope.spawn(|| desktop.type_text("late"));
        PretendLocked::set(true);
        typing.join().unwrap()
    });
    let pretend = PretendLocked;
    // Only Wayland needs that wait. X11 can finish typing before the lock.
    let typed = match typing {
        Ok(()) if std::env::var_os("WAYLAND_DISPLAY").is_none() => "late",
        result => {
            blocked(result);
            ""
        }
    };
    drop(pretend);
    wait(false);
    desktop.type_text("yes").unwrap();
    window.expect(&format!("text {typed}yes"));
}
