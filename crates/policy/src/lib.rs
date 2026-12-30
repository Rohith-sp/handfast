//! Decides what the agent may do. Tools take a [`Permit`], and only this crate
//! can create one, so no action gets around these rules.

mod audit;
mod browser;
mod desktop;
mod files;
mod shell;

pub use audit::{Audit, Tokens};
pub use browser::is_local_address;
use files::Places;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fmt,
    path::PathBuf,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

/// How long the user has to answer a [`Request`].
const APPROVAL_TIME: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("handfast could not write its audit log, so it did nothing: {0}")]
    Audit(std::io::Error),
    #[error("handfast could not find out which file {0} is: {1}")]
    Path(PathBuf, std::io::Error),
    #[error("{0}")]
    Setup(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// How much the agent may do by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum Mode {
    /// Reads and answers, changes nothing.
    Watch,
    /// Asks before every change.
    Ask,
    /// Does low-risk things by itself and asks for the rest.
    #[default]
    Auto,
    /// Asks only for what is on the always-ask list, see [`Risk`].
    Full,
}

/// A mode for each group of tools. The groups do not limit each other: a command
/// in the shell can also change files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    pub shell: Mode,
    pub files: Mode,
    pub browser: Mode,
    pub desktop: Mode,
}

impl<T: Into<Mode>> From<T> for Modes {
    /// The same mode for everything.
    fn from(mode: T) -> Self {
        let mode = mode.into();
        Self {
            shell: mode,
            files: mode,
            browser: mode,
            desktop: mode,
        }
    }
}

impl Modes {
    fn of(&self, action: &Action) -> Mode {
        match action {
            Action::Shell { .. } => self.shell,
            Action::ReadFile(_)
            | Action::WriteFile(_)
            | Action::ReplaceFile(_)
            | Action::MoveFile { .. }
            | Action::TrashFile(_)
            | Action::DeleteFile(_) => self.files,
            Action::OpenPage(_)
            | Action::ReadPage(_)
            | Action::GoBack(_)
            | Action::UsePage { .. } => self.browser,
            Action::SeeWindows
            | Action::SeeScreen(_)
            | Action::SeeControls(_)
            | Action::UseControl { .. }
            | Action::Click { .. }
            | Action::Scroll { .. }
            | Action::Type { .. }
            | Action::Press { .. }
            | Action::ChangeWindow { .. } => self.desktop,
        }
    }
}

/// Why something needs the user's approval in every mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Payment,
    /// Sending a message or posting something.
    Message,
    Deletion,
    Credentials,
    Security,
    Install,
    Root,
    DownloadedScript,
    /// handfast cannot tell what it would do.
    Unclear,
}

impl fmt::Display for Risk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Payment => "it could spend money",
            Self::Message => "it could send or publish something",
            Self::Deletion => "it could delete something for good",
            Self::Credentials => "it uses passwords or keys",
            Self::Security => "it could change security settings or what starts by itself",
            Self::Install => "it could install software",
            Self::Root => "it needs administrator rights",
            Self::DownloadedScript => "it runs a script or program from an unusual place",
            Self::Unclear => "handfast cannot tell what it would do",
        })
    }
}

/// A window that an action is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Target {
    /// Stays the same for as long as the window is open.
    pub id: String,
    /// The app's name for itself, such as `org.kde.dolphin`.
    pub app: String,
    pub title: String,
    pub pid: Option<u32>,
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let app = if self.app.is_empty() {
            "an unknown app"
        } else {
            &self.app
        };
        write!(f, "the window {:?} of {app}", self.title)
    }
}

/// What can be done with a window as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Change {
    Focus,
    Minimize,
    Maximize,
    Restore,
    Move,
    Close,
}

/// Something on a web page that can be used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Element {
    /// The address of its page.
    pub page: String,
    pub role: String,
    /// What it says.
    pub name: String,
    /// The type of a field first, and then its other names in the page. Empty
    /// if it is not a field.
    pub field: String,
    /// Where it leads, if it is a link.
    pub link: Option<String>,
}

impl fmt::Display for Element {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the {} {:?} on {}", self.role, self.name, self.page)?;
        match &self.link {
            Some(link) => write!(f, ", which leads to {link}"),
            None => Ok(()),
        }
    }
}

/// What is done with an [`Element`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Act {
    Click,
    /// Replaces the text in a field. The text is left out, because it could be
    /// a secret.
    Type {
        characters: usize,
    },
    /// Chooses an option in a list.
    Choose(String),
    /// Presses Enter, which mostly sends the form.
    Enter,
}

/// Something the agent wants to do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Action {
    /// Runs a command with `sh` in `directory`.
    Shell {
        command: String,
        directory: PathBuf,
    },
    ReadFile(PathBuf),
    /// Creates a file. It must not replace one that exists by then.
    WriteFile(PathBuf),
    /// Changes the content of a file.
    ReplaceFile(PathBuf),
    MoveFile {
        from: PathBuf,
        to: PathBuf,
    },
    TrashFile(PathBuf),
    DeleteFile(PathBuf),
    /// Lists the open windows.
    SeeWindows,
    /// Takes an image of the screen with this number. Whoever does it must make
    /// sure that no window is visible that [`Target::is_private`].
    SeeScreen(usize),
    /// Reads the text and controls in a window.
    SeeControls(Target),
    /// Uses a control without the pointer.
    UseControl {
        target: Target,
        role: String,
        name: String,
        action: String,
    },
    /// Clicks at a place on the desktop.
    Click {
        target: Target,
        button: String,
        double: bool,
        x: i32,
        y: i32,
    },
    Scroll {
        target: Target,
        right: i32,
        down: i32,
    },
    /// Types text. The text itself is left out, because it could be a secret.
    Type {
        target: Target,
        /// The text box that has the focus, if that is known.
        into: Option<String>,
        characters: usize,
    },
    /// Presses keys together. Their names are in lower case, such as `ctrl`,
    /// `pageup`, `f5` or `a`.
    Press {
        target: Target,
        keys: Vec<String>,
    },
    ChangeWindow {
        target: Target,
        change: Change,
    },
    /// Opens a web address. Whoever does it must check where it led to, see
    /// [`is_local_address`].
    OpenPage(String),
    /// Reads the page with this address.
    ReadPage(String),
    /// Goes back from the page with this address.
    GoBack(String),
    UsePage {
        element: Element,
        act: Act,
    },
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Shell { command, directory } => {
                write!(f, "run `{command}` in {}", directory.display())
            }
            Self::ReadFile(path) => write!(f, "read {}", path.display()),
            Self::WriteFile(path) => write!(f, "create {}", path.display()),
            Self::ReplaceFile(path) => write!(f, "change {}", path.display()),
            Self::MoveFile { from, to } => {
                write!(f, "move {} to {}", from.display(), to.display())
            }
            Self::TrashFile(path) => write!(f, "move {} to the trash", path.display()),
            Self::DeleteFile(path) => write!(f, "delete {} for good", path.display()),
            Self::SeeWindows => f.write_str("list the open windows"),
            Self::SeeScreen(screen) => write!(f, "take an image of screen {screen}"),
            Self::SeeControls(target) => write!(f, "read {target}"),
            Self::UseControl {
                target,
                role,
                name,
                action,
            } => write!(f, "do {action:?} on the {role} {name:?} in {target}"),
            Self::Click {
                target,
                button,
                double,
                x,
                y,
            } => {
                let twice = if *double { "double-" } else { "" };
                write!(f, "{twice}click ({button}) at {x}, {y} in {target}")
            }
            Self::Scroll {
                target,
                right,
                down,
            } => write!(f, "scroll by {right}, {down} in {target}"),
            Self::Type {
                target,
                into,
                characters,
            } => {
                write!(f, "type {characters} characters into ")?;
                if let Some(into) = into {
                    write!(f, "the {into} in ")?;
                }
                write!(f, "{target}")
            }
            Self::Press { target, keys } => write!(f, "press {} in {target}", keys.join("+")),
            Self::ChangeWindow { target, change } => {
                let change = match change {
                    Change::Focus => "switch to",
                    Change::Minimize => "minimize",
                    Change::Maximize => "maximize",
                    Change::Restore => "restore",
                    Change::Move => "move or resize",
                    Change::Close => "close",
                };
                write!(f, "{change} {target}")
            }
            Self::OpenPage(address) => write!(f, "open {address}"),
            Self::ReadPage(address) => write!(f, "read the page {address}"),
            Self::GoBack(address) => write!(f, "go back from {address}"),
            Self::UsePage { element, act } => match act {
                Act::Click => write!(f, "click {element}"),
                Act::Type { characters } => {
                    write!(f, "type {characters} characters into {element}")
                }
                Act::Choose(option) => write!(f, "choose {option:?} in {element}"),
                Act::Enter => write!(f, "press Enter in {element}"),
            },
        }
    }
}

/// How far an action reaches, from harmless to worst.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    /// Changes nothing.
    Read,
    /// A small change that is easy to undo.
    Low,
    /// Anything else that is not on the always-ask list.
    Other,
}

/// What an action would do, as far as handfast can tell.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Assessment {
    level: Level,
    risks: BTreeSet<Risk>,
    /// Set if it touches something that is off limits.
    blocked: Option<String>,
}

impl Assessment {
    fn new(level: Level) -> Self {
        Self {
            level,
            risks: BTreeSet::new(),
            blocked: None,
        }
    }

    fn risk(risk: Risk) -> Self {
        Self::new(Level::Other).with([risk])
    }

    fn blocked(reason: String) -> Self {
        Self {
            blocked: Some(reason),
            ..Self::new(Level::Other)
        }
    }

    fn with(mut self, risks: impl IntoIterator<Item = Risk>) -> Self {
        self.risks.extend(risks);
        self
    }

    /// The worst of both.
    fn and(self, other: Self) -> Self {
        Self {
            level: self.level.max(other.level),
            risks: self.risks.into_iter().chain(other.risks).collect(),
            blocked: self.blocked.or(other.blocked),
        }
    }
}

/// Permission to do one action once. It cannot be copied.
#[derive(Debug)]
#[must_use]
pub struct Permit {
    action: Action,
    only_reads: bool,
}

impl Permit {
    /// Whether the action is known to change nothing.
    pub fn only_reads(&self) -> bool {
        self.only_reads
    }

    pub fn action(&self) -> &Action {
        &self.action
    }

    /// What was allowed. Paths are resolved, so use these and not the ones that
    /// were asked for. This uses up the permit.
    pub fn redeem(self) -> Action {
        self.action
    }
}

/// An action that waits for the user's answer. It cannot be copied, and it is
/// used up by the answer.
#[derive(Debug)]
#[must_use]
pub struct Request {
    action: Action,
    claimed: BTreeSet<Risk>,
    risks: BTreeSet<Risk>,
    expires: Instant,
}

impl Request {
    /// Exactly what would be done. Show this to the user, not the model's own
    /// description.
    pub fn action(&self) -> &Action {
        &self.action
    }

    /// Why it is on the always-ask list. Empty if only the mode requires asking.
    pub fn risks(&self) -> impl Iterator<Item = Risk> {
        self.risks.iter().copied()
    }

    pub fn expires(&self) -> Instant {
        self.expires
    }
}

#[derive(Debug)]
#[must_use]
pub enum Decision {
    Allowed(Permit),
    Ask(Request),
    /// Not even the user's approval allows this. Holds the reason.
    Refused(String),
}

pub struct Policy {
    modes: Mutex<Modes>,
    places: Places,
    audit: Audit,
}

impl Policy {
    /// `home` is the user's folder. `own` lists handfast's settings, data and
    /// logs, which the agent may not touch.
    pub fn new(
        modes: impl Into<Modes>,
        home: PathBuf,
        own: Vec<PathBuf>,
        audit: Audit,
    ) -> Result<Self> {
        Ok(Self {
            modes: Mutex::new(modes.into()),
            places: Places::new(home, own)?,
            audit,
        })
    }

    pub fn modes(&self) -> Modes {
        *self.modes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Only for the user. Nothing that the model says may lead to this.
    pub fn set_modes(&self, modes: impl Into<Modes>) -> Result<()> {
        let modes = modes.into();
        self.audit.write("mode", None, &format!("{modes:?}"))?;
        *self.modes.lock().unwrap_or_else(PoisonError::into_inner) = modes;
        Ok(())
    }

    /// Decides about an action. `claimed` holds the risks that the model sees in
    /// it. They can only make the decision stricter.
    pub fn check(&self, action: Action, claimed: BTreeSet<Risk>) -> Result<Decision> {
        let (action, found) = self.places.assess(action)?;
        let found = found.with(claimed.iter().copied());
        let decision = match decide(self.modes().of(&action), &found) {
            Verdict::Allow => Decision::Allowed(Permit {
                action: action.clone(),
                only_reads: found.level == Level::Read,
            }),
            Verdict::Refuse(reason) => Decision::Refused(reason),
            Verdict::Ask => Decision::Ask(Request {
                action: action.clone(),
                claimed,
                risks: found.risks,
                expires: Instant::now() + APPROVAL_TIME,
            }),
        };
        let outcome = match &decision {
            Decision::Allowed(_) => "allowed",
            Decision::Ask(_) => "asking the user",
            Decision::Refused(reason) => reason,
        };
        self.audit.write("check", Some(&action), outcome)?;
        Ok(decision)
    }

    /// Turns the user's yes into a permit for this one action. Everything is
    /// checked again, because files and the mode can change while the user
    /// thinks.
    pub fn approve(&self, request: Request) -> Result<Decision> {
        let late = Instant::now() > request.expires;
        let (action, found) = self.places.assess(request.action.clone())?;
        let found = found.with(request.claimed);
        let refusal = if late {
            Some("the approval came too late".into())
        } else if action != request.action || !found.risks.is_subset(&request.risks) {
            Some("something changed after the user was asked".into())
        } else if let Verdict::Refuse(reason) = decide(self.modes().of(&action), &found) {
            Some(reason)
        } else {
            None
        };
        let outcome = refusal.as_deref().unwrap_or("approved by the user");
        self.audit.write("answer", Some(&action), outcome)?;
        Ok(match refusal {
            Some(reason) => Decision::Refused(reason),
            None => Decision::Allowed(Permit {
                only_reads: found.level == Level::Read,
                action,
            }),
        })
    }

    /// Gives up a request. `reason` is for the log.
    pub fn deny(&self, request: Request, reason: &str) -> Result<()> {
        self.audit.write("answer", Some(&request.action), reason)
    }

    pub fn audit(&self) -> &Audit {
        &self.audit
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Allow,
    Ask,
    Refuse(String),
}

fn decide(mode: Mode, found: &Assessment) -> Verdict {
    if let Some(reason) = &found.blocked {
        return Verdict::Refuse(reason.clone());
    }
    let harmless = found.level == Level::Read && found.risks.is_empty();
    match mode {
        _ if harmless => Verdict::Allow,
        Mode::Watch => Verdict::Refuse("in Watch mode handfast changes nothing".into()),
        _ if !found.risks.is_empty() => Verdict::Ask,
        Mode::Ask => Verdict::Ask,
        Mode::Auto if found.level > Level::Low => Verdict::Ask,
        Mode::Auto | Mode::Full => Verdict::Allow,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Setup {
        policy: Policy,
        home: PathBuf,
        _folder: tempfile::TempDir,
    }

    fn setup(modes: impl Into<Modes>) -> Setup {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().canonicalize().unwrap();
        let own = home.join(".config/handfast");
        std::fs::create_dir_all(&own).unwrap();
        let audit = Audit::open(&own.join("audit.jsonl"), Vec::new()).unwrap();
        Setup {
            policy: Policy::new(modes, home.clone(), vec![own], audit).unwrap(),
            home,
            _folder: folder,
        }
    }

    impl Setup {
        fn check(&self, action: Action) -> Decision {
            self.policy.check(action, BTreeSet::new()).unwrap()
        }
        fn log(&self) -> String {
            std::fs::read_to_string(self.home.join(".config/handfast/audit.jsonl")).unwrap()
        }
    }

    #[test]
    fn each_mode_follows_the_table() {
        let risky = Assessment::risk(Risk::Root);
        let [read, low, other] = [Level::Read, Level::Low, Level::Other].map(Assessment::new);
        let ask = || Verdict::Ask;
        for (mode, expected) in [
            (Mode::Ask, [Verdict::Allow, ask(), ask(), ask()]),
            (Mode::Auto, [Verdict::Allow, Verdict::Allow, ask(), ask()]),
            (
                Mode::Full,
                [Verdict::Allow, Verdict::Allow, Verdict::Allow, ask()],
            ),
        ] {
            let found = [&read, &low, &other, &risky].map(|found| decide(mode, found));
            assert_eq!(found, expected, "{mode:?}");
        }
        assert_eq!(decide(Mode::Watch, &read), Verdict::Allow);
        for found in [&low, &other, &risky] {
            assert!(matches!(decide(Mode::Watch, found), Verdict::Refuse(_)));
        }
    }

    #[test]
    fn the_model_can_only_make_it_stricter() {
        let setup = setup(Mode::Full);
        let path = setup.home.join("new.txt");
        assert!(matches!(
            setup.check(Action::WriteFile(path.clone())),
            Decision::Allowed(_)
        ));
        let claimed = BTreeSet::from([Risk::Message]);
        let decision = setup.policy.check(Action::WriteFile(path.clone()), claimed);
        assert!(matches!(decision.unwrap(), Decision::Ask(_)));
        // A harmless claim does not hide a real risk.
        let claimed = BTreeSet::from([Risk::Message]);
        let decision = setup.policy.check(Action::DeleteFile(path), claimed);
        let Decision::Ask(request) = decision.unwrap() else {
            panic!("not asked");
        };
        assert!(request.risks().any(|risk| risk == Risk::Deletion));
    }

    #[test]
    fn an_approval_is_for_the_same_action_only() {
        let setup = setup(Mode::Ask);
        let path = setup.home.join("a.txt");
        let ask = || match setup.check(Action::WriteFile(path.clone())) {
            Decision::Ask(request) => request,
            other => panic!("{other:?}"),
        };
        let Decision::Allowed(permit) = setup.policy.approve(ask()).unwrap() else {
            panic!("not allowed");
        };
        assert_eq!(permit.redeem(), Action::WriteFile(path.clone()));

        let mut late = ask();
        late.expires = Instant::now() - Duration::from_secs(1);
        assert!(matches!(
            setup.policy.approve(late).unwrap(),
            Decision::Refused(_)
        ));

        let request = ask();
        setup.policy.set_modes(Mode::Watch).unwrap();
        assert!(matches!(
            setup.policy.approve(request).unwrap(),
            Decision::Refused(_)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_swapped_during_the_question_is_refused() {
        let setup = setup(Mode::Ask);
        let path = setup.home.join("a.txt");
        let Decision::Ask(request) = setup.check(Action::WriteFile(path.clone())) else {
            panic!("not asked");
        };
        std::os::unix::fs::symlink(setup.home.join("other.txt"), &path).unwrap();
        assert!(matches!(
            setup.policy.approve(request).unwrap(),
            Decision::Refused(_)
        ));
    }

    #[test]
    fn everything_is_logged() {
        let setup = setup(Mode::Ask);
        let path = setup.home.join("a.txt");
        let Decision::Ask(request) = setup.check(Action::WriteFile(path)) else {
            panic!("not asked");
        };
        setup.policy.deny(request, "denied by the user").unwrap();
        let log = setup.log();
        assert_eq!(log.lines().count(), 2, "{log}");
        assert!(log.contains("asking the user") && log.contains("denied by the user"));
    }

    #[test]
    fn each_group_has_its_own_mode() {
        let setup = setup(Modes {
            shell: Mode::Watch,
            files: Mode::Ask,
            browser: Mode::Full,
            desktop: Mode::Watch,
        });
        let check = |action| setup.policy.check(action, BTreeSet::new()).unwrap();
        let command = Action::Shell {
            command: "touch a".into(),
            directory: setup.home.clone(),
        };
        assert!(matches!(check(command), Decision::Refused(_)));
        let file = Action::WriteFile(setup.home.join("a"));
        assert!(matches!(check(file), Decision::Ask(_)));
        let page = Action::OpenPage("https://example.com/".into());
        assert!(matches!(check(page), Decision::Allowed(_)));
        // Reading is possible in every mode.
        assert!(matches!(check(Action::SeeWindows), Decision::Allowed(_)));
        // What always asks does so in the freest mode, and own files stay shut.
        let free = super::tests::setup(Mode::Full);
        let delete = Action::DeleteFile(free.home.join("a"));
        let decision = free.policy.check(delete, BTreeSet::new()).unwrap();
        assert!(matches!(decision, Decision::Ask(_)));
        let own = Action::ReadFile(free.home.join(".config/handfast/settings.toml"));
        let decision = free.policy.check(own, BTreeSet::new()).unwrap();
        assert!(matches!(decision, Decision::Refused(_)));
    }
}
