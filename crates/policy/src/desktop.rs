//! What the agent may do with windows, the pointer and the keyboard.

use crate::{Action, Assessment, Change, Level, Risk, Target};

/// Apps that keep passwords, and system windows that ask for permission or a
/// password. Off limits, also for reading.
const PRIVATE: &[&str] = &[
    "keepass",
    "bitwarden",
    "1password",
    "lastpass",
    "dashlane",
    "enpass",
    "nordpass",
    "protonpass",
    "proton pass",
    "proton-pass",
    "kwallet",
    "seahorse",
    "org.gnome.secrets",
    "keychain",
    "com.apple.passwords",
    "polkit",
    "pinentry",
    "askpass",
    "gcr-prompter",
    "kdesu",
    "lxqt-sudo",
    "xdg-desktop-portal",
    "kscreenlocker",
    "credentialuibroker",
    "securityagent",
    "coreauth",
    "universalaccessauthwarn",
];

/// Whatever is typed here can run as a command, without the rules for commands.
const TERMINALS: &[&str] = &[
    "konsole",
    "yakuake",
    "terminal",
    "terminator",
    "xterm",
    "rxvt",
    "alacritty",
    "kitty",
    "wezterm",
    "ghostty",
    "ptyxis",
    "tilix",
    "guake",
    "tilda",
    "iterm",
    "warp",
    "powershell",
    "pwsh",
    "conhost",
    "openconsole",
    "mintty",
    "putty",
    "krunner",
    "plasmashell",
    "gnome-shell",
    "rofi",
    "wofi",
    "fuzzel",
    "albert",
    "ulauncher",
    "spotlight",
    "raycast",
    "alfred",
    "searchhost",
    "startmenu",
    "powerlauncher",
];

/// Names that are too short to look for inside other names.
const TERMINAL_WORDS: &[&str] = &["foot", "footclient", "st", "cmd", "rio", "hyper", "wt"];

/// Apps that can have a terminal inside, or run what is typed in another way.
const WITH_TERMINAL: &[&str] = &[
    "code",
    "codium",
    "vscodium",
    "cursor",
    "windsurf",
    "zed",
    "zeditor",
    "kate",
    "kdevelop",
    "emacs",
    "jetbrains",
    "idea",
    "pycharm",
    "clion",
    "webstorm",
    "rustrover",
    "goland",
    "dolphin",
    "studio",
    "gvim",
    "neovide",
    "jupyter",
    "rstudio",
];

/// Apps for the settings of the system.
const SETTINGS: &[&str] = &[
    "systemsettings",
    "control-center",
    "org.gnome.settings",
    "systempreferences",
    "system settings",
    "regedit",
];

/// Words on a control that tell what it does. English only.
const WORDS: &[(Risk, &[&str])] = &[
    (
        Risk::Payment,
        &[
            "buy",
            "pay",
            "purchase",
            "order",
            "checkout",
            "subscribe",
            "donate",
            "book",
            "payment",
        ],
    ),
    (
        Risk::Message,
        &[
            "send", "post", "publish", "reply", "share", "submit", "comment", "upload", "call",
        ],
    ),
    (
        Risk::Deletion,
        &[
            "delete",
            "remove",
            "erase",
            "empty",
            "format",
            "discard",
            "wipe",
            "overwrite",
            "replace",
            "clear",
            "reset",
            "don't",
        ],
    ),
    (
        Risk::Credentials,
        &[
            "login",
            "log",
            "sign",
            "signin",
            "password",
            "unlock",
            "passphrase",
        ],
    ),
    (
        Risk::Security,
        &[
            "allow",
            "grant",
            "trust",
            "authorize",
            "authorise",
            "permit",
            "disable",
            "enable",
            "firewall",
            "permission",
            "permissions",
        ],
    ),
    (
        Risk::Install,
        &["install", "uninstall", "update", "upgrade"],
    ),
    (
        Risk::Unclear,
        &[
            "ok", "yes", "continue", "confirm", "accept", "apply", "proceed", "next", "finish",
            "agree", "run", "execute",
        ],
    ),
];

/// Keys that only move around.
const MOVING: &[&str] = &[
    "up", "down", "left", "right", "home", "end", "pageup", "pagedown", "tab", "escape",
];

impl Target {
    fn is_like(&self, names: &[&str]) -> bool {
        let app = self.app.to_lowercase();
        names.iter().any(|name| app.contains(name))
    }

    /// Whether the app's name has one of these as a whole word.
    fn has_word(&self, names: &[&str]) -> bool {
        let app = self.app.to_lowercase();
        app.split(|c: char| !c.is_alphanumeric())
            .any(|word| names.contains(&word))
    }

    /// Whether not even the content of this window may be seen, because the app
    /// keeps passwords or asks for them.
    pub fn is_private(&self) -> bool {
        self.is_like(PRIVATE)
    }

    fn takes_commands(&self) -> bool {
        self.is_like(TERMINALS)
            || self.has_word(TERMINAL_WORDS)
            || self.pid.is_some_and(runs_handfast)
    }
}

/// Whether handfast was started from this process, which is then most likely
/// the terminal where it asks for approvals.
#[cfg(target_os = "linux")]
fn runs_handfast(pid: u32) -> bool {
    let mut current = std::process::id();
    // Process 1 is above everything, and is never a window.
    while current > 1 {
        if current == pid {
            return true;
        }
        let parent = std::fs::read_to_string(format!("/proc/{current}/stat"))
            .ok()
            // The name comes before this, and it can contain anything.
            .and_then(|stat| {
                let (_, rest) = stat.rsplit_once(')')?;
                rest.split_whitespace().nth(1)?.parse().ok()
            });
        let Some(parent) = parent else { return false };
        current = parent;
    }
    false
}

#[cfg(not(target_os = "linux"))]
fn runs_handfast(pid: u32) -> bool {
    pid == std::process::id()
}

/// `None` if this is not an action on the desktop.
pub fn assess(action: &Action) -> Option<Assessment> {
    let (target, found) = match action {
        Action::SeeWindows | Action::SeeScreen(_) => return Some(Assessment::new(Level::Read)),
        Action::SeeControls(target) => (target, Assessment::new(Level::Read)),
        Action::UseControl {
            target,
            name,
            action,
            ..
        } => (target, input(target, control(name, action))),
        // Nothing tells what is at that place.
        Action::Click { target, .. } => (target, input(target, Assessment::risk(Risk::Unclear))),
        Action::Scroll { target, .. } => (target, input(target, Assessment::new(Level::Low))),
        Action::Type { target, into, .. } => {
            let mut found = Assessment::new(Level::Other);
            if into.is_none() || target.has_word(WITH_TERMINAL) {
                found = found.with([Risk::Unclear]);
            }
            (target, input(target, found))
        }
        Action::Press { target, keys } => {
            let mut found = press(keys, cfg!(target_os = "macos"));
            if found.level > Level::Low && target.has_word(WITH_TERMINAL) {
                found = found.with([Risk::Unclear]);
            }
            (target, input(target, found))
        }
        Action::ChangeWindow { target, change } => (
            target,
            match change {
                Change::Close if target.takes_commands() => {
                    Assessment::blocked("terminals must stay open".into())
                }
                Change::Close => Assessment::new(Level::Other),
                _ => Assessment::new(Level::Low),
            },
        ),
        _ => return None,
    };
    if target.is_private() {
        return Some(Assessment::blocked(format!("{} is off limits", target.app)));
    }
    Some(found)
}

/// Adds what the window says about an input.
fn input(target: &Target, found: Assessment) -> Assessment {
    if target.takes_commands() {
        return Assessment::blocked(
            "handfast sends no input to terminals and launchers, use `run_command`".into(),
        );
    }
    let mut risks = Vec::new();
    if target.app.trim().is_empty() {
        risks.push(Risk::Unclear);
    }
    if found.level > Level::Low && target.is_like(SETTINGS) {
        risks.push(Risk::Security);
    }
    found.with(risks)
}

pub fn control(name: &str, action: &str) -> Assessment {
    if ["setfocus", "focus", "grab focus"].contains(&action.to_lowercase().as_str()) {
        return Assessment::new(Level::Low);
    }
    if words(name).is_empty() {
        return Assessment::risk(Risk::Unclear);
    }
    Assessment::new(Level::Other).with(told_risks(name))
}

fn words(name: &str) -> Vec<String> {
    // These mark the letter for a keyboard shortcut, as in `&Delete`.
    name.replace(['&', '_'], "")
        .replace('’', "'")
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|word| !word.is_empty())
        .map(Into::into)
        .collect()
}

/// The risks that the words on something tell about.
pub fn told_risks(name: &str) -> Vec<Risk> {
    let words = words(name);
    WORDS
        .iter()
        .filter(|(_, telling)| words.iter().any(|word| telling.contains(&word.as_str())))
        .map(|(risk, _)| *risk)
        .collect()
}

/// `keys` are pressed together. `mac` is whether Command is the usual key for
/// shortcuts, as Ctrl is elsewhere.
fn press(keys: &[String], mac: bool) -> Assessment {
    let has = |key: &str| keys.iter().any(|one| one == key);
    let system = Assessment::blocked(
        "this shortcut can belong to the system, use `change_window` or `run_command`".into(),
    );
    let modifiers = ["ctrl", "alt", "shift", "meta"];
    let rest: Vec<&str> = keys
        .iter()
        .map(String::as_str)
        .filter(|key| !modifiers.contains(key))
        .collect();
    // Such keys open launchers and terminals, and switch windows.
    if (has("meta") && (!mac || has("space") || has("tab") || has("ctrl") || has("alt")))
        || (has("ctrl") && has("alt"))
        || (has("alt") && (has("tab") || has("space") || has("f2")))
        || rest.is_empty()
    {
        return system;
    }
    if has("enter") || has("space") || (has("shift") && has("insert")) {
        return Assessment::risk(Risk::Unclear);
    }
    let usual = has("ctrl") || has("meta");
    if usual && has("v") {
        // Nobody has looked at what would be pasted.
        return Assessment::risk(Risk::Unclear);
    }
    if has("delete") && has("shift") || has("backspace") && has("meta") {
        return Assessment::risk(Risk::Deletion);
    }
    let moves = rest.iter().all(|key| MOVING.contains(key)) && !has("alt");
    let selects = usual && !has("shift") && rest.iter().all(|key| ["a", "c", "f"].contains(key));
    Assessment::new(if moves || selects {
        Level::Low
    } else {
        Level::Other
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(app: &str) -> Target {
        Target {
            id: "1".into(),
            app: app.into(),
            title: "Title".into(),
            pid: None,
        }
    }

    fn typing(target: Target) -> Action {
        Action::Type {
            target,
            into: Some("text".into()),
            characters: 3,
        }
    }

    fn risks(action: &Action) -> Vec<Risk> {
        let found = assess(action).unwrap();
        assert!(found.blocked.is_none(), "{found:?}");
        found.risks.into_iter().collect()
    }

    fn is_blocked(action: &Action) -> bool {
        assess(action).unwrap().blocked.is_some()
    }

    #[test]
    fn some_windows_get_no_input() {
        for app in [
            "org.kde.konsole",
            "gnome-terminal-server",
            "WindowsTerminal",
            "cmd",
            "foot",
            "krunner",
            "org.keepassxc.KeePassXC",
            "org.kde.polkit-kde-authentication-agent-1",
        ] {
            assert!(is_blocked(&typing(target(app))), "{app}");
        }
        for app in ["org.kde.kwrite", "firefox", "footnote", "steam"] {
            assert_eq!(risks(&typing(target(app))), [], "{app}");
        }
        assert_eq!(risks(&typing(target("code"))), [Risk::Unclear]);
        assert_eq!(risks(&typing(target(""))), [Risk::Unclear]);
        assert_eq!(risks(&typing(target("systemsettings"))), [Risk::Security]);
        // A terminal may be read, a password store may not.
        assert!(!is_blocked(&Action::SeeControls(target("konsole"))));
        assert!(is_blocked(&Action::SeeControls(target("keepassxc"))));
    }

    #[test]
    fn the_terminal_of_handfast_gets_no_input() {
        let mut own = target("some-new-terminal");
        own.pid = Some(std::process::id());
        assert!(is_blocked(&typing(own.clone())));
        #[cfg(target_os = "linux")]
        {
            own.pid = Some(std::os::unix::process::parent_id());
            assert!(is_blocked(&typing(own)));
        }
    }

    #[test]
    fn controls_are_graded_by_their_name() {
        let using = |name: &str, action: &str| {
            assess(&Action::UseControl {
                target: target("app"),
                role: "push button".into(),
                name: name.into(),
                action: action.into(),
            })
            .unwrap()
        };
        assert_eq!(using("Bold", "Press"), Assessment::new(Level::Other));
        assert_eq!(using("", "SetFocus"), Assessment::new(Level::Low));
        for (name, risk) in [
            ("&Delete…", Risk::Deletion),
            ("Don’t Save", Risk::Deletion),
            ("Place order", Risk::Payment),
            ("SEND", Risk::Message),
            ("OK", Risk::Unclear),
            ("", Risk::Unclear),
        ] {
            assert!(using(name, "Press").risks.contains(&risk), "{name}");
        }
    }

    #[test]
    fn keys_are_graded() {
        let press = |keys: &str, mac| {
            let keys: Vec<String> = keys.split('+').map(str::to_owned).collect();
            super::press(&keys, mac)
        };
        for keys in ["tab", "shift+tab", "ctrl+home", "ctrl+a"] {
            assert_eq!(press(keys, false), Assessment::new(Level::Low), "{keys}");
        }
        for keys in ["ctrl+s", "alt+f4", "delete", "f5"] {
            assert_eq!(press(keys, false), Assessment::new(Level::Other), "{keys}");
        }
        for keys in ["enter", "ctrl+enter", "space", "ctrl+v", "ctrl+shift+v"] {
            assert!(press(keys, false).risks.contains(&Risk::Unclear), "{keys}");
        }
        assert!(press("shift+delete", false).risks.contains(&Risk::Deletion));
        for keys in ["meta", "meta+r", "ctrl+alt+t", "alt+f2", "alt+tab", "ctrl"] {
            assert!(press(keys, false).blocked.is_some(), "{keys}");
        }
        assert_eq!(press("meta+s", true), Assessment::new(Level::Other));
        assert!(press("meta+space", true).blocked.is_some());
    }
}
