//! Runs the real program against a scripted model.

#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

/// A folder with `work` in it. Commands that start in the home folder itself
/// always ask, because there are keys below it.
fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join("work")).unwrap();
    home
}

/// Answers with one tool call, and then with text.
fn serve(name: &'static str, arguments: Value) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for (number, stream) in listener.incoming().enumerate() {
            let mut stream = stream.unwrap();
            let mut data = Vec::new();
            loop {
                let mut buffer = [0; 4096];
                let count = stream.read(&mut buffer).unwrap();
                data.extend(&buffer[..count]);
                let text = String::from_utf8_lossy(&data);
                let body = text.split_once("\r\n\r\n").map_or("", |(_, body)| body);
                if count == 0 || serde_json::from_str::<Value>(body).is_ok() {
                    break;
                }
            }
            let message = if number == 0 {
                json!({ "role": "assistant", "content": null, "tool_calls": [{
                    "id": "1", "type": "function",
                    "function": { "name": name, "arguments": arguments.to_string() },
                }] })
            } else {
                json!({ "role": "assistant", "content": "The end.\u{1b}[2J" })
            };
            let body = json!({
                "choices": [{ "index": 0, "message": message, "finish_reason": "stop" }],
            })
            .to_string();
            let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close";
            let length = body.len();
            write!(stream, "{head}\r\ncontent-length: {length}\r\n\r\n{body}").unwrap();
        }
    });
    url
}

fn start(home: &Path, url: &str, mode: &str) -> Child {
    Command::new(env!("CARGO_BIN_EXE_handfast"))
        .args(["run", "the task", "--provider", "openai", "--model", "x"])
        .args([
            "--mode",
            mode,
            "--url",
            url,
            "--key-variable",
            "MY_OWN_NAME",
        ])
        .env("MY_OWN_NAME", "very-private")
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_CACHE_HOME")
        .current_dir(home.join("work"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn finish(child: Child) -> (Output, String) {
    let output = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    println!("{text}{}", String::from_utf8_lossy(&output.stderr));
    (output, text)
}

#[test]
fn a_command_does_not_get_the_key() {
    let home = home();
    let url = serve(
        "run_command",
        json!({ "command": "printenv MY_OWN_NAME || printenv HOME" }),
    );
    let (output, text) = finish(start(home.path(), &url, "full"));
    assert!(output.status.success());
    assert!(
        text.contains(&format!("| {}\n", home.path().display())) && !text.contains("very-private")
    );
    // The model cannot send control characters to the terminal.
    assert!(text.contains("The end.\\u{1b}[2J") && !text.contains('\u{1b}'));
}

#[test]
fn piped_input_cannot_approve() {
    let home = home();
    std::fs::write(home.path().join("work/a"), "x").unwrap();
    let url = serve("delete", json!({ "path": "a" }));
    let mut child = start(home.path(), &url, "full");
    child.stdin.take().unwrap().write_all(b"y\ny\n").unwrap();
    let (_, text) = finish(child);
    assert!(text.contains("no terminal to ask in"));
    assert!(text.contains("Nothing was changed"));
    assert!(home.path().join("work/a").exists());
}

#[test]
fn a_signal_stops_the_task_and_its_commands() {
    let home = home();
    // `make` runs a script, so that one command starts others.
    std::fs::write(home.path().join("work/late.sh"), "sleep 2; echo x > late").unwrap();
    std::fs::write(
        home.path().join("work/Makefile"),
        "all:\n\techo x > started; sh late.sh\n",
    )
    .unwrap();
    let url = serve("run_command", json!({ "command": "make" }));
    let child = start(home.path(), &url, "full");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !home.path().join("work/started").exists() {
        assert!(Instant::now() < deadline, "it did not begin");
        std::thread::sleep(Duration::from_millis(20));
    }
    let stopped = Instant::now();
    let kill = Command::new("kill").arg(child.id().to_string()).status();
    assert!(kill.unwrap().success());
    let (output, text) = finish(child);
    assert!(stopped.elapsed() < Duration::from_millis(500));
    assert_eq!(output.status.code(), Some(130));
    assert!(text.contains("Stopped."));
    std::thread::sleep(Duration::from_millis(2300));
    assert!(!home.path().join("work/late").exists());
}

#[test]
fn only_the_users_own_settings_count() {
    let home = home();
    let settings = |mode: &str| {
        let url = serve("run_command", json!({ "command": "echo x > made" }));
        format!(
            "[model]\nprovider = \"openai\"\nname = \"x\"\nurl = \"{url}\"\n[modes]\nshell = \"{mode}\"\n"
        )
    };
    // A project tries to supply settings, in every place that seems likely.
    let project = home.path().join("work");
    for place in [
        "settings.toml",
        "handfast/settings.toml",
        ".config/handfast/settings.toml",
    ] {
        let file = project.join(place);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, settings("full")).unwrap();
    }
    let run = || {
        let child = Command::new(env!("CARGO_BIN_EXE_handfast"))
            .args(["run", "the task"])
            .env("HOME", home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_CACHE_HOME")
            .current_dir(&project)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        finish(child.unwrap())
    };
    let (output, _) = run();
    let error = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(!output.status.success() && error.contains("no provider is set"));

    let folder = if cfg!(target_os = "macos") {
        "Library/Preferences/handfast"
    } else {
        ".config/handfast"
    };
    let folder = home.path().join(folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("settings.toml"), settings("watch")).unwrap();
    let (_, text) = run();
    assert!(text.contains("Nothing was changed."));
    assert!(!project.join("made").exists());
    // The same command runs once the user allows it.
    std::fs::write(folder.join("settings.toml"), settings("full")).unwrap();
    run();
    assert!(project.join("made").exists());
}

#[test]
fn the_agent_cannot_read_the_settings_through_a_link() {
    let home = home();
    let folder = if cfg!(target_os = "macos") {
        "Library/Preferences/handfast"
    } else {
        ".config/handfast"
    };
    let folder = home.path().join(folder);
    std::fs::create_dir_all(&folder).unwrap();
    // Some people keep their settings in a folder of their own.
    let real = home.path().join("work/my-settings.toml");
    std::fs::write(&real, "[limits]\nsteps = 9\n").unwrap();
    std::os::unix::fs::symlink(&real, folder.join("settings.toml")).unwrap();
    std::fs::write(home.path().join("work/other.toml"), "steps = 8\n").unwrap();
    for (file, visible) in [("other.toml", true), ("my-settings.toml", false)] {
        let url = serve("run_command", json!({ "command": format!("cat {file}") }));
        let (_, text) = finish(start(home.path(), &url, "full"));
        assert_eq!(text.contains("steps = "), visible, "{file}");
    }
}

#[test]
fn it_ends_properly_when_nobody_reads_its_output() {
    let home = home();
    let command = json!({ "command": "echo x > started; sleep 20" });
    let url = serve("run_command", command);
    let mut child = start(home.path(), &url, "full");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !home.path().join("work/started").exists() {
        assert!(Instant::now() < deadline, "it did not begin");
        std::thread::sleep(Duration::from_millis(20));
    }
    // As when the terminal window is closed.
    drop((child.stdout.take(), child.stderr.take()));
    let hang_up = Command::new("kill")
        .args(["-HUP", &child.id().to_string()])
        .status();
    assert!(hang_up.unwrap().success());
    assert_eq!(child.wait().unwrap().code(), Some(130));
}
