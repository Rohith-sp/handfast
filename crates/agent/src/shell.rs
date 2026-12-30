//! Runs a command, and ends everything it started.

use process_wrap::tokio::{ChildWrapper, CommandWrap};
use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
    path::Path,
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt};

/// Kept from the beginning and from the end of each output.
const KEPT: usize = 8_000;
/// How long to wait for output after the command has ended, because something
/// that it started can keep the output open.
const LAST_OUTPUT: Duration = Duration::from_millis(300);

/// Begins the last line of a command that took too long.
pub const TIMED_OUT: &str = "[stopped after ";

/// Environment variables with these words are not passed on.
const SECRET_WORDS: &[&str] = &["KEY", "TOKEN", "SECRET", "PASSW", "CREDENTIAL"];

/// Ends the command and everything it started when it goes out of scope, so
/// dropping the work is enough to stop it.
pub struct Group(pub Box<dyn ChildWrapper>);

impl Drop for Group {
    fn drop(&mut self) {
        // This fails if everything has ended already.
        let _ = self.0.start_kill();
    }
}

/// The beginning and the end of a long output.
#[derive(Default)]
struct Kept {
    start: Vec<u8>,
    end: VecDeque<u8>,
    dropped: usize,
}

impl Kept {
    fn add(&mut self, bytes: &[u8]) {
        let (start, rest) = bytes.split_at(bytes.len().min(KEPT - self.start.len()));
        self.start.extend(start);
        self.end.extend(rest);
        let extra = self.end.len().saturating_sub(KEPT);
        self.end.drain(..extra);
        self.dropped += extra;
    }

    async fn read(&mut self, mut from: impl AsyncRead + Unpin) {
        let mut buffer = [0; 8192];
        while let Ok(count @ 1..) = from.read(&mut buffer).await {
            self.add(&buffer[..count]);
        }
    }

    fn text(mut self) -> String {
        if self.dropped > 0 {
            let note = format!("\n[... {} bytes left out ...]\n", self.dropped);
            self.start.extend(note.bytes());
        }
        self.start.extend(self.end);
        String::from_utf8_lossy(&self.start).trim_end().to_owned()
    }
}

/// Keeps keys and the variables in `hidden` from a new process.
pub fn without_secrets(process: &mut tokio::process::Command, hidden: &[OsString]) {
    for (name, _) in std::env::vars_os() {
        if is_secret(&name) || hidden.contains(&name) {
            process.env_remove(name);
        }
    }
}

/// The output, or the output with the reason why it failed.
///
/// `hidden` names environment variables that the command must not get.
pub async fn run(
    command: &str,
    directory: &Path,
    limit: Duration,
    hidden: &[OsString],
) -> Result<String, String> {
    let (shell, option) = if cfg!(windows) {
        ("powershell", "-Command")
    } else {
        ("sh", "-c")
    };
    let mut wrapped = CommandWrap::with_new(shell, |process| {
        process
            .args([option, command])
            .current_dir(directory)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        without_secrets(process, hidden);
    });
    // Without the terminal, a command cannot fake or answer questions there.
    #[cfg(unix)]
    wrapped.wrap(process_wrap::tokio::ProcessSession);
    #[cfg(windows)]
    wrapped.wrap(process_wrap::tokio::JobObject);
    let child = wrapped
        .spawn()
        .map_err(|error| format!("could not start it: {error}"))?;
    let mut group = Group(child);

    let (mut output, mut errors) = (Kept::default(), Kept::default());
    let status = {
        let (out, err) = (group.0.stdout().take(), group.0.stderr().take());
        let reading = async {
            tokio::join!(
                async {
                    if let Some(out) = out {
                        output.read(out).await;
                    }
                },
                async {
                    if let Some(err) = err {
                        errors.read(err).await;
                    }
                }
            );
        };
        tokio::pin!(reading);
        let mut all_read = false;
        let ending = async {
            loop {
                tokio::select! {
                    status = group.0.wait() => break status,
                    () = &mut reading, if !all_read => all_read = true,
                }
            }
        };
        let status = tokio::time::timeout(limit, ending).await;
        if !all_read && status.is_ok() {
            let _ = tokio::time::timeout(LAST_OUTPUT, reading).await;
        }
        status
    };
    drop(group);

    let mut text = output.text();
    let errors = errors.text();
    if !errors.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&errors);
    }
    let failure = match status {
        Ok(Ok(status)) if status.success() => return Ok(text),
        Ok(Ok(status)) => status.to_string(),
        Ok(Err(error)) => error.to_string(),
        Err(_) => {
            let end = format!("{TIMED_OUT}{} seconds]", limit.as_secs());
            return Err(format!("{text}\n{end}").trim_start().to_owned());
        }
    };
    Err(format!("{text}\n[{failure}]").trim_start().to_owned())
}

fn is_secret(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_uppercase();
    SECRET_WORDS.iter().any(|word| name.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_output_keeps_both_ends() {
        let mut kept = Kept::default();
        for _ in 0..3 {
            kept.add(&[b'a'; KEPT]);
        }
        kept.add(b"end");
        let text = kept.text();
        assert!(text.starts_with("aaa") && text.ends_with("aend"));
        assert!(text.contains(&format!("[... {} bytes left out ...]", KEPT + 3)));
    }

    #[test]
    fn secret_variables_are_recognized() {
        for name in ["OPENAI_API_KEY", "gh_token", "DB_PASSWORD"] {
            assert!(is_secret(OsStr::new(name)));
        }
        assert!(!is_secret(OsStr::new("PATH")));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn commands_report_their_end() {
        let folder = std::env::temp_dir();
        let long = Duration::from_secs(30);
        assert_eq!(run("echo a", &folder, long, &[]).await, Ok("a".into()));
        let failed = run("echo a; exit 3", &folder, long, &[]).await.unwrap_err();
        assert!(failed.starts_with("a") && failed.contains('3'), "{failed}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn commands_report_their_end() {
        let folder = std::env::temp_dir();
        let long = Duration::from_secs(10);
        let run = async |command: &str, limit| super::run(command, &folder, limit, &[]).await;
        assert_eq!(run("echo a; echo b >&2", long).await, Ok("a\nb".into()));
        let failed = run("echo a; exit 3", long).await.unwrap_err();
        assert!(
            failed.starts_with("a\n[") && failed.contains('3'),
            "{failed}"
        );
        let late = run("echo a; sleep 60", Duration::from_millis(300)).await;
        assert!(late.unwrap_err().starts_with("a\n[stopped after"));
        // Something left in the background does not hold it up.
        let started = std::time::Instant::now();
        assert_eq!(run("sleep 60 & echo a", long).await, Ok("a".into()));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
