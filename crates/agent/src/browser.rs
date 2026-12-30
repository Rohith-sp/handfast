//! Works with web pages, in a browser that has a profile of its own.
//!
//! What the model has read is remembered here. Only an element that was read can
//! be used, and only if it is still the same right before.

use crate::{
    desktop::Output,
    shell::{Group, without_secrets},
};
use chromiumoxide::{
    Browser as Connection, Page,
    cdp::{
        browser_protocol::{
            browser::{
                EventDownloadWillBegin, SetDownloadBehaviorBehavior, SetDownloadBehaviorParams,
            },
            input::{
                DispatchKeyEventParams, DispatchKeyEventType, DispatchMouseEventParams,
                DispatchMouseEventType, InsertTextParams, MouseButton,
            },
            page::{
                CreateIsolatedWorldParams, DialogType, EventFrameRequestedNavigation,
                EventFrameStartedLoading, EventFrameStoppedLoading, EventJavascriptDialogOpening,
                FrameId, GetNavigationHistoryParams, HandleJavaScriptDialogParams, NavigateParams,
                NavigateToHistoryEntryParams,
            },
            target::{CreateTargetParams, TargetId},
        },
        js_protocol::runtime::EvaluateParams,
    },
    error::CdpError,
    handler::HandlerConfig,
};
use futures_util::StreamExt;
use handfast_policy::{Act, Action, Element, Permit, is_local_address};
use process_wrap::tokio::CommandWrap;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    ffi::OsString,
    fmt::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

const SCRIPT: &str = include_str!("page.js");
const START_TIME: Duration = Duration::from_secs(20);
/// Longest wait for one answer of the browser.
const ANSWER_TIME: Duration = Duration::from_secs(5);
/// Longest wait for a page. After this, the model gets what is there.
const LOAD_TIME: Duration = Duration::from_secs(15);
/// A click can take this long to start loading another page.
const REACTION_TIME: Duration = Duration::from_millis(300);
const POLL: Duration = Duration::from_millis(30);
/// How long a page must be quiet to count as ready, in milliseconds.
const QUIET: u32 = 300;
const LONGEST_UNREST: u32 = 2500;
/// Longest text of a page in one result, in bytes.
const LONGEST_PAGE: usize = 20_000;
/// The same after an action, when the model mostly knows the page.
const LONGEST_RESULT: usize = 8_000;
const LONGEST_LINE: usize = 4_000;
const LONGEST_TEXT: usize = 20_000;
const CUT_OFF: &str = "more lines, use `read_page`";
/// Lines before an element that was used, to show where it is.
const LINES_BEFORE: usize = 5;
/// Of messages and file names that a page made up, kept for one result.
const MOST_NEWS: usize = 5;
const LONGEST_NEWS: usize = 300;

/// How the browser is started.
#[derive(Clone, Debug, Default)]
pub struct BrowserSettings {
    /// The browser to use. handfast looks for one if this is left out.
    pub program: Option<PathBuf>,
    /// The folder of its profile. It keeps logins and cookies between tasks.
    pub profile: PathBuf,
    /// Without a window. Then the user cannot log in or watch.
    pub headless: bool,
    /// More arguments, for tests.
    pub arguments: Vec<String>,
}

/// The browser of the agent. It starts when the first page is opened.
#[derive(Clone)]
pub struct Browser(Arc<Inner>);

struct Inner {
    settings: BrowserSettings,
    running: tokio::sync::Mutex<Option<Running>>,
    state: Mutex<State>,
}

struct Running {
    connection: Connection,
    group: Group,
    /// The port that controls this browser.
    port: u16,
    tabs: HashMap<TargetId, Tab>,
    /// Names of files that a page tried to download.
    downloads: Arc<Mutex<Vec<String>>>,
}

impl Running {
    /// The browser has ended, for example because the user closed it.
    fn has_ended(&mut self) -> bool {
        !matches!(self.group.0.try_wait(), Ok(None))
    }
}

#[derive(Clone)]
struct Tab {
    page: Page,
    watched: Arc<Mutex<Watched>>,
}

/// Adds something that a page made up, if there is not too much of it already.
fn note(all: &mut Vec<String>, text: &str) {
    if all.len() < MOST_NEWS {
        all.push(text.chars().take(LONGEST_NEWS).collect());
    }
}

/// What a page did by itself.
#[derive(Default)]
struct Watched {
    loading: bool,
    /// How often a page has finished loading.
    loaded: u32,
    /// For the model.
    news: Vec<String>,
}

#[derive(Default)]
struct State {
    /// Each with its number, and its address when it was last read.
    tabs: Vec<(u32, TargetId, String)>,
    current: Option<TargetId>,
    elements: HashMap<u32, (TargetId, Element)>,
    last_tab: u32,
    next_element: u32,
    /// Local hosts with their ports that were allowed.
    local: HashSet<String>,
}

impl State {
    /// The tab with this number, or the current one.
    fn tab(&self, number: Option<u32>) -> Result<&(u32, TargetId, String), String> {
        let found = self.tabs.iter().find(|(other, id, _)| match number {
            Some(number) => *other == number,
            None => self.current.as_ref() == Some(id),
        });
        found.ok_or_else(|| match number {
            Some(number) => format!("There is no tab {number}."),
            None => "No page is open. Use `open_page` first.".into(),
        })
    }
}

/// A tool call for the browser.
#[derive(Clone, Debug)]
pub enum Browse {
    Open {
        address: String,
        new_tab: bool,
    },
    Read {
        tab: Option<u32>,
        from_line: usize,
        scroll: bool,
    },
    Back {
        tab: Option<u32>,
    },
    Click {
        element: u32,
    },
    Type {
        element: u32,
        text: String,
    },
    Choose {
        element: u32,
        option: String,
    },
    Enter {
        element: u32,
    },
}

/// A page as the script in `page.js` reads it.
#[derive(Deserialize)]
struct Reading {
    page: String,
    title: String,
    lines: Vec<String>,
    elements: Vec<(u32, Element)>,
    next: u32,
}

/// The answer of the script to an action.
#[derive(Default, Deserialize)]
struct Answer {
    problem: Option<String>,
    #[serde(default)]
    x: f64,
    #[serde(default)]
    y: f64,
    #[serde(default)]
    insert: bool,
}

impl Answer {
    fn ok(self) -> Result<Self, String> {
        match self.problem {
            Some(problem) => Err(format!("{problem} Use `read_page` and try again.")),
            None => Ok(self),
        }
    }
}

/// Windows gives resolved paths as `\\?\C:\…`. Chrome starts with such a profile,
/// but saves no cookies in it and does not report downloads.
fn plain(path: &Path) -> &Path {
    let short = path.to_str().and_then(|path| path.strip_prefix(r"\\?\"));
    match short {
        Some(short) if short.get(1..3) == Some(r":\") => Path::new(short),
        _ => path,
    }
}

impl Browser {
    pub fn new(settings: BrowserSettings) -> Self {
        Self(Arc::new(Inner {
            settings,
            running: tokio::sync::Mutex::default(),
            state: Mutex::default(),
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the browser with everything it started. With a `limit` above zero,
    /// it can first save new cookies. Returns whether it ended by itself, or was
    /// not open.
    pub async fn close(&self, limit: Duration) -> bool {
        let Some(mut running) = self.0.running.lock().await.take() else {
            return true;
        };
        *self.state() = State::default();
        // Dropping the group ends whatever is left.
        limit > Duration::ZERO
            && tokio::time::timeout(limit, async {
                running.connection.close().await.ok();
                running.group.0.wait().await.is_ok()
            })
            .await
            .unwrap_or(false)
    }

    /// What to ask the policy for. Fails if the model has not looked yet.
    pub fn action(&self, call: &Browse) -> Result<Action, String> {
        let state = self.state();
        let using = |number: &u32, act: Act| {
            let (_, element) = state
                .elements
                .get(number)
                .ok_or("There is no such element. Use `read_page` first.")?;
            Ok::<_, String>(Action::UsePage {
                element: element.clone(),
                act,
            })
        };
        Ok(match call {
            Browse::Open { address, .. } => {
                let address = address.trim();
                // As in an address bar.
                Action::OpenPage(if address.contains("://") {
                    address.into()
                } else {
                    format!("https://{address}")
                })
            }
            Browse::Read { tab, .. } => Action::ReadPage(state.tab(*tab)?.2.clone()),
            Browse::Back { tab } => Action::GoBack(state.tab(*tab)?.2.clone()),
            Browse::Click { element } => using(element, Act::Click)?,
            Browse::Type { element, text } => {
                let characters = text.chars().count();
                if characters > LONGEST_TEXT {
                    return Err(format!("At most {LONGEST_TEXT} characters at once."));
                }
                using(element, Act::Type { characters })?
            }
            Browse::Choose { element, option } => using(element, Act::Choose(option.clone()))?,
            Browse::Enter { element } => using(element, Act::Enter)?,
        })
    }

    /// Does what the permit allows, and returns what the page shows then.
    pub async fn run(
        &self,
        permit: Permit,
        call: &Browse,
        hidden: &[OsString],
    ) -> Result<Output, String> {
        let mut slot = self.0.running.lock().await;
        if slot.as_mut().is_some_and(Running::has_ended) {
            *slot = None;
            // What was read is gone, but the user's answers still count.
            let mut state = self.state();
            state.tabs.clear();
            state.elements.clear();
            state.current = None;
        }
        let action = permit.redeem();
        if slot.is_none() {
            if !matches!(action, Action::OpenPage(_)) {
                return Err("The browser was closed. Use `open_page`.".into());
            }
            *slot = Some(self.start(hidden).await?);
        }
        let running = slot.as_mut().ok_or("The browser did not start.")?;

        let (mut from_line, mut longest) = (1, LONGEST_RESULT);
        let mut tab = match (&action, call) {
            (Action::OpenPage(address), Browse::Open { new_tab, .. }) => {
                self.open(running, address, *new_tab).await?
            }
            (
                Action::ReadPage(_),
                Browse::Read {
                    tab,
                    from_line: line,
                    scroll,
                },
            ) => {
                (from_line, longest) = (*line, LONGEST_PAGE);
                let tab = self.tab(running, *tab)?;
                if *scroll {
                    tab.ask::<Answer>("scroll", &[]).await?.ok()?;
                    tokio::time::sleep(REACTION_TIME).await;
                }
                tab
            }
            (Action::GoBack(_), Browse::Back { tab }) => {
                let tab = self.tab(running, *tab)?;
                tab.back().await?;
                tab
            }
            (Action::UsePage { element, act }, _) => self.act(running, element, act, call).await?,
            _ => return Err("the approval was for something else".into()),
        };

        let before: HashSet<TargetId> = running.tabs.keys().cloned().collect();
        tab.settle().await;
        self.find_tabs(running).await?;
        // The page can have opened a new tab, which is then in front.
        if !matches!(call, Browse::Read { .. })
            && let Some(new) = running.tabs.iter().find(|(id, _)| !before.contains(*id))
        {
            tab = new.1.clone();
            tab.settle().await;
        }
        if !running.tabs.contains_key(tab.page.target_id()) {
            return Ok("The tab was closed.".to_owned().into());
        }
        let mut text = String::new();
        for name in running
            .downloads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
        {
            let _ = writeln!(
                text,
                "(The page tried to download {name:?}. handfast does not allow that.)"
            );
        }
        let used = match call {
            Browse::Click { element }
            | Browse::Type { element, .. }
            | Browse::Choose { element, .. }
            | Browse::Enter { element } => Some(*element),
            _ => None,
        };
        let (page, shows_state) = self
            .read(running.port, &tab, from_line, longest, used)
            .await?;
        text.push_str(&page);
        Ok(Output {
            text,
            image: None,
            shows_state,
        })
    }

    /// Opens the browser for the user, for example to log in somewhere, and
    /// waits until the user closes it. The agent has no access to it.
    pub async fn open_for_user(&self, hidden: &[OsString]) -> Result<(), String> {
        let mut group = self.launch(None, hidden)?;
        match group.0.wait().await {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(format!("The browser ended with {status}.")),
            Err(error) => Err(format!("The browser could not be followed: {error}")),
        }
    }

    /// Starts the browser. With `control`, other programs can connect to it.
    fn launch(&self, control: Option<&str>, hidden: &[OsString]) -> Result<Group, String> {
        let settings = &self.0.settings;
        let program = match &settings.program {
            Some(program) => program.clone(),
            None => find_browser().ok_or(
                "No browser was found that handfast can use. The user can install Chromium, \
                 Google Chrome, Microsoft Edge or Brave.",
            )?,
        };
        let failed = |error: std::io::Error| format!("The browser did not start: {error}");
        std::fs::create_dir_all(&settings.profile).map_err(failed)?;
        // It holds logins.
        #[cfg(unix)]
        std::fs::set_permissions(
            &settings.profile,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .map_err(failed)?;
        let mut wrapped = CommandWrap::with_new(program, |process| {
            process
                .args(control)
                .args([
                    "--no-first-run",
                    "--no-default-browser-check",
                    // On Linux, it would otherwise wait until the user unlocks
                    // the wallet, and no page would load before that.
                    "--password-store=basic",
                ])
                .arg({
                    let mut option = OsString::from("--user-data-dir=");
                    option.push(plain(&settings.profile));
                    option
                })
                .args(settings.headless.then_some("--headless=new"))
                .args(&settings.arguments)
                .arg("about:blank")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            without_secrets(process, hidden);
        });
        #[cfg(unix)]
        wrapped.wrap(process_wrap::tokio::ProcessSession);
        #[cfg(windows)]
        wrapped.wrap(process_wrap::tokio::JobObject);
        Ok(Group(wrapped.spawn().map_err(failed)?))
    }

    async fn start(&self, hidden: &[OsString]) -> Result<Running, String> {
        // The browser writes its port here. An old one would lead elsewhere.
        let port_file = self.0.settings.profile.join("DevToolsActivePort");
        if let Err(error) = std::fs::remove_file(&port_file)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(format!("The browser did not start: {error}"));
        }
        let mut group = self.launch(Some("--remote-debugging-port=0"), hidden)?;

        let deadline = Instant::now() + START_TIME;
        let (port, path) = loop {
            let text = std::fs::read_to_string(&port_file).unwrap_or_default();
            if let Some((port, path)) = text.split_once('\n')
                && let Ok(port) = port.trim().parse::<u16>()
                && path.trim().starts_with('/')
            {
                break (port, path.trim().to_owned());
            }
            if !matches!(group.0.try_wait(), Ok(None)) {
                return Err(
                    "The browser ended at once. Most likely it is open already, \
                     for another task or for the user."
                        .into(),
                );
            }
            if Instant::now() > deadline {
                return Err("The browser did not start in time.".into());
            }
            tokio::time::sleep(POLL).await;
        };
        let config = HandlerConfig {
            ignore_https_errors: false,
            viewport: None,
            ..HandlerConfig::default()
        };
        let address = format!("ws://127.0.0.1:{port}{path}");
        let (connection, mut handler) =
            soon(Connection::connect_with_config(address, config)).await?;
        // Ends together with the browser.
        tokio::spawn(async move { while handler.next().await.is_some() {} });
        // They would write files that nobody has allowed.
        let mut deny = SetDownloadBehaviorParams::new(SetDownloadBehaviorBehavior::Deny);
        deny.events_enabled = Some(true);
        soon(connection.execute(deny)).await?;
        let mut tried = soon(connection.event_listener::<EventDownloadWillBegin>()).await?;
        let downloads: Arc<Mutex<Vec<String>>> = Arc::default();
        let names = Arc::clone(&downloads);
        tokio::spawn(async move {
            while let Some(event) = tried.next().await {
                let mut names = names.lock().unwrap_or_else(PoisonError::into_inner);
                note(&mut names, &event.suggested_filename);
            }
        });
        let mut running = Running {
            connection,
            group,
            port,
            tabs: HashMap::new(),
            downloads,
        };
        // The first tab is not known at once.
        let deadline = Instant::now() + ANSWER_TIME;
        while running.tabs.is_empty() && Instant::now() < deadline {
            self.find_tabs(&mut running).await?;
            tokio::time::sleep(POLL).await;
        }
        Ok(running)
    }

    /// Finds new tabs, and forgets those that are closed.
    async fn find_tabs(&self, running: &mut Running) -> Result<(), String> {
        let pages = soon(running.connection.pages()).await?;
        running
            .tabs
            .retain(|id, _| pages.iter().any(|page| page.target_id() == id));
        for page in pages {
            let id = page.target_id().clone();
            if let Entry::Vacant(entry) = running.tabs.entry(id) {
                entry.insert(Tab::watch(page).await?);
            }
        }
        let mut state = self.state();
        state
            .tabs
            .retain(|(_, id, _)| running.tabs.contains_key(id));
        state
            .elements
            .retain(|_, (id, _)| running.tabs.contains_key(id));
        for id in running.tabs.keys() {
            if !state.tabs.iter().any(|(_, other, _)| other == id) {
                state.last_tab += 1;
                let number = state.last_tab;
                state.tabs.push((number, id.clone(), "about:blank".into()));
            }
        }
        if !state
            .current
            .as_ref()
            .is_some_and(|id| running.tabs.contains_key(id))
        {
            state.current = state.tabs.last().map(|(_, id, _)| id.clone());
        }
        Ok(())
    }

    fn tab(&self, running: &Running, number: Option<u32>) -> Result<Tab, String> {
        let id = self.state().tab(number)?.1.clone();
        let tab = running.tabs.get(&id).ok_or("This tab was closed.")?;
        Ok(tab.clone())
    }

    async fn open(
        &self,
        running: &mut Running,
        address: &str,
        new_tab: bool,
    ) -> Result<Tab, String> {
        self.allow_local(running.port, address)?;
        self.find_tabs(running).await?;
        let tab = if new_tab || running.tabs.is_empty() {
            let page = soon(
                running
                    .connection
                    .new_page(CreateTargetParams::new("about:blank")),
            )
            .await?;
            let id = page.target_id().clone();
            self.find_tabs(running).await?;
            running
                .tabs
                .get(&id)
                .ok_or("The new tab was closed.")?
                .clone()
        } else {
            self.tab(running, None)?
        };
        self.state().current = Some(tab.page.target_id().clone());
        let _ = soon(tab.page.bring_to_front()).await;
        tab.navigate(address).await?;
        Ok(tab)
    }

    /// Remembers that the user has allowed this address, if it is a local one.
    fn allow_local(&self, port: u16, address: &str) -> Result<(), String> {
        if !is_local_address(address) {
            return Ok(());
        }
        let host = host(address);
        if host.ends_with(&format!(":{port}")) {
            return Err("Not allowed: this address controls the browser.".into());
        }
        self.state().local.insert(host);
        Ok(())
    }

    async fn act(
        &self,
        running: &Running,
        element: &Element,
        act: &Act,
        call: &Browse,
    ) -> Result<Tab, String> {
        let (Browse::Click { element: number }
        | Browse::Type {
            element: number, ..
        }
        | Browse::Choose {
            element: number, ..
        }
        | Browse::Enter { element: number }) = call
        else {
            return Err("the approval was for something else".into());
        };
        let id = match self.state().elements.get(number) {
            Some((id, _)) => id.clone(),
            None => return Err("There is no such element. Use `read_page` first.".into()),
        };
        let tab = running.tabs.get(&id).ok_or("This tab was closed.")?.clone();
        self.state().current = Some(id);
        // The page in the background would not get the input.
        let _ = soon(tab.page.bring_to_front()).await;
        // What was allowed, not what is remembered now.
        let expected = [json!(number), json!(element)];
        let ask = |name: &'static str, last: Value| {
            let arguments = [expected.as_slice(), &[last]].concat();
            let tab = &tab;
            async move { tab.ask::<Answer>(name, &arguments).await?.ok() }
        };
        match (act, call) {
            (Act::Click, Browse::Click { .. }) => {
                if let Some(link) = &element.link {
                    self.allow_local(running.port, link)?;
                }
                let place = ask("place", json!(true)).await?;
                tab.mouse(DispatchMouseEventType::MouseMoved, &place)
                    .await?;
                // The page can react to the pointer, so look again.
                let place = ask("place", json!(false)).await?;
                tab.mouse(DispatchMouseEventType::MousePressed, &place)
                    .await?;
                tab.mouse(DispatchMouseEventType::MouseReleased, &place)
                    .await?;
            }
            (Act::Type { .. }, Browse::Type { text, .. }) => {
                if ask("type", json!(text)).await?.insert {
                    soon(tab.page.execute(InsertTextParams::new(text))).await?;
                }
            }
            (Act::Choose(option), Browse::Choose { .. }) => {
                ask("choose", json!(option)).await?;
            }
            (Act::Enter, Browse::Enter { .. }) => {
                ask("focus", json!(false)).await?;
                tab.enter().await?;
            }
            _ => return Err("the approval was for something else".into()),
        }
        Ok(tab)
    }

    /// Reads a page for the model, and remembers what is on it. If the element
    /// `used` is on it, the text starts near that. Also returns whether the
    /// text shows what came of using it.
    async fn read(
        &self,
        port: u16,
        tab: &Tab,
        from_line: usize,
        longest: usize,
        used: Option<u32>,
    ) -> Result<(String, bool), String> {
        let first = self.state().next_element.max(1);
        let id = tab.page.target_id().clone();
        let reading: Reading = tab.ask("read", &[json!(first)]).await?;
        let address = &reading.page;
        if address.starts_with("chrome-error:") {
            // The browser's own page about it, whose text can be in any language.
            return Err(format!(
                "The page could not be opened. {}",
                reading.lines.join(" ")
            ));
        }
        let web = address.starts_with("http://") || address.starts_with("https://");
        let refusal = if !web && address != "about:blank" {
            Some("Not allowed: the page led to something that is not a web page.")
        } else if web
            && is_local_address(address)
            && (host(address).ends_with(&format!(":{port}"))
                || !self.state().local.contains(&host(address)))
        {
            Some(
                "Not shown: the page led to an address on this computer or the local network. \
                 Open that address by itself, so that the user can decide.",
            )
        } else {
            None
        };
        if let Some(refusal) = refusal {
            let _ = tab.navigate("about:blank").await;
            return Err(format!("{refusal} The address was {address}."));
        }

        let mut state = self.state();
        state.next_element = reading.next;
        state.current = Some(id.clone());
        state.elements.retain(|_, (other, _)| *other != id);
        for (number, element) in reading.elements {
            state.elements.insert(number, (id.clone(), element));
        }
        if let Some(entry) = state.tabs.iter_mut().find(|(_, other, _)| *other == id) {
            entry.2.clone_from(address);
        }
        let mut text = String::new();
        for news in tab.watched().news.drain(..) {
            let _ = writeln!(
                text,
                "(The page showed the message {news:?}. handfast closed it without agreeing.)"
            );
        }
        for (number, other, place) in &state.tabs {
            if *other == id {
                let _ = writeln!(text, "Tab {number}: {:?} at {place}", reading.title);
            } else {
                let _ = writeln!(text, "(also open: tab {number} at {place})");
            }
        }
        let Some(used) = used else {
            text.push_str(&lines(&reading.lines, from_line, longest));
            return Ok((text, true));
        };
        let mark = format!("[{used} ");
        let line = reading.lines.iter().position(|line| line.contains(&mark));
        // From the start if that shows it as well.
        let whole = lines(&reading.lines, 1, longest);
        if whole.contains(&mark) || line.is_none() {
            text.push_str(&whole);
            // Without the element, this is another page, or a part of this one
            // is gone. The model has to look for itself if this is cut off.
            return Ok((text, line.is_some() || !whole.contains(CUT_OFF)));
        }
        let start = line.map_or(1, |line| line.saturating_sub(LINES_BEFORE) + 1);
        let _ = writeln!(text, "[... {} lines before this ...]", start - 1);
        let part = lines(&reading.lines, start, longest);
        let shown = part.contains(&mark);
        text.push_str(&part);
        Ok((text, shown))
    }
}

/// The lines from `first`, counted from 1, up to about `longest` bytes.
fn lines(all: &[String], first: usize, longest: usize) -> String {
    if all.is_empty() {
        return "The page shows no text.".into();
    }
    let mut text = String::new();
    let first = first.max(1);
    for (index, line) in all.iter().enumerate().skip(first - 1) {
        let mut end = line.len().min(LONGEST_LINE);
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        if !text.is_empty() && text.len() + end > longest {
            let _ = write!(
                text,
                "[... {} {CUT_OFF} with `from_line` {} ...]",
                all.len() - index,
                index + 1
            );
            return text;
        }
        text.push_str(&line[..end]);
        text.push_str(if end < line.len() { "…\n" } else { "\n" });
    }
    if text.is_empty() {
        return format!("The page has only {} lines.", all.len());
    }
    text
}

/// The host and port of an address.
fn host(address: &str) -> String {
    url::Url::parse(address)
        .ok()
        .and_then(|url| {
            let port = url.port_or_known_default()?;
            Some(format!("{}:{port}", url.host_str()?))
        })
        .unwrap_or_default()
}

/// The answer of the browser, if it comes in time.
async fn soon<T>(work: impl Future<Output = chromiumoxide::Result<T>>) -> Result<T, String> {
    match tokio::time::timeout(ANSWER_TIME, work).await {
        Ok(result) => result.map_err(|error| format!("The browser reported: {error}")),
        Err(_) => Err("The browser did not answer in time.".into()),
    }
}

impl Tab {
    /// Follows what the page does by itself.
    async fn watch(page: Page) -> Result<Self, String> {
        let mut dialogs = soon(page.event_listener::<EventJavascriptDialogOpening>()).await?;
        let mut asked = soon(page.event_listener::<EventFrameRequestedNavigation>()).await?;
        let mut started = soon(page.event_listener::<EventFrameStartedLoading>()).await?;
        let mut stopped = soon(page.event_listener::<EventFrameStoppedLoading>()).await?;
        let tab = Self {
            page,
            watched: Arc::default(),
        };
        let watching = tab.clone();
        // Ends when the tab or the browser is closed.
        tokio::spawn(async move {
            let main = soon(watching.page.mainframe()).await.ok().flatten();
            let is_main = |frame: &FrameId| main.is_none() || main.as_ref() == Some(frame);
            loop {
                tokio::select! {
                    biased;
                    Some(event) = asked.next() => {
                        if is_main(&event.frame_id) {
                            watching.watched().loading = true;
                        }
                    }
                    Some(event) = started.next() => {
                        if is_main(&event.frame_id) {
                            watching.watched().loading = true;
                        }
                    }
                    Some(event) = stopped.next() => {
                        if is_main(&event.frame_id) {
                            let mut watched = watching.watched();
                            watched.loading = false;
                            watched.loaded += 1;
                        }
                    }
                    Some(event) = dialogs.next() => {
                        // Leaving a page is what was asked for. Everything else
                        // is answered with no, because nobody has allowed it.
                        let leaving = event.r#type == DialogType::Beforeunload;
                        if !leaving {
                            note(&mut watching.watched().news, &event.message);
                        }
                        let answer = HandleJavaScriptDialogParams::new(leaving);
                        let _ = soon(watching.page.execute(answer)).await;
                    }
                    else => break,
                }
            }
        });
        Ok(tab)
    }

    fn watched(&self) -> MutexGuard<'_, Watched> {
        self.watched.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Calls a function of `page.js` in its own world.
    async fn ask<T: DeserializeOwned>(&self, name: &str, arguments: &[Value]) -> Result<T, String> {
        let arguments: Vec<String> = arguments.iter().map(Value::to_string).collect();
        let call = format!(
            "{SCRIPT}\nglobalThis.handfast.{name}({})",
            arguments.join(",")
        );
        let frame = soon(self.page.mainframe())
            .await?
            .ok_or("The page is not ready.")?;
        let world = CreateIsolatedWorldParams::builder()
            .frame_id(frame)
            .world_name("handfast")
            .build()?;
        let world = soon(self.page.execute(world)).await?.result;
        let evaluate = EvaluateParams::builder()
            .expression(call)
            .context_id(world.execution_context_id)
            .return_by_value(true)
            .await_promise(true)
            .build()?;
        let answer = soon(self.page.execute(evaluate)).await?.result;
        if let Some(error) = answer.exception_details {
            let what = error.exception.and_then(|exception| exception.description);
            return Err(format!(
                "The page could not be used: {}",
                what.unwrap_or(error.text)
            ));
        }
        serde_json::from_value(answer.result.value.unwrap_or_default())
            .map_err(|error| format!("The page could not be read: {error}"))
    }

    async fn navigate(&self, address: &str) -> Result<(), String> {
        let before = self.watched().loaded;
        let loaded = async {
            while self.watched().loaded == before {
                tokio::time::sleep(POLL).await;
            }
        };
        // This only returns seconds after the page has loaded.
        let going = self.page.execute(NavigateParams::new(address));
        let answer = tokio::select! {
            answer = going => answer,
            () = loaded => return Ok(()),
            () = tokio::time::sleep(LOAD_TIME) => return Ok(()),
        };
        match answer {
            Ok(answer) => match &answer.result.error_text {
                // A download ends like this. It is reported with the page.
                Some(error) if error != "net::ERR_ABORTED" => {
                    Err(format!("The page could not be opened: {error}."))
                }
                _ => Ok(()),
            },
            Err(CdpError::Timeout) => Ok(()),
            Err(error) => Err(format!("The page could not be opened: {error}.")),
        }
    }

    async fn back(&self) -> Result<(), String> {
        let history = soon(self.page.execute(GetNavigationHistoryParams::default()))
            .await?
            .result;
        let last = usize::try_from(history.current_index)
            .ok()
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| history.entries.get(index))
            .filter(|entry| entry.url != "about:blank")
            .ok_or("There is no page before this one.")?;
        self.watched().loading = true;
        soon(
            self.page
                .execute(NavigateToHistoryEntryParams::new(last.id)),
        )
        .await?;
        Ok(())
    }

    async fn mouse(&self, what: DispatchMouseEventType, place: &Answer) -> Result<(), String> {
        let mut event = DispatchMouseEventParams::new(what.clone(), place.x, place.y);
        if what != DispatchMouseEventType::MouseMoved {
            event.button = Some(MouseButton::Left);
            event.click_count = Some(1);
        }
        soon(self.page.execute(event)).await?;
        Ok(())
    }

    async fn enter(&self) -> Result<(), String> {
        for what in [DispatchKeyEventType::KeyDown, DispatchKeyEventType::KeyUp] {
            let mut event = DispatchKeyEventParams::new(what.clone());
            event.key = Some("Enter".into());
            event.code = Some("Enter".into());
            event.windows_virtual_key_code = Some(13);
            if what == DispatchKeyEventType::KeyDown {
                event.text = Some("\r".into());
            }
            soon(self.page.execute(event)).await?;
        }
        Ok(())
    }

    /// Waits until the page is loaded and quiet, or until that takes too long.
    async fn settle(&self) {
        let deadline = Instant::now() + LOAD_TIME;
        tokio::time::sleep(REACTION_TIME).await;
        while Instant::now() < deadline {
            if !self.watched().loading {
                // This fails if the page is left in this moment.
                let state = self
                    .ask::<String>("settle", &[json!(QUIET), json!(LONGEST_UNREST)])
                    .await;
                if state.is_ok_and(|state| state != "loading") && !self.watched().loading {
                    return;
                }
            }
            tokio::time::sleep(POLL).await;
        }
    }
}

/// Looks for a browser that speaks the DevTools protocol.
fn find_browser() -> Option<PathBuf> {
    let places: Vec<PathBuf> = if cfg!(windows) {
        let programs = [
            "Google/Chrome/Application/chrome.exe",
            "Microsoft/Edge/Application/msedge.exe",
            "BraveSoftware/Brave-Browser/Application/brave.exe",
            "Chromium/Application/chrome.exe",
        ];
        let folders: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .iter()
            .filter_map(std::env::var_os)
            .map(Into::into)
            .collect();
        programs
            .iter()
            .flat_map(|program| folders.iter().map(move |folder| folder.join(program)))
            .collect()
    } else if cfg!(target_os = "macos") {
        [
            "Google Chrome",
            "Chromium",
            "Microsoft Edge",
            "Brave Browser",
        ]
        .iter()
        .map(|name| format!("/Applications/{name}.app/Contents/MacOS/{name}").into())
        .collect()
    } else {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let folders: Vec<PathBuf> = std::env::split_paths(&path)
            .filter(|folder| folder.is_absolute())
            .collect();
        [
            "chromium",
            "chromium-browser",
            "google-chrome-stable",
            "google-chrome",
            "microsoft-edge-stable",
            "microsoft-edge",
            "brave-browser",
        ]
        .iter()
        .flat_map(|name| folders.iter().map(move |folder| folder.join(name)))
        .collect()
    };
    places.into_iter().find(|place| place.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_pages_come_in_parts() {
        let all: Vec<String> = (1..=5).map(|number| format!("line {number}")).collect();
        assert_eq!(lines(&all, 4, 100), "line 4\nline 5\n");
        let part = lines(&all, 1, 14);
        assert!(part.starts_with("line 1\nline 2\n[... 3 more"), "{part}");
        assert!(part.contains("`from_line` 3"), "{part}");
        assert!(lines(&all, 9, 100).contains("only 5"));
        let long = ["é".repeat(LONGEST_LINE)];
        assert!(lines(&long, 1, 100).ends_with("…\n"));
    }

    #[test]
    fn hosts_have_their_port() {
        assert_eq!(host("http://localhost/a"), "localhost:80");
        assert_eq!(host("http://127.1:81"), "127.0.0.1:81");
    }
}
