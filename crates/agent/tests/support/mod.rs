//! A scripted model, which is a small server that speaks the OpenAI protocol
//! and the one of Anthropic,
//! and a person who answers its questions.

#![allow(clippy::unwrap_used, dead_code)]

use handfast_agent::{
    Agent, Browser, BrowserSettings, Budget, Connection, Event, Model, Outcome, Provider, Session,
    User,
};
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
pub enum Step {
    Say(&'static str),
    Call(&'static str, Value),
    /// Several calls in one answer.
    Calls(Vec<(&'static str, Value)>),
    Error(u16),
    /// Too many requests, with how many seconds to wait.
    Busy(u32),
    Hang,
}

pub struct Person {
    /// `None` never answers.
    pub approves: Option<bool>,
    /// Says no after this many answers.
    pub patience: usize,
    /// What else happens when this person answers.
    pub answers: Option<Box<dyn Fn() + Send + Sync>>,
    pub asked: Mutex<Vec<String>>,
    pub limits: Mutex<u32>,
}

impl User for Person {
    async fn approve(&self, request: &Request, _: Option<&str>) -> bool {
        let count = {
            let mut asked = self.asked.lock().unwrap();
            asked.push(request.action().to_string());
            asked.len()
        };
        if let Some(answers) = &self.answers {
            answers();
        }
        match self.approves {
            Some(answer) => answer && count <= self.patience,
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

pub struct Setup {
    _folder: tempfile::TempDir,
    pub home: PathBuf,
    pub policy: Policy,
    pub model: Model,
    pub user: Person,
    pub desktop: Session,
    pub browser: Browser,
    pub requests: Arc<Mutex<Vec<Value>>>,
    /// Of the scripted model.
    pub url: String,
    pub context: usize,
    pub checker: Option<Model>,
}

pub async fn setup(mode: Mode, approves: Option<bool>, script: Vec<Step>) -> Setup {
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
        url: Some(url.clone()),
        key: Some("the-api-key".into()),
        model: "scripted".into(),
        images: true,
        budget: Some(Budget {
            input: 1.0,
            cached: None,
            output: 1.0,
            limit: 1.0,
        }),
    });
    Setup {
        policy: Policy::new(mode, home.clone(), vec![own], audit).unwrap(),
        _folder: folder,
        model: model.unwrap(),
        user: Person {
            approves,
            patience: usize::MAX,
            answers: None,
            asked: Mutex::default(),
            limits: Mutex::default(),
        },
        // Most tasks must never open it.
        desktop: Session::new(Box::new(|| panic!("the desktop was opened"))),
        browser: Browser::new(BrowserSettings {
            program: Some("no-browser-in-this-test".into()),
            profile: home.join(".config/handfast/browser"),
            ..BrowserSettings::default()
        }),
        home,
        requests,
        url,
        context: usize::MAX,
        checker: None,
    }
}

impl Setup {
    pub async fn try_run(&self, stop: &CancellationToken) -> handfast_agent::Result<Outcome> {
        let agent = Agent {
            model: &self.model,
            checker: self.checker.as_ref(),
            policy: &self.policy,
            user: &self.user,
            home: self.home.clone(),
            directory: self.home.join("work"),
            steps: 12,
            context: self.context,
            secret_variables: Vec::new(),
            desktop: &self.desktop,
            browser: &self.browser,
        };
        agent.run("the task", stop).await
    }
    pub async fn run(&self) -> Outcome {
        self.try_run(&CancellationToken::new()).await.unwrap()
    }
    /// Uses the same script under another name and protocol.
    pub fn use_model(&mut self, provider: Provider, name: &str) {
        self.model = Model::new(Connection {
            provider,
            url: Some(self.url.clone()),
            key: Some("the-api-key".into()),
            model: name.into(),
            images: true,
            budget: None,
        })
        .unwrap();
    }
    /// Adds a checker with its own script, and returns what it is asked.
    pub async fn add_checker(&mut self, prices: bool, script: Vec<Step>) -> Arc<Mutex<Vec<Value>>> {
        let requests = Arc::default();
        let url = serve(script, Arc::clone(&requests)).await;
        let model = Model::new(Connection {
            provider: Provider::OpenAI,
            url: Some(url),
            key: Some("the-api-key".into()),
            model: "scripted-checker".into(),
            images: false,
            budget: prices.then_some(Budget {
                input: 1.0,
                cached: None,
                output: 1.0,
                limit: 1.0,
            }),
        });
        self.checker = Some(model.unwrap());
        requests
    }
    /// What the audit log has about each event of this kind.
    pub fn log(&self, event: &str) -> Vec<Value> {
        let log = std::fs::read_to_string(self.home.join(".config/handfast/audit")).unwrap();
        log.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .filter(|entry: &Value| entry["event"] == event)
            .collect()
    }
    /// The last thing that the model was told.
    pub fn told(&self) -> String {
        let requests = self.requests.lock().unwrap();
        let messages = requests.last().unwrap()["messages"].as_array().unwrap();
        messages.last().unwrap()["content"].as_str().unwrap().into()
    }
    /// Stops the task once `ready`, and returns how long that took.
    pub async fn stop_time(&self, ready: impl Fn(&Self) -> bool) -> Duration {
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
pub async fn serve(script: Vec<Step>, requests: Arc<Mutex<Vec<Value>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        // Summaries are extra, so that a script does not have to know when.
        let mut summaries = 0;
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            let (anthropic, body): (bool, Value) = loop {
                let mut buffer = [0; 4096];
                let count = stream.read(&mut buffer).await.unwrap();
                assert!(count > 0, "the request was cut off");
                data.extend(&buffer[..count]);
                let text = String::from_utf8_lossy(&data);
                if let Some((head, body)) = text.split_once("\r\n\r\n")
                    && let Ok(body) = serde_json::from_str(body)
                {
                    let anthropic = head.starts_with("POST /v1/messages");
                    assert!(
                        anthropic || head.starts_with("POST /v1/chat/completions"),
                        "{head}"
                    );
                    assert!(head.contains("the-api-key"), "{head}");
                    break (anthropic, body);
                }
            };
            if !anthropic {
                check_replies(&body);
            }
            let messages = body["messages"].as_array().unwrap();
            let summary = messages.last().unwrap()["content"]
                .to_string()
                .contains("Write that summary now");
            // About as many as a real service would count.
            let size = 1000.max(body["messages"].to_string().len() / 4);
            let number = {
                let mut requests = requests.lock().unwrap();
                requests.push(body);
                requests.len()
            };
            let step = if summary {
                summaries += 1;
                Step::Say("The summary by the model.")
            } else {
                script[(number - summaries - 1).min(script.len() - 1)].clone()
            };
            let wait = match step {
                Step::Busy(seconds) => format!("retry-after: {seconds}\r\n"),
                _ => String::new(),
            };
            let (status, message) = match step {
                Step::Hang => {
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(60)).await;
                        drop(stream);
                    });
                    continue;
                }
                Step::Error(status) => (status, json!({})),
                Step::Busy(_) => (429, json!({})),
                Step::Say(text) => (200, json!({ "role": "assistant", "content": text })),
                Step::Call(name, arguments) => (200, calls(number, &[(name, arguments)])),
                Step::Calls(all) => (200, calls(number, &all)),
            };
            let body = if anthropic {
                as_anthropic(number, &message)
            } else {
                json!({
                    "id": "x",
                    "object": "chat.completion",
                    "model": "scripted",
                    "choices": [{ "index": 0, "message": message, "finish_reason": "stop" }],
                    "usage": {
                        "prompt_tokens": size,
                        "completion_tokens": 10,
                        "total_tokens": size + 10,
                        "prompt_tokens_details": { "cached_tokens": 600 },
                    },
                })
            }
            .to_string();
            let head = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n{wait}\
                 content-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all((head + &body).as_bytes()).await.unwrap();
        }
    });
    url
}

/// The same answer as Anthropic would send it, with a thought before it.
fn as_anthropic(number: usize, message: &Value) -> Value {
    let mut content = vec![json!({
        "type": "thinking",
        "thinking": "",
        "signature": format!("thought {number}"),
    })];
    if let Some(text) = message["content"].as_str() {
        content.push(json!({ "type": "text", "text": text }));
    }
    for call in message["tool_calls"].as_array().into_iter().flatten() {
        let input = call["function"]["arguments"].as_str().unwrap();
        content.push(json!({
            "type": "tool_use",
            "id": call["id"],
            "name": call["function"]["name"],
            "input": serde_json::from_str::<Value>(input).unwrap(),
        }));
    }
    json!({
        "id": "x",
        "type": "message",
        "role": "assistant",
        "model": "scripted",
        "content": content,
        "stop_reason": "end_turn",
        "usage": {
            "input_tokens": 100,
            "cache_read_input_tokens": 700,
            "cache_creation_input_tokens": 200,
            "output_tokens": 10,
        },
    })
}

pub fn calls(number: usize, calls: &[(&str, Value)]) -> Value {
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
pub fn check_replies(request: &Value) {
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

pub fn command(command: &str) -> Step {
    Step::Call("run_command", json!({ "command": command }))
}
