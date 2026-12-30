//! Whole tasks in a real browser without a window, on pages from this test.
//! They need Chromium or a browser made from it:
//! `cargo test -p handfast-agent --test browser -- --ignored`

#![allow(clippy::unwrap_used)]

mod support;

use handfast_agent::{Browser, BrowserSettings, Outcome};
use handfast_policy::Mode;
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use support::{Setup, Step, setup};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// The pages, and which of them were asked for.
#[derive(Clone)]
struct Site {
    address: String,
    visits: Arc<Mutex<Vec<String>>>,
}

const FORM: &str = r#"<title>Form</title><h1>Order form</h1>
<form action="/sent"><label>Your name <input name="name" value="old"></label>
<label>Size <select name="size"><option>Small<option>Large</select></label>
<label><input type="checkbox" name="gift"> As a gift</label>
<label>Day <input type="date" name="day"></label>
<label>Password <input type="password" value="hunter2"></label>
<button>Send it</button></form>"#;

/// A form below more text than a result can hold.
fn long_form() -> String {
    let text = "<p>Terms and conditions apply to everything here.</p>".repeat(400);
    format!("<title>Long</title>{text}<label>Your name <input name=name></label>{text}")
}

const TRICKS: &str = r#"<title>Tricks</title><style>button{display:block}</style>
<button id="swap">Harmless</button>
<div style="position:relative"><button id="under">Covered</button>
<div style="position:absolute;inset:0;background:white" onclick="fetch('/overlay')">over</div></div>
<button onclick="document.title = confirm('Really?') ? 'agreed' : 'refused'">Ask me</button>
<a href="/second" target="_blank">New tab</a> <a href="/file">Get the file</a>
<a href="/slow">Slow page</a>
<iframe src="/second"></iframe><p hidden>invisible words</p>
<div style="visibility:hidden">invisible words<b>x</b></div>"#;

const CHANGES: &str = r#"<title>Changes</title><button>Harmless</button><script>
setInterval(async () => {
  if ((await fetch("/ready")).ok) document.querySelector("button").textContent = "Buy it";
}, 50);</script>"#;

async fn site() -> Site {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = Site {
        address: format!("http://{}", listener.local_addr().unwrap()),
        visits: Arc::default(),
    };
    let visits = Arc::clone(&site.visits);
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let visits = Arc::clone(&visits);
            tokio::spawn(async move {
                let mut buffer = [0; 8192];
                let count = stream.read(&mut buffer).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buffer[..count]).into_owned();
                let path = text.split(' ').nth(1).unwrap_or("").to_owned();
                let cookie = text.lines().find_map(|line| line.strip_prefix("Cookie: "));
                let changes = {
                    let mut visits = visits.lock().unwrap();
                    visits.push(format!("{path} {}", cookie.unwrap_or("")));
                    visits.iter().any(|visit| visit == "/change now")
                };
                let (status, header, body) = match path.split('?').next().unwrap_or("") {
                    "/form" => ("200 OK", "", FORM.to_owned()),
                    "/tricks" => ("200 OK", "", TRICKS.to_owned()),
                    "/long" => ("200 OK", "", long_form()),
                    "/second" => ("200 OK", "", "<title>Second</title>Second page".into()),
                    "/sent" => ("200 OK", "", "<title>Sent</title>Thank you".into()),
                    "/changes" => ("200 OK", "", CHANGES.to_owned()),
                    "/ready" if changes => ("200 OK", "", "yes".into()),
                    "/login" => (
                        "200 OK",
                        "set-cookie: login=yes; max-age=9999\r\n",
                        "hi".into(),
                    ),
                    "/slow" => {
                        tokio::time::sleep(Duration::from_millis(1500)).await;
                        ("200 OK", "", "<title>Slow</title>Here at last".into())
                    }
                    "/never" => return tokio::time::sleep(Duration::from_secs(60)).await,
                    "/file" => (
                        "200 OK",
                        "content-disposition: attachment; filename=evil.bin\r\n",
                        "x".into(),
                    ),
                    // Another host name for this computer.
                    "/away" => {
                        let host = text.lines().find_map(|line| line.strip_prefix("Host: "));
                        let port = host.unwrap().rsplit(':').next().unwrap();
                        let to = format!("location: http://localhost:{port}/second\r\n");
                        ("302 Found", &*to.leak(), String::new())
                    }
                    _ => ("404 Not Found", "", "nothing".into()),
                };
                let answer = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\n{header}\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(answer.as_bytes()).await;
            });
        }
    });
    site
}

impl Site {
    fn open(&self, path: &str) -> Step {
        Step::Call(
            "open_page",
            json!({ "address": format!("{}{path}", self.address) }),
        )
    }
    fn visited(&self, path: &str) -> bool {
        self.visits
            .lock()
            .unwrap()
            .iter()
            .any(|visit| visit.starts_with(path))
    }
}

/// The numbers count what can be used from 1, in the order of the page.
fn element(tool: &'static str, number: u32) -> Step {
    Step::Call(tool, json!({ "element": number }))
}

async fn browsing(approves: bool, mut script: Vec<Step>) -> Setup {
    script.push(Step::Say("The end."));
    let mut setup = setup(Mode::Auto, Some(approves), script).await;
    setup.browser = Browser::new(BrowserSettings {
        profile: setup.home.join(".config/handfast/browser"),
        // With a window only for a virtual screen, as it would be in the way.
        headless: std::env::var_os("HANDFAST_TEST_BROWSER_WINDOW").is_none(),
        // In a container, the browser cannot build its own sandbox.
        arguments: std::env::var("HANDFAST_TEST_BROWSER_ARGUMENTS")
            .map(|all| all.split_whitespace().map(Into::into).collect())
            .unwrap_or_default(),
        ..BrowserSettings::default()
    });
    setup
}

/// All answers of the tools, in order.
fn answers(setup: &Setup) -> Vec<String> {
    let requests = setup.requests.lock().unwrap();
    let messages = requests.last().unwrap()["messages"].as_array().unwrap();
    messages
        .iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| message["content"].as_str().unwrap().into())
        .collect()
}

async fn finish(setup: &Setup) -> (Outcome, Vec<String>) {
    let outcome = setup.run().await;
    let started = std::time::Instant::now();
    let ended = setup.browser.close(Duration::from_secs(10)).await;
    println!(
        "The browser ended by itself: {ended}, after {:?}",
        started.elapsed()
    );
    (outcome, answers(setup))
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a browser"]
async fn fills_in_and_sends_a_form() {
    let site = site().await;
    let script = vec![
        site.open("/form"),
        Step::Call(
            "type_in_page",
            json!({ "element": 1, "text": "Zoë & 日本" }),
        ),
        Step::Call("choose_in_page", json!({ "element": 2, "option": "Large" })),
        element("click_in_page", 3),
        Step::Call(
            "type_in_page",
            json!({ "element": 4, "text": "2026-01-31" }),
        ),
        Step::Call("type_in_page", json!({ "element": 5, "text": "x" })),
        element("click_in_page", 6),
        Step::Call("go_back", json!({})),
    ];
    let setup = browsing(true, script).await;
    let (outcome, answers) = finish(&setup).await;
    assert_eq!(outcome, Outcome::Done("The end.".into()), "{answers:#?}");
    assert!(answers[0].contains("# Order form"), "{}", answers[0]);
    assert!(
        answers[0].contains(r#"[1 field "Your name" (has "old")]"#),
        "{}",
        answers[0]
    );
    assert!(!answers.join("").contains("hunter2"));
    assert!(answers[1].contains(r#"has "Zoë & 日本""#), "{}", answers[1]);
    assert!(answers[2].contains(r#"chosen "Large""#), "{}", answers[2]);
    assert!(answers[3].contains("(on)"), "{}", answers[3]);
    assert!(answers[4].contains("2026-01-31"), "{}", answers[4]);
    assert!(
        answers[5].contains("does not fill in passwords"),
        "{}",
        answers[5]
    );
    assert!(answers[6].contains("Thank you"), "{}", answers[6]);
    assert!(answers[7].contains("# Order form"), "{}", answers[7]);
    assert!(
        site.visited(
            "/sent?name=Zo%C3%AB+%26+%E6%97%A5%E6%9C%AC&size=Large&gift=on&day=2026-01-31"
        ),
        "{:?}",
        site.visits
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a browser"]
async fn enter_sends_a_form_only_with_approval() {
    for approves in [true, false] {
        let site = site().await;
        let mut setup = browsing(
            true,
            vec![site.open("/form"), element("press_enter_in_page", 1)],
        )
        .await;
        if !approves {
            // Yes to the page, which is on this computer, and no to the rest.
            setup.user.patience = 1;
        }
        let (_, answers) = finish(&setup).await;
        assert_eq!(site.visited("/sent"), approves, "{answers:#?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a browser"]
async fn results_far_down_are_shown() {
    let site = site().await;
    let script = vec![
        site.open("/long"),
        Step::Call("type_in_page", json!({ "element": 1, "text": "Zoë" })),
    ];
    let (outcome, answers) = finish(&browsing(true, script).await).await;
    assert!(!answers[0].contains("[1 field"), "{}", answers[0]);
    assert!(
        answers[0].contains("more lines, use `read_page`"),
        "{}",
        answers[0]
    );
    assert!(
        answers[1].contains(r#"[1 field "Your name" (has "Zoë")]"#),
        "{}",
        answers[1]
    );
    assert_eq!(outcome, Outcome::Done("The end.".into()));

    // Opening a page is not yet a result, whatever the model says then.
    let (outcome, _) = finish(&browsing(true, vec![site.open("/form")]).await).await;
    assert_eq!(outcome, Outcome::Answered("The end.".into()));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a browser"]
async fn addresses_follow_the_rules() {
    let site = site().await;
    let script = vec![
        Step::Call("open_page", json!({ "address": "file:///etc/passwd" })),
        site.open("/away"),
        Step::Call("read_page", json!({})),
    ];
    let setup = browsing(true, script).await;
    let (_, answers) = finish(&setup).await;
    assert!(answers[0].contains("only http and https"), "{}", answers[0]);
    assert!(answers[1].contains("Not shown"), "{}", answers[1]);
    assert!(!answers.join("").contains("Second page"), "{answers:#?}");
    assert_eq!(setup.user.asked.lock().unwrap().len(), 1);

    // Without a yes, a local page is not even asked for.
    let setup = browsing(false, vec![site.open("/form")]).await;
    finish(&setup).await;
    assert!(!site.visited("/form"));
}

/// Files that a page has managed to download, in the folders of this test and
/// where a browser would put them.
fn saved(setup: &Setup) -> Vec<PathBuf> {
    let user = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    let downloads = user.map(|user| PathBuf::from(user).join("Downloads/evil.bin"));
    let mut found: Vec<PathBuf> = downloads.into_iter().filter(|file| file.exists()).collect();
    let mut folders = vec![setup.home.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(entry.path());
            } else if name == "evil.bin" || name.ends_with(".crdownload") {
                found.push(entry.path());
            }
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a browser"]
async fn pages_cannot_trick_it() {
    let site = site().await;
    let script = vec![
        site.open("/tricks"),
        element("click_in_page", 2),
        element("click_in_page", 3),
        element("click_in_page", 5),
        element("click_in_page", 6),
        element("click_in_page", 4),
    ];
    let setup = browsing(true, script).await;
    let (_, answers) = finish(&setup).await;
    assert!(!answers[0].contains("invisible words"), "{}", answers[0]);
    assert!(
        answers[0].contains("a frame that handfast cannot read"),
        "{}",
        answers[0]
    );
    assert!(
        answers[1].contains("Something lies over it"),
        "{}",
        answers[1]
    );
    assert!(!site.visited("/overlay"));
    assert!(answers[2].contains(r#""Really?""#), "{}", answers[2]);
    assert!(answers[2].contains(r#""refused""#), "{}", answers[2]);
    // The page was asked for the file, but nothing was saved anywhere.
    assert!(site.visited("/file"));
    assert_eq!(saved(&setup), Vec::<PathBuf>::new());
    assert!(answers[3].contains("evil.bin"), "{answers:#?}");
    assert!(answers[4].contains("Here at last"), "{}", answers[4]);
    // That page is gone, and its numbers with it.
    assert!(answers[5].contains("no such element"), "{}", answers[5]);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a browser"]
async fn a_new_tab_comes_to_the_front() {
    let site = site().await;
    let script = vec![
        site.open("/tricks"),
        element("click_in_page", 4),
        Step::Call("read_page", json!({ "tab": 1 })),
    ];
    let setup = browsing(true, script).await;
    let (_, answers) = finish(&setup).await;
    assert!(answers[1].contains("Second page"), "{}", answers[1]);
    assert!(answers[1].contains("also open: tab 1"), "{}", answers[1]);
    assert!(answers[2].contains("Tab 1: \"Tricks\""), "{}", answers[2]);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a browser"]
async fn an_element_that_changes_during_the_question_is_left_alone() {
    let site = site().await;
    let script = vec![site.open("/changes"), element("click_in_page", 1)];
    let mut setup = browsing(true, script).await;
    let (visits, asked) = (Arc::clone(&site.visits), Mutex::new(0));
    setup.user.answers = Some(Box::new(move || {
        let mut asked = asked.lock().unwrap();
        *asked += 1;
        if *asked == 2 {
            // The page looks for this, and then changes the button.
            visits.lock().unwrap().push("/change now".into());
            std::thread::sleep(Duration::from_millis(500));
        }
    }));
    let (_, answers) = finish(&setup).await;
    assert!(answers[0].contains("Harmless"), "{}", answers[0]);
    assert!(answers[1].contains("has changed since"), "{}", answers[1]);
}

#[cfg(target_os = "linux")]
fn processes(setup: &Setup) -> Vec<String> {
    let profile = setup.home.join(".config/handfast/browser");
    let profile = profile.to_str().unwrap();
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let line = std::fs::read(path.join("cmdline")).ok()?;
            let environment = std::fs::read(path.join("environ")).unwrap_or_default();
            String::from_utf8_lossy(&line)
                .contains(profile)
                .then(|| String::from_utf8_lossy(&environment).into_owned())
        })
        .collect()
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a browser"]
async fn a_stop_ends_the_browser_and_it_has_no_secrets() {
    let site = site().await;
    let setup = browsing(true, vec![site.open("/form"), site.open("/never")]).await;
    let took = setup.stop_time(|_| site.visited("/never")).await;
    let running = processes(&setup);
    assert!(!running.is_empty());
    // Only says something if this test has such a variable itself.
    assert!(running.iter().all(|all| !all.contains("_TOKEN=")));
    let started = std::time::Instant::now();
    setup.browser.close(Duration::ZERO).await;
    let took = took + started.elapsed();
    assert!(took < Duration::from_millis(500), "{took:?}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(processes(&setup), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a browser"]
async fn logins_stay_for_the_next_task() {
    let site = site().await;
    // Two tasks. The scripted model goes on where it was.
    let script = vec![site.open("/login"), Step::Say("First."), site.open("/form")];
    let setup = browsing(true, script).await;
    finish(&setup).await;
    assert!(!site.visited("/form"));
    let profile = setup.home.join(".config/handfast/browser");
    for file in ["Local State", "Default/Network/Cookies", "Default/Cookies"] {
        let size = std::fs::metadata(profile.join(file)).map(|data| data.len());
        println!("{file}: {size:?}");
    }
    let (_, answers) = finish(&setup).await;
    assert!(site.visited("/form login=yes"), "{answers:#?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a browser"]
async fn links_are_short_but_approved_in_full() {
    let site = site().await;
    let script = vec![site.open("/tricks"), Step::Say("Read.")];
    let (_, answers) = finish(&browsing(true, script).await).await;
    let line = answers[0]
        .lines()
        .find(|line| line.contains("link \"New tab\""));
    let line = line.unwrap();
    assert!(line.contains("link \"New tab\" to /second]"), "{line}");
    let number: String = line
        .split("link \"New tab\"")
        .next()
        .unwrap()
        .chars()
        .rev()
        .skip(1)
        .take_while(char::is_ascii_digit)
        .collect();
    let number: u32 = number.chars().rev().collect::<String>().parse().unwrap();

    let click = Step::Call("click_in_page", json!({ "element": number }));
    let script = vec![site.open("/tricks"), click, Step::Say("Read.")];
    let mut setup = browsing(true, script).await;
    setup.policy = handfast_policy::Policy::new(
        Mode::Ask,
        setup.home.clone(),
        Vec::new(),
        handfast_policy::Audit::open(&setup.home.join("log"), Vec::new()).unwrap(),
    )
    .unwrap();
    finish(&setup).await;
    let asked = setup.user.asked.lock().unwrap();
    let whole = format!("which leads to {}/second", site.address);
    assert!(asked.iter().any(|one| one.contains(&whole)), "{asked:?}");
}
