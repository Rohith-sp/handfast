//! The tools that the model can call.

use crate::{
    browser::{Browse, Browser},
    desktop::{Area, Do, MouseButton, Output, Session, WindowChange},
    files, shell,
};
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

#[derive(Clone, Debug, Deserialize)]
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
    ListWindows {},
    LookAtScreen {
        #[serde(default)]
        screen: usize,
    },
    LookAtWindow {
        window: u32,
    },
    UseControl {
        control: u32,
        action: String,
        #[serde(default)]
        risks: BTreeSet<Risk>,
    },
    Click {
        x: u32,
        y: u32,
        what: String,
        #[serde(default)]
        button: MouseButton,
        #[serde(default)]
        double: bool,
        #[serde(default)]
        risks: BTreeSet<Risk>,
    },
    Scroll {
        window: u32,
        #[serde(default)]
        right: i32,
        #[serde(default)]
        down: i32,
    },
    TypeText {
        window: u32,
        text: String,
        #[serde(default)]
        risks: BTreeSet<Risk>,
    },
    PressKeys {
        window: u32,
        keys: Vec<String>,
        #[serde(default)]
        risks: BTreeSet<Risk>,
    },
    ChangeWindow {
        window: u32,
        change: WindowChange,
        area: Option<Area>,
    },
    OpenPage {
        address: String,
        #[serde(default)]
        new_tab: bool,
        #[serde(default)]
        risks: BTreeSet<Risk>,
    },
    ReadPage {
        tab: Option<u32>,
        from_line: Option<usize>,
        #[serde(default)]
        scroll_to_end: bool,
    },
    GoBack {
        tab: Option<u32>,
    },
    ClickInPage {
        element: u32,
        #[serde(default)]
        risks: BTreeSet<Risk>,
    },
    TypeInPage {
        element: u32,
        text: String,
        #[serde(default)]
        risks: BTreeSet<Risk>,
    },
    ChooseInPage {
        element: u32,
        option: String,
        #[serde(default)]
        risks: BTreeSet<Risk>,
    },
    PressEnterInPage {
        element: u32,
        #[serde(default)]
        risks: BTreeSet<Risk>,
    },
    GiveUp {
        reason: String,
    },
}

/// Describes the tools to the model. Without `images`, it gets none that needs
/// them.
/// Which tools the model gets. Most tasks need no page and no window, and every
/// request holds all descriptions. So the others only come after the first use
/// of a tool that such work begins with.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Offered {
    pub pages: bool,
    pub windows: bool,
}

impl Offered {
    /// Adds what belongs to this call.
    pub fn after(mut self, call: &Call) -> Self {
        self.pages |= call.browse().is_some();
        self.windows |= call.desktop().is_some();
        self
    }

    fn has(self, tool: &str) -> bool {
        match tool {
            "read_page"
            | "go_back"
            | "click_in_page"
            | "type_in_page"
            | "choose_in_page"
            | "press_enter_in_page" => self.pages,
            "look_at_window" | "use_control" | "type_text" | "press_keys" | "scroll"
            | "change_window" | "click" => self.windows,
            _ => true,
        }
    }
}

pub fn describe(images: bool, offered: Offered) -> Vec<Tool> {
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
    let risks = || {
        json!({
            "type": "array",
            "description": "What this could do, if anything of this applies.",
            "items": { "type": "string", "enum": [
                "payment", "message", "deletion", "credentials", "security",
                "install", "root", "downloaded_script",
            ] },
        })
    };
    let window = || number("The window's number from `list_windows`.");
    let tab = || number("The tab's number. The current one if left out.");
    let element = || number("The number in the last text of the page.");
    let shell = if cfg!(windows) { "PowerShell" } else { "sh" };
    let apps = if cfg!(target_os = "linux") {
        "Nothing keeps running after it ends, except an app started with `setsid -f`."
    } else {
        "Nothing keeps running after it ends."
    };
    let mut tools = vec![
        tool(
            "run_command",
            &format!(
                "Runs a command with {shell} and returns its output. Simple commands need \
                 fewer approvals: no variables, substitutions, \
                 patterns like `*`, or `cd`. Use `directory` instead. \
                 {apps}"
            ),
            json!({
                "command": { "type": "string" },
                "directory": path(),
                "seconds": number("Time limit, 120 if left out."),
                "risks": risks(),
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
        tool(
            "open_page",
            "Opens a web page in handfast's own browser and returns its text, with a number for \
             each link, button and field. It is not the user's own browser, and has \
             its own logins. Links inside the same website are shown \
             without its name. After this, you get tools to click, type and choose in pages.",
            json!({
                "address": text("Starts with https:// or http://."),
                "new_tab": { "type": "boolean" },
                "risks": risks(),
            }),
            &["address"],
        ),
        tool(
            "read_page",
            "Reads the page again. The other page tools return it as well.",
            json!({
                "tab": tab(),
                "from_line": number("First line to read, from 1."),
                "scroll_to_end": {
                    "type": "boolean",
                    "description": "Scrolls down first, for pages that then load more.",
                },
            }),
            &[],
        ),
        tool(
            "go_back",
            "Goes back to the page before.",
            json!({ "tab": tab() }),
            &[],
        ),
        tool(
            "click_in_page",
            "Clicks a link, button or box in a page.",
            json!({ "element": element(), "risks": risks() }),
            &["element"],
        ),
        tool(
            "type_in_page",
            "Replaces the text in a field of a page. It does not work for passwords. Dates are \
             written like 2026-01-31.",
            json!({ "element": element(), "text": { "type": "string" }, "risks": risks() }),
            &["element", "text"],
        ),
        tool(
            "choose_in_page",
            "Chooses an option in a list of a page.",
            json!({
                "element": element(),
                "option": text("Exactly as the page shows it."),
                "risks": risks(),
            }),
            &["element", "option"],
        ),
        tool(
            "press_enter_in_page",
            "Presses Enter in a field of a page, which mostly sends the form.",
            json!({ "element": element(), "risks": risks() }),
            &["element"],
        ),
        tool(
            "list_windows",
            "Lists the open windows with their numbers. After this, you get tools to read \
             windows, use their controls, press keys, type and scroll.",
            json!({}),
            &[],
        ),
        tool(
            "look_at_window",
            "Reads the text and controls in a window, with a number for each control and \
             what it can do. Some apps show little or nothing here.",
            json!({ "window": window() }),
            &["window"],
        ),
        tool(
            "use_control",
            "Uses a control without the pointer. Prefer this to keys and clicks.",
            json!({
                "control": number("The control's number from `look_at_window`."),
                "action": text("One of the actions listed for this control."),
                "risks": risks(),
            }),
            &["control", "action"],
        ),
        tool(
            "type_text",
            "Types one line of text where the focus is in a window. Set the focus and use \
             `look_at_window` first. It does not work in terminals and password boxes.",
            json!({ "window": window(), "text": { "type": "string" }, "risks": risks() }),
            &["window", "text"],
        ),
        tool(
            "press_keys",
            "Presses one key in a window, or a shortcut.",
            json!({
                "window": window(),
                "keys": {
                    "type": "array",
                    "description": "Any of ctrl, shift, alt and meta, and then one key: \
                                    a letter, digit or sign, f1 to f12, enter, escape, tab, \
                                    space, backspace, delete, insert, home, end, pageup, \
                                    pagedown, up, down, left or right. On macOS, meta is Command.",
                    "items": { "type": "string" },
                },
                "risks": risks(),
            }),
            &["window", "keys"],
        ),
        tool(
            "scroll",
            "Scrolls in the middle of a window.",
            json!({
                "window": window(),
                "down": number("Wheel steps. Negative goes up."),
                "right": number("Wheel steps. Negative goes left."),
            }),
            &["window"],
        ),
        tool(
            "change_window",
            "Changes a window as a whole.",
            json!({
                "window": window(),
                "change": { "type": "string", "enum": [
                    "focus", "minimize", "maximize", "restore", "move", "close",
                ] },
                "area": {
                    "type": "object",
                    "description": "The new place and size, only for `move`.",
                    "properties": {
                        "x": { "type": "integer" },
                        "y": { "type": "integer" },
                        "width": { "type": "integer" },
                        "height": { "type": "integer" },
                    },
                    "required": ["x", "y", "width", "height"],
                },
            }),
            &["window", "change"],
        ),
    ];
    if images {
        tools.extend([
            tool(
                "look_at_screen",
                "Takes an image of a screen. Use it when `look_at_window` does not show enough.",
                json!({ "screen": number("From 0, which is used if left out.") }),
                &[],
            ),
            tool(
                "click",
                "Clicks at a place in the last image of the screen. The user has to approve \
                 every click, so use it only if nothing else works.",
                json!({
                    "x": number("Pixels from the left of the image."),
                    "y": number("Pixels from the top of the image."),
                    "what": text("What is at this place. The user sees this."),
                    "button": { "type": "string", "enum": ["left", "right", "middle"] },
                    "double": { "type": "boolean" },
                    "risks": risks(),
                }),
                &["x", "y", "what"],
            ),
        ]);
    }
    tools.retain(|tool| offered.has(tool.name.as_str()));
    tools
}

impl Call {
    pub fn parse(call: &ToolCall) -> Result<Self, String> {
        serde_json::from_value(json!({
            "name": call.fn_name,
            "arguments": call.fn_arguments,
        }))
        .map_err(|error| format!("This call is not valid: {error}"))
    }

    /// The part for the desktop, if it is a call for that.
    fn desktop(&self) -> Option<Do> {
        Some(match self.clone() {
            Self::ListWindows {} => Do::ListWindows,
            Self::LookAtScreen { screen } => Do::LookAtScreen { screen },
            Self::LookAtWindow { window } => Do::LookAtWindow { window },
            Self::UseControl {
                control, action, ..
            } => Do::UseControl { control, action },
            Self::Click {
                x,
                y,
                button,
                double,
                ..
            } => Do::Click {
                x,
                y,
                button,
                double,
            },
            Self::Scroll {
                window,
                right,
                down,
            } => Do::Scroll {
                window,
                right,
                down,
            },
            Self::TypeText { window, text, .. } => Do::TypeText { window, text },
            Self::PressKeys { window, keys, .. } => Do::PressKeys { window, keys },
            Self::ChangeWindow {
                window,
                change,
                area,
            } => Do::ChangeWindow {
                window,
                change,
                area,
            },
            _ => return None,
        })
    }

    /// The part for the browser, if it is a call for that.
    fn browse(&self) -> Option<Browse> {
        Some(match self.clone() {
            Self::OpenPage {
                address, new_tab, ..
            } => Browse::Open { address, new_tab },
            Self::ReadPage {
                tab,
                from_line,
                scroll_to_end,
            } => Browse::Read {
                tab,
                from_line: from_line.unwrap_or(1),
                scroll: scroll_to_end,
            },
            Self::GoBack { tab } => Browse::Back { tab },
            Self::ClickInPage { element, .. } => Browse::Click { element },
            Self::TypeInPage { element, text, .. } => Browse::Type { element, text },
            Self::ChooseInPage {
                element, option, ..
            } => Browse::Choose { element, option },
            Self::PressEnterInPage { element, .. } => Browse::Enter { element },
            _ => return None,
        })
    }

    /// Whether this sends something to a window or a page.
    pub fn is_input(&self) -> bool {
        matches!(
            self,
            Self::UseControl { .. }
                | Self::Click { .. }
                | Self::Scroll { .. }
                | Self::TypeText { .. }
                | Self::PressKeys { .. }
                | Self::ChangeWindow { .. }
                | Self::OpenPage { .. }
                | Self::GoBack { .. }
                | Self::ClickInPage { .. }
                | Self::TypeInPage { .. }
                | Self::ChooseInPage { .. }
                | Self::PressEnterInPage { .. }
        )
    }

    pub fn needs_images(&self) -> bool {
        matches!(self, Self::LookAtScreen { .. } | Self::Click { .. })
    }

    /// What to ask the policy for.
    pub fn action(
        &self,
        home: &Path,
        directory: &Path,
        session: &Session,
        browser: &Browser,
    ) -> Result<Action, String> {
        if let Some(call) = self.browse() {
            return browser.action(&call);
        }
        if let Some(call) = self.desktop() {
            return session.action(&call);
        }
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
            _ => return Err("nothing to do".into()),
        })
    }

    /// The risks that the model sees.
    pub fn risks(&self) -> BTreeSet<Risk> {
        match self {
            Self::RunCommand { risks, .. }
            | Self::UseControl { risks, .. }
            | Self::Click { risks, .. }
            | Self::TypeText { risks, .. }
            | Self::PressKeys { risks, .. }
            | Self::OpenPage { risks, .. }
            | Self::ClickInPage { risks, .. }
            | Self::TypeInPage { risks, .. }
            | Self::ChooseInPage { risks, .. }
            | Self::PressEnterInPage { risks, .. } => risks.clone(),
            _ => BTreeSet::new(),
        }
    }

    /// What would be written or typed, for the user to see before approving.
    pub fn content(&self) -> Option<String> {
        match self {
            Self::WriteFile { content, .. } => Some(content.clone()),
            Self::EditFile { old, new, .. } => Some(format!("Replace:\n{old}\nWith:\n{new}")),
            Self::TypeText { text, .. } | Self::TypeInPage { text, .. } => Some(text.clone()),
            // handfast cannot check this, but a position alone says nothing.
            Self::Click { what, .. } => Some(format!("The model says this is: {what}")),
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
    session: &Session,
    browser: &Browser,
) -> Result<Output, String> {
    if let Some(call) = call.browse() {
        return browser.run(permit, &call, secret_variables).await;
    }
    if let Some(call) = call.desktop() {
        return session.run(permit, &call).await;
    }
    let nothing = |()| String::new();
    let text = match (permit.redeem(), call) {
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
    };
    text.map(Into::into)
}

/// Keeps slow drives from holding up everything else.
async fn blocking(
    work: impl FnOnce() -> Result<String, String> + Send + 'static,
) -> Result<String, String> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(error.to_string()))
}
