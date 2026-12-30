//! A record of every decision, one JSON object on each line, without secrets.

use crate::{Action, Error, Result};
use regex::Regex;
use serde::Serialize;
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::Path,
    sync::{Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const HIDDEN: &str = "[hidden]";

pub struct Audit {
    file: Mutex<File>,
    /// Known secrets, such as the API keys that handfast uses.
    secrets: Vec<String>,
    patterns: Vec<(Regex, &'static str)>,
}

#[derive(Serialize)]
struct Entry<'a> {
    /// Seconds since 1970.
    time: u64,
    event: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<String>,
    outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    milliseconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tokens: Option<Tokens>,
}

impl std::ops::AddAssign for Tokens {
    fn add_assign(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.cached = self.cached.saturating_add(other.cached);
        self.written = self.written.saturating_add(other.written);
        self.output = self.output.saturating_add(other.output);
    }
}

/// How much a model read and wrote, for one answer or a whole task.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Tokens {
    /// Everything that was read, with the cached parts.
    pub input: u32,
    /// The part of `input` that came from the provider's cache.
    pub cached: u32,
    /// The part of `input` that was put into the cache.
    pub written: u32,
    pub output: u32,
}

impl Audit {
    /// Adds to the file at `path`, which only the user can read.
    pub fn open(path: &Path, secrets: Vec<String>) -> Result<Self> {
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let patterns = [
            // Keys with a known beginning.
            (
                r"\b(?:sk-|gh[opsu]_|github_pat_|xox[a-z]-|AKIA|AIza|glpat-)[\w-]{8,}",
                HIDDEN,
            ),
            (r"(?i)\b(bearer|basic)\s+[\w.~+/=-]{8,}", "$1 [hidden]"),
            // The value after a telling name: `password=x`, `--token x`, `"secret": "x"`.
            (
                r#"(?i)([\w-]*(?:passw(?:or)?d|passphrase|secret|token|api[_-]?key)["']?(?:\s*[=:]\s*|\s+))("[^"]*"|'[^']*'|[^\s"',;&|]+)"#,
                "$1[hidden]",
            ),
            (r"(\w+://[^\s/:@]*:)[^\s/@]+@", "$1[hidden]@"),
            (
                r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)",
                HIDDEN,
            ),
        ];
        let patterns = patterns
            .into_iter()
            .map(|(pattern, with)| Ok((Regex::new(pattern)?, with)))
            .collect::<std::result::Result<_, regex::Error>>()
            .map_err(|error| Error::Setup(error.to_string()))?;
        Ok(Self {
            file: Mutex::new(options.open(path).map_err(Error::Audit)?),
            secrets: secrets.into_iter().filter(|one| !one.is_empty()).collect(),
            patterns,
        })
    }

    /// Records what came of an action. If this fails, do not go on.
    pub fn write(&self, event: &str, action: Option<&Action>, outcome: &str) -> Result<()> {
        self.add(event, action, outcome, None, None)
    }

    /// Like [`Audit::write`], with how long it took and what the model used.
    pub fn write_measured(
        &self,
        event: &str,
        action: Option<&Action>,
        outcome: &str,
        took: Duration,
        tokens: Option<Tokens>,
    ) -> Result<()> {
        let milliseconds = u64::try_from(took.as_millis()).unwrap_or(u64::MAX);
        self.add(event, action, outcome, Some(milliseconds), tokens)
    }

    fn add(
        &self,
        event: &str,
        action: Option<&Action>,
        outcome: &str,
        milliseconds: Option<u64>,
        tokens: Option<Tokens>,
    ) -> Result<()> {
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        let entry = Entry {
            time: time.map_or(0, |time| time.as_secs()),
            event,
            action: action.map(|action| self.redact(&action.to_string())),
            outcome: self.redact(outcome),
            milliseconds,
            tokens,
        };
        let mut line = serde_json::to_vec(&entry).map_err(|error| Error::Audit(error.into()))?;
        line.push(b'\n');
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.write_all(&line).map_err(Error::Audit)
    }

    /// Replaces what looks like a secret. This cannot recognize every one.
    pub fn redact(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for secret in &self.secrets {
            text = text.replace(secret, HIDDEN);
        }
        for (pattern, with) in &self.patterns {
            text = pattern.replace_all(&text, *with).into_owned();
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_hidden() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("log");
        let audit = Audit::open(&path, vec!["my own key".into()]).unwrap();
        for (text, secret) in [
            ("use my own key here", "my own key"),
            (
                "curl -H 'Authorization: Bearer abcdefgh1234'",
                "abcdefgh1234",
            ),
            ("export OPENAI_API_KEY=abc123", "abc123"),
            ("login --password hunter2 now", "hunter2"),
            (r#"{"client_secret": "very hidden"}"#, "very hidden"),
            ("git clone https://me:pa55@host/x", "pa55"),
            ("echo sk-proj-abcdefgh12345678", "abcdefgh12345678"),
            ("-----BEGIN RSA PRIVATE KEY-----\nMIIabc", "MIIabc"),
        ] {
            let hidden = audit.redact(text);
            assert!(!hidden.contains(secret), "{hidden}");
            assert!(hidden.contains(HIDDEN), "{hidden}");
        }
        assert_eq!(audit.redact("ls -la /home/me"), "ls -la /home/me");
    }

    #[test]
    fn entries_are_added_to_a_private_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("log");
        for outcome in ["one\nline", "two"] {
            let audit = Audit::open(&path, Vec::new()).unwrap();
            audit.write("test", None, outcome).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
        #[cfg(unix)]
        {
            let mode = std::os::unix::fs::MetadataExt::mode(&path.metadata().unwrap());
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
