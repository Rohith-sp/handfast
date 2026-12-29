//! Whole tasks with a scripted model, which is a small server that speaks the
//! OpenAI protocol.

#![allow(clippy::unwrap_used)]

use handfast_agent::{Agent, Budget, Connection, Event, Model, Outcome, Provider, User};
use handfast_policy::{Audit, Mode, Policy, Request};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_util::sync::CancellationToken;

/// One answer of the scripted model.
#[derive(Clone)]
enum Step {
    Say(&'static str),
    Call(&'static str, Value),
    /// Several calls in one answer.
    Calls(Vec<(&'static str, Value)>),
    Error(u16),
    Hang,
}

struct Person {
    /// `None` never answers.
    approves: Option<bool>,
    asked: Mutex<Vec<String>>,
    limits: Mutex<u32>,
}

impl User for Person {
    async fn approve(&self, request: &Request, _: Option<&str>) -> bool {
        self.asked
            .lock()
            .unwrap()
            .push(request.action().to_string());
        match self.approves {
            Some(answer) => answer,
            None => std::future::pending().await,
        }
    }
    async fn go_on(&self, _: &str) -> bool {
        *self.limits.lock().unwrap() += 1;
        false
    }
    fn event(&self, event: Event<'_>) {
        println!("{event:?}");
    }
}

struct Setup {
    _folder: tempfile::TempDir,
    home: PathBuf,
    policy: Policy,
    model: Model,
    user: Person,
    requests: Arc<Mutex<Vec<Value>>>,
}

async fn setup(mode: Mode, approves: Option<bool>, script: Vec<Step>) -> Setup {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path().canonicalize().unwrap();
    let own = home.join(".config/handfast");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(home.join("work")).unwrap();
    let audit = Audit::open(&own.join("audit"), vec!["the-api-key".into()]).unwrap();
    let requests = Arc::default();
    let url = serve(script, Arc::clone(&requests)).await;
    let model = Model::new(Connection {
        provider: Provider::OpenAI,
        url: Some(url),
        key: Some("the-api-key".into()),
        model: "scripted".into(),
        budget: Some(Budget {
            input: 1.0,
            output: 1.0,
            limit: 1.0,
        }),
    });
    Setup {
        policy: Policy::new(mode, home.clone(), vec![own], audit).unwrap(),
        _folder: folder,
        home,
        model: model.unwrap(),
        user: Person {
            approves,
            asked: Mutex::default(),
            limits: Mutex::default(),
        },
        requests,
    }
}

impl Setup {
    async fn try_run(&self, stop: &CancellationToken) -> handfast_agent::Result<Outcome> {
        let agent = Agent {
            model: &self.model,
            policy: &self.policy,
            user: &self.user,
            home: self.home.clone(),
            directory: self.home.join("work"),
            steps: 12,
            secret_variables: Vec::new(),
        };
        agent.run("the task", stop).await
    }
    async fn run(&self) -> Outcome {
        self.try_run(&CancellationToken::new()).await.unwrap()
    }
    /// The last thing that the model was told.
    fn told(&self) -> String {
        let requests = self.requests.lock().unwrap();
        let messages = requests.last().unwrap()["messages"].as_array().unwrap();
        messages.last().unwrap()["content"].as_str().unwrap().into()
    }
    /// Stops the task once `ready`, and returns how long that took.
    async fn stop_time(&self, ready: impl Fn(&Self) -> bool) -> Duration {
        let stop = CancellationToken::new();
        let stopping = async {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !ready(self) {
                assert!(Instant::now() < deadline, "it did not begin");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            stop.cancel();
            Instant::now()
        };
        let (outcome, stopped) = tokio::join!(
            async { (self.try_run(&stop).await.unwrap(), Instant::now()) },
            stopping
        );
        assert_eq!(outcome.0, Outcome::Stopped);
        outcome.1 - stopped
    }
}

/// Answers each request with the next step, and repeats the last one.
async fn serve(script: Vec<Step>, requests: Arc<Mutex<Vec<Value>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            let body: Value = loop {
                let mut buffer = [0; 4096];
                let count = stream.read(&mut buffer).await.unwrap();
                assert!(count > 0, "the request was cut off");
                data.extend(&buffer[..count]);
                let text = String::from_utf8_lossy(&data);
                if let Some((head, body)) = text.split_once("\r\n\r\n")
                    && let Ok(body) = serde_json::from_str(body)
                {
                    assert!(head.starts_with("POST /v1/chat/completions"), "{head}");
                    assert!(head.contains("Bearer the-api-key"), "{head}");
                    break body;
                }
            };
            check_replies(&body);
            let number = {
                let mut requests = requests.lock().unwrap();
                requests.push(body);
                requests.len()
            };
            let step = script[(number - 1).min(script.len() - 1)].clone();
            let (status, message) = match step {
                Step::Hang => {
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(60)).await;
                        drop(stream);
                    });
                    continue;
                }
                Step::Error(status) => (status, json!({})),
                Step::Say(text) => (200, json!({ "role": "assistant", "content": text })),
                Step::Call(name, arguments) => (200, calls(number, &[(name, arguments)])),
                Step::Calls(all) => (200, calls(number, &all)),
            };
            let body = json!({
                "id": "x",
                "object": "chat.completion",
                "model": "scripted",
                "choices": [{ "index": 0, "message": message, "finish_reason": "stop" }],
                "usage": { "prompt_tokens": 1000, "completion_tokens": 10, "total_tokens": 1010 },
            })
            .to_string();
            let head = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all((head + &body).as_bytes()).await.unwrap();
        }
    });
    url
}

fn calls(number: usize, calls: &[(&str, Value)]) -> Value {
    let calls: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(index, (name, arguments))| {
            json!({
                "id": format!("call_{number}_{index}"),
                "type": "function",
                "function": { "name": name, "arguments": arguments.to_string() },
            })
        })
        .collect();
    json!({ "role": "assistant", "content": null, "tool_calls": calls })
}

/// Real services refuse a request if a call has no reply.
fn check_replies(request: &Value) {
    let messages = request["messages"].as_array().unwrap();
    let mut open: Vec<&Value> = Vec::new();
    for message in messages {
        if message["role"] == "tool" {
            let id = &message["tool_call_id"];
            open.remove(open.iter().position(|one| *one == id).unwrap());
        } else {
            assert!(open.is_empty(), "no reply to {open:?}");
        }
        let calls = message["tool_calls"].as_array();
        open.extend(calls.into_iter().flatten().map(|call| &call["id"]));
    }
    assert!(open.is_empty(), "no reply to {open:?}");
}

fn command(command: &str) -> Step {
    Step::Call("run_command", json!({ "command": command }))
}

#[tokio::test]
async fn a_checked_change_is_done() {
    let write = json!({ "path": "a.txt", "content": "hello" });
    let setup = setup(
        Mode::Auto,
        Some(false),
        vec![
            Step::Error(503),
            Step::Call("write_file", write),
            Step::Call("read", json!({ "path": "a.txt" })),
            Step::Say("It is there."),
        ],
    )
    .await;
    assert_eq!(setup.run().await, Outcome::Done("It is there.".into()));
    assert_eq!(setup.told(), "hello");
    // A new file in the user's folder needs no approval in this mode.
    assert!(setup.user.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_unchecked_change_is_not_done() {
    let write = json!({ "path": "a.txt", "content": "hello" });
    let setup = setup(
        Mode::Auto,
        None,
        vec![Step::Call("write_file", write), Step::Say("Done!")],
    )
    .await;
    assert_eq!(setup.run().await, Outcome::Unchecked("Done!".into()));
    assert!(setup.told().contains("not checked"));
}

#[tokio::test]
async fn the_user_decides_about_risky_actions() {
    let script = vec![
        Step::Call("delete", json!({ "path": "../b.txt" })),
        Step::Call("give_up", json!({ "reason": "no" })),
    ];
    for approves in [false, true] {
        let setup = setup(Mode::Full, Some(approves), script.clone()).await;
        let path = setup.home.join("b.txt");
        std::fs::write(&path, "x").unwrap();
        assert_eq!(setup.run().await, Outcome::GaveUp("no".into()));
        assert_eq!(path.exists(), !approves);
        let asked = setup.user.asked.lock().unwrap().clone();
        assert_eq!(asked, [format!("delete {} for good", path.display())]);
        if !approves {
            assert!(setup.told().contains("said no"));
        }
    }
}

#[tokio::test]
async fn own_files_and_bad_calls_are_refused() {
    for (call, answer) in [
        (
            Step::Call("read", json!({ "path": "~/.config/handfast/audit" })),
            "off limits",
        ),
        (Step::Call("read", json!({ "file": "x" })), "not valid"),
        (Step::Call("format_disk", json!({})), "not valid"),
    ] {
        let setup = setup(Mode::Full, Some(true), vec![call, Step::Say("ok")]).await;
        assert_eq!(setup.run().await, Outcome::Answered("ok".into()));
        assert!(setup.told().contains(answer), "{}", setup.told());
        assert!(setup.user.asked.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn going_in_circles_ends() {
    let missing = Step::Call("read", json!({ "path": "missing" }));
    let setup = setup(Mode::Auto, None, vec![missing]).await;
    let Outcome::GaveUp(reason) = setup.run().await else {
        panic!("it went on");
    };
    assert!(reason.contains("failed twice already"), "{reason}");
}

#[tokio::test]
async fn limits_ask_the_user() {
    let look = Step::Call("read", json!({ "path": "." }));
    let mut setup = setup(Mode::Auto, None, vec![look]).await;
    assert_eq!(
        setup.run().await,
        Outcome::GaveUp("The task has taken 12 steps.".into())
    );
    assert_eq!(setup.requests.lock().unwrap().len(), 12);

    let url = serve(
        vec![Step::Call("read", json!({ "path": "." }))],
        Arc::clone(&setup.requests),
    )
    .await;
    setup.model = Model::new(Connection {
        provider: Provider::OpenAI,
        url: Some(url),
        key: Some("the-api-key".into()),
        model: "scripted".into(),
        budget: Some(Budget {
            input: 1000.0,
            output: 1000.0,
            limit: 2.0,
        }),
    })
    .unwrap();
    assert_eq!(
        setup.run().await,
        Outcome::GaveUp("The task has cost about 2.02.".into())
    );
    assert_eq!(*setup.user.limits.lock().unwrap(), 2);
}

#[tokio::test]
async fn errors_do_not_show_the_key() {
    let setup = setup(Mode::Auto, None, vec![Step::Error(401)]).await;
    let error = setup.try_run(&CancellationToken::new()).await.unwrap_err();
    let error = error.to_string();
    assert!(
        error.contains("401") && !error.contains("the-api-key"),
        "{error}"
    );
}

#[tokio::test]
async fn stopping_is_fast() {
    let limit = Duration::from_millis(500);
    let hanging = setup(Mode::Auto, None, vec![Step::Hang]).await;
    assert!(
        hanging
            .stop_time(|s| s.requests.lock().unwrap().len() == 1)
            .await
            < limit
    );
    let waiting = setup(
        Mode::Auto,
        None,
        vec![Step::Call("delete", json!({ "path": "x" }))],
    )
    .await;
    assert!(
        waiting
            .stop_time(|s| s.user.asked.lock().unwrap().len() == 1)
            .await
            < limit
    );
    assert_eq!(waiting.user.asked.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn stopping_ends_everything_a_command_started() {
    // The inner shell would write the file if it went on.
    let script = if cfg!(windows) {
        "cmd /c 'echo x > started & ping -n 4 127.0.0.1 > nul & echo x > late'"
    } else {
        "sh -c 'echo x > started; sleep 2; echo x > late' & wait"
    };
    let setup = setup(Mode::Full, Some(true), vec![command(script)]).await;
    let time = setup
        .stop_time(|s| s.home.join("work/started").exists())
        .await;
    assert!(time < Duration::from_millis(500), "{time:?}");
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert!(!setup.home.join("work/late").exists());
}

#[tokio::test]
async fn the_output_of_a_command_counts_as_a_check() {
    let setup = setup(
        Mode::Auto,
        Some(true),
        vec![command("echo hi > a; cat a"), Step::Say("Done.")],
    )
    .await;
    assert_eq!(setup.run().await, Outcome::Done("Done.".into()));
    assert_eq!(setup.told(), "hi");
    assert_eq!(setup.user.asked.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_failed_command_can_be_tried_again_after_a_change() {
    let test = || command("cat result.txt; exit $(cat code.txt)");
    let write =
        |code: &str| Step::Call("write_file", json!({ "path": "code.txt", "content": code }));
    let setup = setup(
        Mode::Full,
        Some(true),
        vec![
            Step::Call(
                "write_file",
                json!({ "path": "result.txt", "content": "ran" }),
            ),
            write("1"),
            test(),
            write("2"),
            test(),
            write("3"),
            test(),
            write("0"),
            test(),
            Step::Say("Fixed."),
        ],
    )
    .await;
    assert_eq!(setup.run().await, Outcome::Done("Fixed.".into()));
    assert_eq!(setup.told(), "ran");
}

#[tokio::test]
async fn a_no_is_final() {
    let delete = || Step::Call("delete", json!({ "path": "x" }));
    let edit = json!({ "path": "x", "old": "a", "new": "b" });
    let setup = setup(
        Mode::Ask,
        Some(false),
        vec![
            delete(),
            Step::Call("edit_file", edit),
            delete(),
            Step::Say("Done!"),
        ],
    )
    .await;
    std::fs::write(setup.home.join("work/x"), "a").unwrap();
    // Nothing was changed, whatever the model says.
    assert_eq!(setup.run().await, Outcome::Answered("Done!".into()));
    assert_eq!(setup.told(), "The user already said no to this.");
    assert_eq!(setup.user.asked.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn several_calls_in_one_answer_all_get_replies() {
    let setup = setup(
        Mode::Auto,
        None,
        vec![
            Step::Calls(vec![
                ("write_file", json!({ "path": "a", "content": "1" })),
                ("read", json!({ "path": "missing" })),
                ("read", json!({ "path": "a" })),
            ]),
            Step::Say("Done."),
        ],
    )
    .await;
    assert_eq!(setup.run().await, Outcome::Done("Done.".into()));
    assert_eq!(setup.told(), "1");
}
