//! The tools that the model can call.

use crate::{files, shell};
use genai::chat::{Tool, ToolCall};
use handfast_policy::{Action, Permit, Risk};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const COMMAND_TIME: u64 = 120;
const LONGEST_COMMAND_TIME: u64 = 1800;

#[derive(Debug, Deserialize)]
#[serde(tag = "name", content = "arguments", rename_all = "snake_case")]
pub enum Call {
    RunCommand {
        command: String,
        directory: Option<String>,
        seconds: Option<u64>,
        #[serde(default)]
        risks: BTreeSet<Risk>,
    },
    Read {
        path: String,
        from_line: Option<usize>,
    },
    WriteFile {
        path: String,
        content: String,
    },
    EditFile {
        path: String,
        old: String,
        new: String,
    },
    Move {
        from: String,
        to: String,
    },
    Trash {
        path: String,
    },
    Delete {
        path: String,
    },
    GiveUp {
        reason: String,
    },
}

/// Describes the tools to the model.
pub fn describe() -> Vec<Tool> {
    let text = |description: &str| json!({ "type": "string", "description": description });
    let number = |description: &str| json!({ "type": "integer", "description": description });
    let path = || text("Relative to the task's folder, or a full path. `~` works.");
    let tool = |name: &'static str, description: &str, properties: Value, required: &[&str]| {
        Tool::new(name)
            .with_description(description)
            .with_schema(json!({
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false,
            }))
    };
    let shell = if cfg!(windows) { "PowerShell" } else { "sh" };
    vec![
        tool(
            "run_command",
            &format!(
                "Runs a command with {shell} and returns its output. Simple commands need \
                 fewer approvals: no variables, substitutions, \
                 patterns like `*`, or `cd`. Use `directory` instead. \
                 Nothing keeps running after it ends."
            ),
            json!({
                "command": { "type": "string" },
                "directory": path(),
                "seconds": number("Time limit, 120 if left out."),
                "risks": {
                    "type": "array",
                    "description": "What this could do, if anything of this applies.",
                    "items": { "type": "string", "enum": [
                        "payment", "message", "deletion", "credentials", "security",
                        "install", "root", "downloaded_script",
                    ] },
                },
            }),
            &["command"],
        ),
        tool(
            "read",
            "Reads a text file, or lists a folder.",
            json!({ "path": path(), "from_line": number("First line to read, from 1.") }),
            &["path"],
        ),
        tool(
            "write_file",
            "Creates a text file, or replaces everything in it.",
            json!({ "path": path(), "content": { "type": "string" } }),
            &["path", "content"],
        ),
        tool(
            "edit_file",
            "Replaces a piece of a text file.",
            json!({
                "path": path(),
                "old": text("The exact text to replace. It must be in the file only once."),
                "new": { "type": "string" },
            }),
            &["path", "old", "new"],
        ),
        tool(
            "move",
            "Moves or renames a file or folder. It never replaces one.",
            json!({ "from": path(), "to": path() }),
            &["from", "to"],
        ),
        tool(
            "trash",
            "Moves a file or folder to the trash. Prefer this to `delete`.",
            json!({ "path": path() }),
            &["path"],
        ),
        tool(
            "delete",
            "Deletes a file or folder for good.",
            json!({ "path": path() }),
            &["path"],
        ),
        tool(
            "give_up",
            "Ends the task because it cannot be done.",
            json!({ "reason": text("Why, and what the user could do instead.") }),
            &["reason"],
        ),
    ]
}

impl Call {
    pub fn parse(call: &ToolCall) -> Result<Self, String> {
        serde_json::from_value(json!({
            "name": call.fn_name,
            "arguments": call.fn_arguments,
        }))
        .map_err(|error| format!("This call is not valid: {error}"))
    }

    /// What to ask the policy for.
    pub fn action(&self, home: &Path, directory: &Path) -> Result<Action, String> {
        let full = |path: &str| -> PathBuf {
            match path.strip_prefix('~') {
                Some("") => home.to_owned(),
                Some(rest) if rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
                _ => directory.join(path),
            }
        };
        Ok(match self {
            Self::RunCommand {
                command,
                directory: chosen,
                ..
            } => Action::Shell {
                command: command.clone(),
                directory: chosen.as_deref().map_or_else(|| directory.to_owned(), full),
            },
            Self::Read { path, .. } => Action::ReadFile(full(path)),
            Self::WriteFile { path, .. } => {
                let path = full(path);
                if path.symlink_metadata().is_ok() {
                    Action::ReplaceFile(path)
                } else {
                    Action::WriteFile(path)
                }
            }
            Self::EditFile { path, .. } => Action::ReplaceFile(full(path)),
            Self::Move { from, to } => Action::MoveFile {
                from: full(from),
                to: full(to),
            },
            Self::Trash { path } => Action::TrashFile(full(path)),
            Self::Delete { path } => Action::DeleteFile(full(path)),
            Self::GiveUp { .. } => return Err("nothing to do".into()),
        })
    }

    /// The risks that the model sees.
    pub fn risks(&self) -> BTreeSet<Risk> {
        match self {
            Self::RunCommand { risks, .. } => risks.clone(),
            _ => BTreeSet::new(),
        }
    }

    /// What would be written, for the user to see before approving.
    pub fn content(&self) -> Option<String> {
        match self {
            Self::WriteFile { content, .. } => Some(content.clone()),
            Self::EditFile { old, new, .. } => Some(format!("Replace:\n{old}\nWith:\n{new}")),
            _ => None,
        }
    }
}

/// Does what the permit allows. Paths come from the permit, not from the call.
/// The error is for the model.
pub async fn run(
    permit: Permit,
    call: &Call,
    secret_variables: &[OsString],
) -> Result<String, String> {
    let nothing = |()| String::new();
    match (permit.redeem(), call) {
        (Action::Shell { command, directory }, Call::RunCommand { seconds, .. }) => {
            let seconds = seconds.unwrap_or(COMMAND_TIME).min(LONGEST_COMMAND_TIME);
            let limit = Duration::from_secs(seconds);
            shell::run(&command, &directory, limit, secret_variables).await
        }
        (Action::ReadFile(path), Call::Read { from_line, .. }) => {
            let line = from_line.unwrap_or(1);
            blocking(move || files::read(&path, line)).await
        }
        (Action::WriteFile(path), Call::WriteFile { content, .. }) => {
            let content = content.clone();
            blocking(move || files::create(&path, &content).map(nothing)).await
        }
        (Action::ReplaceFile(path), Call::WriteFile { content, .. }) => {
            let content = content.clone();
            blocking(move || files::replace(&path, &content).map(nothing)).await
        }
        (Action::ReplaceFile(path), Call::EditFile { old, new, .. }) => {
            let (old, new) = (old.clone(), new.clone());
            blocking(move || files::edit(&path, &old, &new).map(nothing)).await
        }
        (Action::MoveFile { from, to }, Call::Move { .. }) => {
            blocking(move || files::rename(&from, &to).map(nothing)).await
        }
        (Action::TrashFile(path), Call::Trash { .. }) => {
            blocking(move || files::trash(&path).map(nothing)).await
        }
        (Action::DeleteFile(path), Call::Delete { .. }) => {
            // Dropped together with this work, which then stops.
            let stop = CancellationToken::new();
            let _guard = stop.clone().drop_guard();
            blocking(move || files::delete(&path, &stop).map(nothing)).await
        }
        _ => Err("the approval was for something else".into()),
    }
}

/// Keeps slow drives from holding up everything else.
async fn blocking(
    work: impl FnOnce() -> Result<String, String> + Send + 'static,
) -> Result<String, String> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(error.to_string()))
}
