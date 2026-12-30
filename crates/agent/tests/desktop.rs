//! Whole tasks on a pretend desktop.

#![allow(clippy::unwrap_used)]

mod support;

use handfast_agent::{Outcome, Provider, Session};
use handfast_desktop::{
    Button, Control, Controls, Desktop, Error, Frame, Key, Point, Rect, Result, Screen, Size,
    Window, WindowAction,
};
use handfast_policy::Mode;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use support::{Setup, Step, setup};

/// Writes down what reaches it. The windows are, from front to back: an editor
/// (1), a terminal (2) and what a test adds.
struct Pretend {
    screens: Vec<Screen>,
    windows: Mutex<Vec<Window>>,
    controls: Mutex<Vec<Control>>,
    /// The gray of the whole screen.
    shade: Mutex<u8>,
    log: Arc<Mutex<Vec<String>>>,
    /// Whether windows come to the front when asked.
    obeys: bool,
    /// How long each piece of text and reading the controls take.
    slow: Duration,
}

fn window(id: &str, app: &str) -> Window {
    Window {
        id: id.into(),
        title: format!("{id} title"),
        app: app.into(),
        pid: None,
        area: area(1000, 0, 1920, 1000),
        active: false,
        minimized: false,
    }
}

fn area(x: i32, y: i32, width: u32, height: u32) -> Rect {
    Rect {
        x,
        y,
        size: Size { width, height },
    }
}

fn control(id: &str, role: &str, name: &str) -> Control {
    Control {
        id: id.into(),
        depth: 1,
        role: role.into(),
        name: name.into(),
        value: None,
        enabled: true,
        focused: false,
        checked: None,
        actions: vec!["Press".into()],
    }
}

impl Pretend {
    fn new() -> Self {
        let mut editor = window("editor", "org.example.editor");
        editor.active = true;
        let mut text = control("c1", "text", "Body");
        text.focused = true;
        text.value = Some(String::new());
        Self {
            screens: vec![Screen {
                name: "one".into(),
                area: area(1000, 0, 1920, 1080),
            }],
            windows: Mutex::new(vec![editor, window("shell", "org.kde.konsole")]),
            controls: Mutex::new(vec![text, control("c2", "push button", "Bold")]),
            shade: Mutex::new(9),
            log: Arc::default(),
            obeys: true,
            slow: Duration::ZERO,
        }
    }
    fn write(&self, text: impl Into<String>) -> Result<()> {
        self.log.lock().unwrap().push(text.into());
        Ok(())
    }
    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
    fn raise(&self, id: &str) {
        let mut windows = self.windows.lock().unwrap();
        let index = windows.iter().position(|one| one.id == id).unwrap();
        let window = windows.remove(index);
        windows.insert(0, window);
        for (index, window) in windows.iter_mut().enumerate() {
            window.active = index == 0;
        }
    }
}

impl Desktop for Pretend {
    fn screens(&self) -> &[Screen] {
        &self.screens
    }
    fn locked(&self) -> Result<bool> {
        Ok(false)
    }
    fn frame(&self, _: usize, _: Option<u64>, _: Duration) -> Result<Frame> {
        let size = self.screens[0].area.size;
        Ok(Frame {
            size,
            rgba: vec![*self.shade.lock().unwrap(); size.width as usize * size.height as usize * 4],
            sequence: 1,
        })
    }
    fn move_pointer(&self, to: Point) -> Result<()> {
        self.write(format!("pointer {:.0},{:.0}", to.x, to.y))
    }
    fn button(&self, button: Button, pressed: bool) -> Result<()> {
        self.write(format!("{button:?} {pressed}"))
    }
    fn scroll(&self, right: i32, down: i32) -> Result<()> {
        self.write(format!("scroll {right},{down}"))
    }
    fn key(&self, key: Key, pressed: bool) -> Result<()> {
        self.write(format!("{key:?} {pressed}"))
    }
    fn type_text(&self, text: &str) -> Result<()> {
        self.write(format!("type {text}"))?;
        std::thread::sleep(self.slow);
        Ok(())
    }
    fn release_all(&self) -> Result<()> {
        self.write("release")
    }
    fn windows(&self) -> Result<Vec<Window>> {
        Ok(self.windows.lock().unwrap().clone())
    }
    fn control_window(&self, id: &str, action: WindowAction) -> Result<()> {
        self.write(format!("{action:?} {id}"))?;
        if action == WindowAction::Focus && self.obeys {
            self.raise(id);
        }
        Ok(())
    }
    fn controls(&self, _: &str) -> Result<Controls> {
        self.write("controls")?;
        std::thread::sleep(self.slow);
        Ok(Controls {
            items: self.controls.lock().unwrap().clone(),
            complete: true,
        })
    }
    fn invoke(&self, control: &str, action: &str) -> Result<()> {
        for one in self.controls.lock().unwrap().iter_mut() {
            if one.role == "status" {
                one.value = Some(format!("{control} was used"));
            }
        }
        self.write(format!("{action} {control}"))
    }
}

/// The real session turns accessibility off again here.
impl Drop for Pretend {
    fn drop(&mut self) {
        self.log.lock().unwrap().push("closed".into());
    }
}

fn call(name: &'static str, arguments: Value) -> Step {
    Step::Call(name, arguments)
}

fn list() -> Step {
    call("list_windows", json!({}))
}

async fn on(desktop: &Arc<Pretend>, mode: Mode, script: Vec<Step>) -> Setup {
    let mut setup = setup(mode, Some(true), script).await;
    let desktop: Arc<dyn Desktop> = Arc::<Pretend>::clone(desktop);
    setup.desktop = Session::new(Box::new(move || Ok(Arc::clone(&desktop))));
    setup
}

/// Everything except looking and letting go.
fn sent(desktop: &Pretend) -> Vec<String> {
    let mut log = desktop.log();
    log.retain(|line| line != "controls" && line != "release");
    log
}

#[tokio::test]
async fn typing_and_controls_work_and_need_a_look() {
    let desktop = Arc::new(Pretend::new());
    let script = vec![
        list(),
        call("look_at_window", json!({ "window": 1 })),
        call("type_text", json!({ "window": 1, "text": "héllo" })),
        call("use_control", json!({ "control": 4, "action": "Press" })),
        Step::Say("Done!"),
        call("look_at_window", json!({ "window": 1 })),
        Step::Say("Done."),
    ];
    let setup = on(&desktop, Mode::Full, script).await;
    assert_eq!(setup.run().await, Outcome::Done("Done.".into()));
    assert_eq!(sent(&desktop), ["type héllo", "Press c2"]);
    // Full mode does not ask for these, and what is typed is not in the log.
    assert!(setup.user.asked.lock().unwrap().is_empty());
    let log = std::fs::read_to_string(setup.home.join(".config/handfast/audit")).unwrap();
    assert!(log.contains("type 5 characters") && !log.contains("héllo"));
    assert_eq!(setup.requests.lock().unwrap().len(), 7);
}

#[tokio::test]
async fn an_answer_in_the_terminal_does_not_send_input_there() {
    for obeys in [true, false] {
        let mut desktop = Pretend::new();
        desktop.obeys = obeys;
        let desktop = Arc::new(desktop);
        let script = vec![
            list(),
            // The user answers here, which brings the terminal to the front.
            call("type_text", json!({ "window": 1, "text": "hello" })),
            Step::Say("ok"),
            Step::Say("ok"),
            Step::Say("ok"),
        ];
        let mut setup = on(&desktop, Mode::Auto, script).await;
        let person = Arc::clone(&desktop);
        setup.user.answers = Some(Box::new(move || person.raise("shell")));
        setup.run().await;
        assert_eq!(setup.user.asked.lock().unwrap().len(), 1);
        let expected: &[&str] = if obeys {
            &["Focus editor", "type hello"]
        } else {
            &["Focus editor"]
        };
        assert_eq!(sent(&desktop), expected);
    }
}

#[tokio::test]
async fn some_windows_get_nothing() {
    let desktop = Arc::new(Pretend::new());
    let vault = window("vault", "org.keepassxc.KeePassXC");
    desktop.windows.lock().unwrap().push(vault);
    for (step, answer) in [
        (
            call("type_text", json!({ "window": 2, "text": "ls" })),
            "terminals",
        ),
        (
            call("press_keys", json!({ "window": 2, "keys": ["enter"] })),
            "terminals",
        ),
        (call("look_at_window", json!({ "window": 3 })), "off limits"),
        (call("look_at_screen", json!({})), "off limits"),
        (
            call("press_keys", json!({ "window": 1, "keys": ["meta", "r"] })),
            if cfg!(target_os = "macos") {
                "Sent"
            } else {
                "system"
            },
        ),
        (
            call("type_text", json!({ "window": 1, "text": "ls\n" })),
            "one line",
        ),
    ] {
        let setup = on(&desktop, Mode::Full, vec![list(), step, Step::Say("ok")]).await;
        setup.run().await;
        let requests = format!("{:?}", setup.requests.lock().unwrap());
        assert!(requests.contains(answer), "{answer}: {requests}");
        assert!(!requests.contains("vault title"));
        if !cfg!(target_os = "macos") {
            assert!(sent(&desktop).is_empty(), "{:?}", desktop.log());
        }
    }
}

#[tokio::test]
async fn passwords_are_left_to_the_user() {
    let desktop = Arc::new(Pretend::new());
    let mut password = control("c1", "password text", "Password");
    password.focused = true;
    *desktop.controls.lock().unwrap() = vec![password];
    let script = vec![
        list(),
        call("type_text", json!({ "window": 1, "text": "hunter2" })),
        Step::Say("ok"),
    ];
    let setup = on(&desktop, Mode::Full, script).await;
    setup.run().await;
    assert!(sent(&desktop).is_empty());
}

#[tokio::test]
async fn clicks_land_where_the_image_shows() {
    let desktop = Arc::new(Pretend::new());
    let click = || call("click", json!({ "x": 728, "y": 409, "what": "the middle" }));
    let look = || call("look_at_screen", json!({}));
    let script = vec![look(), click(), look(), Step::Say("Done.")];
    let mut setup = on(&desktop, Mode::Full, script).await;
    // Too little to stop the click, but enough for a new image.
    let person = Arc::clone(&desktop);
    setup.user.answers = Some(Box::new(move || *person.shade.lock().unwrap() ^= 1));
    assert_eq!(setup.run().await, Outcome::Done("Done.".into()));
    assert_eq!(
        sent(&desktop),
        ["pointer 1961,540", "Left true", "Left false"]
    );
    assert_eq!(setup.user.asked.lock().unwrap().len(), 1);
    // Only the newest image is sent, after the answer to its call.
    let requests = setup.requests.lock().unwrap();
    let messages = requests.last().unwrap()["messages"].as_array().unwrap();
    let images = |message: &Value| message.to_string().contains("data:image/png;base64,");
    assert_eq!(messages.iter().filter(|one| images(one)).count(), 1);
    assert!(images(messages.last().unwrap()));
}

#[tokio::test]
async fn a_click_needs_the_same_screen() {
    let changes: [fn(&Pretend); 2] = [
        |desktop| desktop.windows.lock().unwrap()[0].area.x += 5,
        // As if a menu had closed.
        |desktop| *desktop.shade.lock().unwrap() = 200,
    ];
    for change in changes {
        let desktop = Arc::new(Pretend::new());
        let script = vec![
            call("look_at_screen", json!({})),
            call("click", json!({ "x": 9, "y": 9, "what": "a corner" })),
            Step::Say("ok"),
        ];
        let mut setup = on(&desktop, Mode::Full, script).await;
        let person = Arc::clone(&desktop);
        setup.user.answers = Some(Box::new(move || change(&person)));
        setup.run().await;
        assert_eq!(setup.user.asked.lock().unwrap().len(), 1);
        assert!(sent(&desktop).is_empty());
    }
}

#[tokio::test]
async fn typing_on_a_button_asks() {
    let desktop = Arc::new(Pretend::new());
    let mut button = control("c1", "push button", "Delete");
    button.focused = true;
    *desktop.controls.lock().unwrap() = vec![button];
    let script = vec![
        list(),
        call("look_at_window", json!({ "window": 1 })),
        call("type_text", json!({ "window": 1, "text": " " })),
        Step::Say("ok"),
    ];
    let mut setup = on(&desktop, Mode::Full, script).await;
    setup.user.approves = Some(false);
    setup.run().await;
    assert_eq!(setup.user.asked.lock().unwrap().len(), 1);
    assert!(sent(&desktop).is_empty());
}

#[tokio::test]
async fn closing_waits_for_the_work_to_end() {
    let mut desktop = Pretend::new();
    desktop.slow = Duration::from_millis(400);
    let log = Arc::clone(&desktop.log);
    let look = call("look_at_window", json!({ "window": 1 }));
    let mut setup = setup(Mode::Auto, None, vec![list(), look]).await;
    let desktop: Mutex<Option<Arc<dyn Desktop>>> = Mutex::new(Some(Arc::new(desktop)));
    setup.desktop = Session::new(Box::new(move || {
        Ok(desktop.lock().unwrap().take().unwrap())
    }));
    let has = |line: &str| log.lock().unwrap().iter().any(|one| one == line);
    setup.stop_time(|_| has("controls")).await;
    assert!(!has("closed"));
    let session = setup.desktop.clone();
    let close = move || session.close(Duration::from_secs(5));
    assert!(tokio::task::spawn_blocking(close).await.unwrap());
    assert!(has("closed"));
}

#[tokio::test]
async fn a_failed_input_ends_the_ones_after_it() {
    let tab = ("press_keys", json!({ "window": 1, "keys": ["tab"] }));
    for first in [
        ("use_control", json!({ "control": 99, "action": "Press" })),
        // `what` is missing.
        ("click", json!({ "x": 1, "y": 1 })),
    ] {
        let desktop = Arc::new(Pretend::new());
        let mut calls = vec![first];
        calls.extend(std::iter::repeat_n(tab.clone(), 9));
        let script = vec![list(), Step::Calls(calls), Step::Say("ok")];
        let setup = on(&desktop, Mode::Full, script).await;
        // The skipped ones do not count as failures.
        assert_eq!(setup.run().await, Outcome::Answered("ok".into()));
        assert!(sent(&desktop).is_empty());
    }
}

#[tokio::test]
async fn a_no_to_the_permission_dialog_is_final() {
    let opened = Arc::new(AtomicU32::new(0));
    let mut setup = setup(Mode::Auto, None, vec![list(), list(), Step::Say("ok")]).await;
    let count = Arc::clone(&opened);
    setup.desktop = Session::new(Box::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        Err(Error::PermissionDenied)
    }));
    assert_eq!(setup.run().await, Outcome::Answered("ok".into()));
    assert_eq!(opened.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn stopping_ends_input_at_once() {
    let limit = Duration::from_millis(500);
    let typing = json!({ "window": 1, "text": "x".repeat(1000) });
    let mut desktop = Pretend::new();
    desktop.slow = Duration::from_millis(100);
    let desktop = Arc::new(desktop);
    let setup = on(
        &desktop,
        Mode::Full,
        vec![list(), call("type_text", typing)],
    )
    .await;
    let time = setup.stop_time(|_| sent(&desktop).len() == 2).await;
    assert!(time < limit, "{time:?}");
    tokio::time::sleep(limit).await;
    assert_eq!(sent(&desktop).len(), 2);
    // Once right away, and once when the work noticed.
    assert_eq!(
        desktop.log().iter().filter(|one| *one == "release").count(),
        2
    );

    let mut desktop = Pretend::new();
    desktop.slow = Duration::from_secs(2);
    let desktop = Arc::new(desktop);
    let look = call("look_at_window", json!({ "window": 1 }));
    let setup = on(&desktop, Mode::Full, vec![list(), look]).await;
    let time = setup
        .stop_time(|_| desktop.log().contains(&"controls".into()))
        .await;
    assert!(time < limit, "{time:?}");
    // Closing waits for the work, but not longer than allowed.
    let session = setup.desktop.clone();
    let close = move || session.close(Duration::from_millis(100));
    assert!(!tokio::task::spawn_blocking(close).await.unwrap());
}

#[tokio::test]
async fn the_same_screen_is_not_sent_twice() {
    let desktop = Arc::new(Pretend::new());
    let look = || call("look_at_screen", json!({}));
    let script = vec![look(), look(), Step::Say("ok")];
    let setup = on(&desktop, Mode::Full, script).await;
    setup.run().await;
    assert!(setup.told().contains("Nothing on the screen has changed"));
    let requests = setup.requests.lock().unwrap();
    let last = requests.last().unwrap().to_string();
    // The first one is still there.
    assert_eq!(last.matches("data:image/png;base64,").count(), 1);
}

#[tokio::test]
async fn claude_loses_the_thoughts_after_a_removed_image() {
    let desktop = Arc::new(Pretend::new());
    let look = || call("look_at_screen", json!({}));
    let click = call("click", json!({ "x": 9, "y": 9, "what": "a corner" }));
    let script = vec![
        look(),
        // The screen changes while the user answers.
        click,
        look(),
        call("list_windows", json!({})),
        Step::Say("ok"),
    ];
    let mut setup = on(&desktop, Mode::Full, script).await;
    let person = Arc::clone(&desktop);
    setup.user.answers = Some(Box::new(move || *person.shade.lock().unwrap() = 200));
    setup.use_model(Provider::Anthropic, "claude-scripted");
    setup.run().await;

    let requests = setup.requests.lock().unwrap();
    let has = |request: usize| {
        let text = requests[request]["messages"].to_string();
        (1..=4)
            .filter(|number| text.contains(&format!("\"thought {number}\"")))
            .collect::<Vec<_>>()
    };
    // Before the image is replaced, nothing is lost.
    assert_eq!(has(2), [1, 2]);
    // The first thought came before the image, the others after it.
    assert_eq!(has(3), [1]);
    // Later thoughts stay again.
    assert_eq!(has(4), [1, 4]);
    let last = requests[4]["messages"].to_string();
    assert_eq!(last.matches("\"type\":\"image\"").count(), 1);
    assert!(requests[4].to_string().matches("cache_control").count() <= 4);
}

/// The messages up to each mark for the cache, without the marks.
fn cached_parts(request: &Value) -> Vec<String> {
    let messages = request["messages"].as_array().unwrap();
    let mark = r#""cache_control":{"type":"ephemeral"}"#;
    let mut parts = Vec::new();
    let mut before = String::new();
    for message in messages {
        let text = message.to_string();
        before += &text
            .replace(&format!("{mark},"), "")
            .replace(&format!(",{mark}"), "");
        if text.contains(mark) {
            parts.push(before.clone());
        }
    }
    parts
}

#[tokio::test]
async fn a_late_image_keeps_the_cache_before_the_old_one() {
    let desktop = Arc::new(Pretend::new());
    let look = || call("look_at_screen", json!({}));
    let list = || call("list_windows", json!({}));
    let click = call("click", json!({ "x": 9, "y": 9, "what": "a corner" }));
    // The click changes the screen, so the second image replaces the first.
    let script = vec![
        list(),
        look(),
        click,
        list(),
        list(),
        list(),
        list(),
        look(),
        list(),
        Step::Say("ok"),
    ];
    let mut setup = on(&desktop, Mode::Full, script).await;
    let person = Arc::clone(&desktop);
    setup.user.answers = Some(Box::new(move || *person.shade.lock().unwrap() = 200));
    setup.use_model(Provider::Anthropic, "claude-scripted");
    setup.run().await;
    let requests = setup.requests.lock().unwrap();
    assert_eq!(requests.len(), 10);
    // From the third on, each has a mark at a place that the one before marked
    // too, and nothing before that place is different.
    for pair in requests[1..].windows(2) {
        let [then, now] = [&pair[0], &pair[1]].map(cached_parts);
        assert!(now.iter().any(|part| then.contains(part)), "{now:#?}");
        assert!(pair[1].to_string().matches("cache_control").count() <= 4);
    }
}

#[tokio::test]
async fn the_model_sees_what_it_pressed_and_what_changed() {
    let desktop = Arc::new(Pretend::new());
    let status = control("c3", "status", "Line");
    desktop.controls.lock().unwrap().push(status);
    let script = vec![
        list(),
        call("look_at_window", json!({ "window": 1 })),
        call("use_control", json!({ "control": 4, "action": "Press" })),
        Step::Say("ok"),
    ];
    let setup = on(&desktop, Mode::Full, script).await;
    setup.run().await;
    let requests = setup.requests.lock().unwrap();
    let messages = requests[3]["messages"].as_array().unwrap();
    let told = messages.last().unwrap()["content"].as_str().unwrap();
    assert!(told.contains("push button \"Bold\""), "{told}");
    assert!(told.contains("status \"Line\" = \"c2 was used\""), "{told}");
    // The model has this list already.
    assert!(!told.contains("Windows from front"), "{told}");
}
