//! Whole tasks with commands and files.

#![allow(clippy::unwrap_used)]

mod support;

use handfast_agent::{Budget, Connection, Model, Outcome, Provider};
use handfast_policy::Mode;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use support::{Step, command, serve, setup};
use tokio_util::sync::CancellationToken;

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
    assert!(setup.told().contains("does not count yet"));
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
        images: true,
        budget: Some(Budget {
            input: 1000.0,
            cached: None,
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

/// Takes the marks for the cache out of a request.
fn without_marks(value: &Value) -> Value {
    match value {
        Value::Object(fields) => fields
            .iter()
            .filter(|(name, _)| *name != "cache_control")
            .map(|(name, value)| (name.clone(), without_marks(value)))
            .collect(),
        Value::Array(values) => values.iter().map(without_marks).collect(),
        value => value.clone(),
    }
}

#[tokio::test]
async fn the_provider_can_cache_the_conversation() {
    let read = || Step::Call("read", json!({ "path": "." }));
    let script = vec![read(), read(), read(), Step::Say("ok")];
    let mut setup = setup(Mode::Auto, None, script).await;
    setup.use_model(Provider::Anthropic, "claude-scripted");
    setup.run().await;

    let requests = setup.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    for request in requests.iter() {
        let marks = request.to_string().matches("cache_control").count();
        assert!((1..=4).contains(&marks), "{request}");
        assert!(request["system"].to_string().contains("cache_control"));
    }
    for request in &requests[1..] {
        let newest = request["messages"].as_array().unwrap().last().unwrap();
        assert!(newest.to_string().contains("cache_control"), "{newest}");
    }
    // Only what is the same from the beginning can come from the cache.
    for pair in requests.windows(2) {
        let [then, now] = [&pair[0], &pair[1]].map(without_marks);
        assert_eq!(then["system"], now["system"]);
        assert_eq!(then["tools"], now["tools"]);
        let [then, now] = [&then, &now].map(|request| request["messages"].as_array().unwrap());
        assert!(now.starts_with(then));
    }

    let log = setup.log("model");
    assert_eq!(log.len(), 4);
    assert_eq!(setup.log("start")[0]["outcome"], "claude-scripted");
    let task = &setup.log("task")[0];
    assert_eq!(task["outcome"], "answered");
    let total = json!({ "input": 4000, "cached": 2800, "written": 800, "output": 40 });
    assert_eq!(task["tokens"], total);
    let tokens = json!({ "input": 1000, "cached": 700, "written": 200, "output": 10 });
    assert_eq!(log[0]["tokens"], tokens);
    assert!(log[0]["milliseconds"].is_u64());
    let results = setup.log("result");
    assert_eq!(results.len(), 3);
    assert!(results[0]["milliseconds"].is_u64());
}

#[tokio::test]
async fn new_openai_models_get_marks_too() {
    // Without marks, `genai` turns the cache of these models off.
    let read = Step::Call("read", json!({ "path": "." }));
    let mut setup = setup(Mode::Auto, None, vec![read, Step::Say("ok")]).await;
    setup.use_model(Provider::OpenAI, "gpt-6-scripted");
    setup.run().await;
    let requests = setup.requests.lock().unwrap();
    let marks = |request: &Value| {
        request
            .to_string()
            .matches("prompt_cache_breakpoint")
            .count()
    };
    assert_eq!(marks(&requests[0]), 1);
    assert_eq!(marks(&requests[1]), 2);
    assert_eq!(setup.log("model")[0]["tokens"]["cached"], 600);
}

#[tokio::test]
async fn a_long_conversation_is_shortened() {
    const LIMIT: usize = 9_000;
    let read = |name: &str| Step::Call("read", json!({ "path": name }));
    let write = json!({ "path": "made", "content": "x" });
    let mut script = vec![Step::Call("write_file", write), read("made")];
    script.extend((0..6).map(|number| read(&format!("part{number}"))));
    script.push(Step::Say("All parts are read."));
    let mut longest = Vec::new();
    for context in [usize::MAX, LIMIT / 2] {
        let mut setup = setup(Mode::Full, None, script.clone()).await;
        setup.context = context;
        for number in 0..6 {
            let text = format!("{number} ").repeat(4_000);
            std::fs::write(setup.home.join(format!("work/part{number}")), text).unwrap();
        }
        let outcome = setup.run().await;
        let requests = setup.requests.lock().unwrap();
        let sizes = requests.iter().map(|r| r["messages"].to_string().len() / 4);
        longest.push(sizes.max().unwrap());
        if context == usize::MAX {
            continue;
        }
        // The task goes on to its end, and nothing is lost that the code knows.
        assert_eq!(outcome, Outcome::Done("All parts are read.".into()));
        let shortened = setup.log("shortened");
        assert!(shortened.len() >= 2);
        // The full text stays on disk.
        assert!(shortened[0]["outcome"].to_string().contains("0 0 0 0"));
        let last = requests.last().unwrap()["messages"].as_array().unwrap();
        assert_eq!(last[1]["content"], "the task");
        let summary = last[2]["content"].as_str().unwrap();
        assert!(summary.contains("The summary by the model."));
        assert!(summary.contains("made: worked"), "{summary}");
    }
    // Without this, the same task needs more than the model can read.
    assert!(longest[0] > LIMIT && longest[1] < LIMIT, "{longest:?}");
}

#[cfg(unix)]
#[tokio::test]
async fn after_a_timeout_it_looks_before_it_repeats() {
    let slow = || {
        let command = "echo x >> count; sleep 20";
        Step::Call("run_command", json!({ "command": command, "seconds": 1 }))
    };
    let look = || Step::Call("read", json!({ "path": "count" }));
    let count = |setup: &support::Setup| {
        let text = std::fs::read_to_string(setup.home.join("work/count")).unwrap();
        text.lines().count()
    };
    let blind = setup(
        Mode::Full,
        Some(true),
        vec![slow(), slow(), Step::Say("ok")],
    )
    .await;
    blind.run().await;
    assert_eq!(count(&blind), 1);
    let told = blind.requests.lock().unwrap()[2].to_string();
    assert!(told.contains("may have happened already"), "{told}");
    // After a look, it is the model's choice.
    let script = vec![slow(), slow(), look(), slow(), Step::Say("ok")];
    let looks = setup(Mode::Full, Some(true), script).await;
    looks.run().await;
    assert_eq!(count(&looks), 2);
}

#[tokio::test]
async fn the_checker_catches_a_false_done() {
    let write = json!({ "path": "made", "content": "password=hunter2" });
    let script = vec![
        Step::Say("I wrote the file."),
        Step::Call("write_file", write),
        Step::Call("read", json!({ "path": "made" })),
        Step::Say("Now it is there."),
    ];
    let mut setup = setup(Mode::Full, None, script).await;
    let gap = "No result shows that the file was written.";
    let checks = vec![Step::Say(gap), Step::Say("CONFIRMED")];
    let checks = setup.add_checker(true, checks).await;
    assert_eq!(setup.run().await, Outcome::Done("Now it is there.".into()));

    let checks = checks.lock().unwrap();
    assert_eq!(checks.len(), 2);
    let [first, second] = [&checks[0], &checks[1]].map(Value::to_string);
    assert!(first.contains("the task") && first.contains("I wrote the file."));
    assert!(first.contains("- none"), "{first}");
    assert!(second.contains("made: worked"), "{second}");
    // It has no tools, and does not get what looks like a secret.
    assert!(checks.iter().all(|check| check.get("tools").is_none()));
    assert!(second.contains("password=[hidden]") && !second.contains("hunter2"));
    let requests = setup.requests.lock().unwrap();
    assert!(requests[1].to_string().contains(gap));
    // What it used counts too.
    assert_eq!(setup.log("checker").len(), 2);
    assert_eq!(setup.log("task")[0]["tokens"]["output"], 60);
    assert_eq!(setup.log("checked")[1]["outcome"], "confirmed");
}

#[tokio::test]
async fn the_checker_corrects_at_most_twice() {
    // Only the exact word confirms.
    let answer = "CONFIRMED is not possible, the file is missing.";
    let mut setup = setup(Mode::Full, None, vec![Step::Say("Done.")]).await;
    let checks = setup.add_checker(true, vec![Step::Say(answer)]).await;
    assert_eq!(setup.run().await, Outcome::Unchecked("Done.".into()));
    assert_eq!(setup.requests.lock().unwrap().len(), 3);
    assert_eq!(checks.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn without_a_verdict_the_task_is_unchecked() {
    let mut setup = setup(Mode::Full, None, vec![Step::Say("Done.")]).await;
    setup.add_checker(true, vec![Step::Error(400)]).await;
    assert_eq!(setup.run().await, Outcome::Unchecked("Done.".into()));
    assert_eq!(setup.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_checker_without_prices_reaches_the_limit() {
    let mut setup = setup(Mode::Full, None, vec![Step::Say("Done.")]).await;
    setup.add_checker(false, vec![Step::Say("A gap.")]).await;
    assert!(matches!(setup.run().await, Outcome::GaveUp(_)));
    assert_eq!(*setup.user.limits.lock().unwrap(), 1);
}

#[tokio::test]
async fn it_waits_as_long_as_the_provider_says() {
    let busy = || Step::Busy(0);
    let script = vec![busy(), busy(), busy(), Step::Say("ok")];
    let short = setup(Mode::Auto, None, script).await;
    assert_eq!(short.run().await, Outcome::Answered("ok".into()));
    // But not for hours.
    let long = setup(Mode::Auto, None, vec![Step::Busy(3600)]).await;
    assert!(long.try_run(&CancellationToken::new()).await.is_err());
    assert_eq!(long.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn tools_for_pages_come_after_the_first_page() {
    let open = Step::Call("open_page", json!({ "address": "https://example.com" }));
    let setup = setup(Mode::Full, None, vec![open, Step::Say("ok")]).await;
    setup.run().await;
    let requests = setup.requests.lock().unwrap();
    let has = |request: &Value, tool: &str| {
        let tools = request["tools"].as_array().unwrap();
        tools.iter().any(|one| one["function"]["name"] == tool)
    };
    let [first, second] = [&requests[0], &requests[1]];
    for tool in ["run_command", "open_page", "list_windows", "look_at_screen"] {
        assert!(has(first, tool) && has(second, tool), "{tool}");
    }
    assert!(!has(first, "click_in_page") && has(second, "click_in_page"));
    assert!(!has(first, "use_control") && !has(second, "use_control"));
}

#[tokio::test]
async fn old_results_are_cut_when_a_request_is_too_long() {
    let read = |name: &str| Step::Call("read", json!({ "path": name }));
    let files = |setup: &support::Setup| {
        for name in ["first", "second"] {
            let text = format!("{name} ").repeat(1_000);
            std::fs::write(setup.home.join("work").join(name), text).unwrap();
        }
    };
    let script = vec![
        read("first"),
        read("second"),
        Step::Error(413),
        Step::Say("ok"),
    ];
    let works = setup(Mode::Auto, None, script).await;
    files(&works);
    assert_eq!(works.run().await, Outcome::Answered("ok".into()));
    {
        let requests = works.requests.lock().unwrap();
        let count = |request: &Value, word: &str| request.to_string().matches(word).count();
        assert!(count(&requests[2], "first ") >= 1_000);
        assert!(count(&requests[3], "first ") < 100);
        // The newest one is what the model works with.
        assert!(count(&requests[3], "second ") >= 1_000);
        assert!(count(&requests[3], "the rest was left out") == 1);
    }
    // The newest one is cut only if nothing else helps, and then it ends.
    let fails = setup(Mode::Auto, None, vec![read("first"), Step::Error(413)]).await;
    files(&fails);
    assert!(fails.try_run(&CancellationToken::new()).await.is_err());
    assert_eq!(fails.requests.lock().unwrap().len(), 3);
}
