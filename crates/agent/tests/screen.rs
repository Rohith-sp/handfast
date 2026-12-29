//! Whole tasks on real windows, in a virtual X server. See `CLAUDE.md` for how
//! to run this. It needs Python with PySide6.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

mod support;

use handfast_agent::{Outcome, Session};
use handfast_desktop::{Desktop, WindowAction};
use handfast_policy::Mode;
use serde_json::json;
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use support::{Setup, Step, setup};

struct App(Child);

impl App {
    /// Opens a test window and waits until it is in front.
    fn open(desktop: &dyn Desktop, kind: &str, title: &str) -> Self {
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../desktop/tests/target_window.py"
        );
        let process = Command::new("python3")
            .args([script, kind, title])
            .env_remove("QT_LINUX_ACCESSIBILITY_ALWAYS_ON")
            .stdout(Stdio::null())
            .spawn();
        let app = Self(process.unwrap());
        wait(|| {
            let windows = desktop.windows().unwrap();
            windows.iter().any(|one| one.title == title && one.active)
        });
        app
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait(ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "it did not happen in time");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn open() -> Arc<dyn Desktop> {
    let set = |name| std::env::var(name).is_ok_and(|value: String| !value.is_empty());
    let display = std::env::var("DISPLAY").unwrap_or_default();
    assert!(
        !set("WAYLAND_DISPLAY") && !["", ":0", ":1"].contains(&display.as_str()),
        "this is not a virtual screen"
    );
    handfast_desktop::open(Path::new("/nonexistent")).unwrap()
}

/// Everything the model was told.
fn told(setup: &Setup) -> String {
    let requests = setup.requests.lock().unwrap();
    let messages = requests.last().unwrap()["messages"].as_array().unwrap();
    let texts = messages.iter().filter_map(|one| one["content"].as_str());
    texts.collect::<Vec<_>>().join("\n---\n")
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a virtual screen"]
async fn the_tools_work_on_real_windows() {
    let person = open();
    let _form = App::open(&*person, "--form", "The form");
    let _other = App::open(&*person, "--small", "The other");
    let look = ("look_at_window", json!({ "window": 2 }));
    let focus = |control: u32| {
        let arguments = json!({ "control": control, "action": "SetFocus" });
        ("use_control", arguments)
    };
    let text = |text: &str| ("type_text", json!({ "window": 2, "text": text }));
    let area = json!({ "x": 100, "y": 100, "width": 400, "height": 300 });
    let area = json!({ "window": 2, "change": "move", "area": area });
    let script = vec![
        Step::Call("list_windows", json!({})),
        Step::Calls(vec![("change_window", area), look.clone()]),
        Step::Calls(vec![focus(6), look.clone()]),
        Step::Calls(vec![text(" héllo 日本"), look.clone()]),
        Step::Call("look_at_screen", json!({})),
        // The place of the check box in the image.
        Step::Calls(vec![
            ("click", json!({ "x": 110, "y": 149, "what": "Agree" })),
            look.clone(),
        ]),
        Step::Calls(vec![focus(28), text("hunter2")]),
        Step::Calls(vec![look]),
        Step::Say("Done."),
    ];
    let mut setup = setup(Mode::Auto, Some(true), script).await;
    setup.desktop = Session::new(Box::new(|| Ok(open())));
    // Answering brings another window to the front, as a terminal would.
    let windows = Arc::clone(&person);
    setup.user.answers = Some(Box::new(move || {
        let id = |title: &str| {
            let all = windows.windows().unwrap();
            all.into_iter().find(|one| one.title == title).unwrap().id
        };
        let other = id("The other");
        windows.control_window(&other, WindowAction::Focus).unwrap();
        wait(|| {
            let all = windows.windows().unwrap();
            all.iter().any(|one| one.id == other && one.active)
        });
    }));
    let outcome = setup.run().await;
    let told = told(&setup);
    println!("{told}");
    assert_eq!(outcome, Outcome::Done("Done.".into()));
    let session = setup.desktop.clone();
    let close = move || session.close(Duration::from_secs(5));
    assert!(tokio::task::spawn_blocking(close).await.unwrap());
    // The box held "abc" before.
    assert!(told.contains("\"Name\" = \"abc héllo 日本\""));
    assert!(told.contains("\"Agree\", checked"));
    assert!(told.contains("This is a password box"));
    let asked = setup.user.asked.lock().unwrap().join("\n");
    assert!(asked.contains("type 9 characters") && asked.contains("click (left)"));
}
