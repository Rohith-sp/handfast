//! Reads the controls of apps and invokes their actions over AT-SPI, the Linux
//! accessibility protocol. Positions are left out because on Wayland apps
//! report them relative to their own window.

use super::system;
use crate::{Control, Controls, Error, Result, Window};
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, sync::Mutex};
use zbus::{Connection, OwnedObjectPath, OwnedVariant, Variant, connection, fdo};

const REGISTRY: &str = "org.a11y.atspi.Registry";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const NULL: &str = "/org/a11y/atspi/null";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const ACTION: &str = "org.a11y.atspi.Action";
const TEXT: &str = "org.a11y.atspi.Text";
const VALUE: &str = "org.a11y.atspi.Value";
const STATUS: &str = "org.a11y.Status";

/// For one call to one app.
const CALL_TIMEOUT: Duration = Duration::from_secs(1);
/// How long an app gets to appear after accessibility is turned on.
const APPEAR_TIMEOUT: Duration = Duration::from_secs(3);
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONTROLS: usize = 2000;
const MAX_TEXT: i32 = 2000;

const PASSWORD_ROLE: u32 = 40;
const CHECKED: u32 = 4;
const ENABLED: u32 = 8;
const FOCUSED: u32 = 12;
const SHOWING: u32 = 25;
const CHECKABLE: u32 = 41;

/// An app's name on the accessibility bus, and an object inside that app.
type Node = (String, OwnedObjectPath);

/// Cheap to clone. Its work runs on the portal thread's runtime.
#[derive(Clone)]
pub struct Accessibility {
    runtime: Handle,
    access: Arc<Mutex<Access>>,
}

enum Access {
    Unused,
    Open {
        bus: Bus,
        /// The session bus, if accessibility was off and handfast turned it on.
        turned_on: Option<Bus>,
    },
    Closed,
}

impl Accessibility {
    /// Must be called on the runtime that will run the requests.
    pub fn new() -> Self {
        Self {
            runtime: Handle::current(),
            access: Arc::new(Mutex::new(Access::Unused)),
        }
    }

    /// Reads the window with this `id` from the list of `open` windows.
    pub fn controls(&self, mut open: Vec<Window>, id: &str) -> Result<Controls> {
        let index = open.iter().position(|open| open.id == id);
        let window = open.swap_remove(index.ok_or(Error::Missing("that window"))?);
        // The titles of the app's other windows.
        open.retain(|other| other.pid == window.pid);
        let others: Vec<_> = open.into_iter().map(|other| other.title).collect();
        let this = self.clone();
        self.run(async move {
            let bus = this.open().await?;
            let top = bus.find_window(&window, &others).await?;
            Ok(bus.read(top).await)
        })
    }

    pub fn invoke(&self, control: &str, action: &str) -> Result<()> {
        let node = parse_id(control).ok_or(Error::Missing("that control"))?;
        let this = self.clone();
        let action = action.to_owned();
        self.run(async move { this.open().await?.invoke(&node, &action).await })
    }

    /// Turns accessibility off again if handfast turned it on. Later requests
    /// fail, so none can turn it back on.
    pub async fn close_in_time(&self) {
        let _ = tokio::time::timeout(Duration::from_secs(8), self.close()).await;
    }

    async fn close(&self) {
        let access = std::mem::replace(&mut *self.access.lock().await, Access::Closed);
        if let Access::Open {
            turned_on: Some(session),
            ..
        } = access
        {
            // A screen reader started in the meantime still needs it.
            if let Ok(false) = session.status("ScreenReaderEnabled").await {
                let _ = session.set_enabled(false).await;
            }
        }
    }

    fn run<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T>> + Send + 'static,
    ) -> Result<T> {
        let (done, result) = mpsc::channel();
        self.runtime.spawn(async move {
            let _ = done.send(work.await);
        });
        // If the portal thread has ended, the task is dropped or never runs.
        result
            .recv_timeout(Duration::from_secs(20))
            .map_err(|_| Error::SessionClosed)?
    }

    /// Connects on first use, and turns accessibility on if it is off.
    async fn open(&self) -> Result<Bus> {
        let mut access = self.access.lock().await;
        match &*access {
            Access::Open { bus, .. } => return Ok(bus.clone()),
            Access::Closed => return Err(Error::SessionClosed),
            Access::Unused => {}
        }
        let failed = |error| system("could not reach the accessibility service", error);
        let session = Bus::connect(connection::Builder::session())
            .await
            .map_err(failed)?;
        let address: String = session
            .call(
                "org.a11y.Bus",
                "/org/a11y/bus",
                "org.a11y.Bus",
                "GetAddress",
                &(),
            )
            .await
            .map_err(failed)?;
        let bus = Bus::connect(connection::Builder::address(address.as_str()))
            .await
            .map_err(failed)?;
        let enabled = session.status("IsEnabled").await.map_err(failed)?;
        // Recorded before the change, so a late answer cannot leave it on.
        *access = Access::Open {
            bus: bus.clone(),
            turned_on: (!enabled).then(|| session.clone()),
        };
        if !enabled {
            session.set_enabled(true).await.map_err(failed)?;
        }
        Ok(bus)
    }
}

#[derive(Clone)]
struct Bus(Connection);

impl Bus {
    async fn connect(builder: connection::Builder<'_>) -> zbus::Result<Self> {
        builder.method_timeout(CALL_TIMEOUT).build().await.map(Self)
    }

    async fn call<B, R>(
        &self,
        service: &str,
        path: &str,
        interface: &str,
        method: &str,
        body: &B,
    ) -> zbus::Result<R>
    where
        B: serde::Serialize + zbus::DynamicType,
        R: serde::de::DeserializeOwned + zbus::Type,
    {
        self.0
            .call_method(Some(service), path, Some(interface), method, body)
            .await?
            .body()
            .deserialize()
    }

    async fn status(&self, property: &str) -> zbus::Result<bool> {
        self.property("org.a11y.Bus", "/org/a11y/bus", STATUS, property)
            .await
    }

    async fn set_enabled(&self, enabled: bool) -> zbus::Result<()> {
        self.0
            .call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.freedesktop.DBus.Properties"),
                "Set",
                &(STATUS, "IsEnabled", Variant::from(enabled)),
            )
            .await
            .map(drop)
    }

    /// Reads one property. Qt does not answer requests for all of them.
    async fn property<T>(
        &self,
        service: &str,
        path: &str,
        interface: &str,
        name: &str,
    ) -> zbus::Result<T>
    where
        T: TryFrom<OwnedVariant>,
    {
        let value: OwnedVariant = self
            .call(
                service,
                path,
                "org.freedesktop.DBus.Properties",
                "Get",
                &(interface, name),
            )
            .await?;
        T::try_from(value).map_err(|_| zbus::Error::IncorrectType)
    }

    async fn ask<B, R>(
        &self,
        node: &Node,
        interface: &str,
        method: &str,
        body: &B,
    ) -> zbus::Result<R>
    where
        B: serde::Serialize + zbus::DynamicType,
        R: serde::de::DeserializeOwned + zbus::Type,
    {
        self.call(&node.0, node.1.as_str(), interface, method, body)
            .await
    }

    async fn get<T>(&self, node: &Node, interface: &str, name: &str) -> zbus::Result<T>
    where
        T: TryFrom<OwnedVariant>,
    {
        self.property(&node.0, node.1.as_str(), interface, name)
            .await
    }

    async fn children(&self, node: &Node) -> zbus::Result<Vec<Node>> {
        let mut children: Vec<Node> = self.ask(node, ACCESSIBLE, "GetChildren", &()).await?;
        children.retain(|(app, path)| !app.is_empty() && path.as_str() != NULL);
        Ok(children)
    }

    async fn has_state(&self, node: &Node, state: u32) -> bool {
        let states: zbus::Result<Vec<u32>> = self.ask(node, ACCESSIBLE, "GetState", &()).await;
        states.is_ok_and(|states| has(&states, state))
    }

    async fn find_window(&self, window: &Window, others: &[String]) -> Result<Node> {
        let pid = window.pid.ok_or(Error::Missing("the app of that window"))?;
        let deadline = Instant::now() + APPEAR_TIMEOUT;
        loop {
            let open = self
                .top_levels(pid)
                .await
                .map_err(|error| system("could not list accessible apps", error))?;
            let names: Vec<_> = open.iter().map(|(_, name)| name.as_str()).collect();
            if let Some(index) = pick(&names, &window.title, others) {
                return Ok(open[index].0.clone());
            }
            if Instant::now() > deadline {
                return Err(Error::Missing(if open.is_empty() {
                    "the controls of that window, because its app does not share them"
                } else {
                    "a way to tell which of the app's windows that is"
                }));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The visible windows of a process, with their names.
    async fn top_levels(&self, pid: u32) -> zbus::Result<Vec<(Node, String)>> {
        let registry = (REGISTRY.to_owned(), OwnedObjectPath::try_from(ROOT)?);
        let mut found = Vec::new();
        for app in self.children(&registry).await? {
            let owner: zbus::Result<u32> = self
                .call(
                    "org.freedesktop.DBus",
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "GetConnectionUnixProcessID",
                    &app.0,
                )
                .await;
            // Apps can close at any time, so failures only skip that app.
            if owner.is_ok_and(|owner| owner == pid) {
                for top in self.children(&app).await.unwrap_or_default() {
                    if self.has_state(&top, SHOWING).await {
                        let name = self.get(&top, ACCESSIBLE, "Name").await;
                        found.push((top, name.unwrap_or_default()));
                    }
                }
            }
        }
        Ok(found)
    }

    /// Reads the visible controls below `top` in the order the app gives them.
    async fn read(&self, top: Node) -> Controls {
        let deadline = Instant::now() + READ_TIMEOUT;
        let mut controls = Controls {
            items: Vec::new(),
            complete: true,
        };
        let mut waiting = vec![(top, 0)];
        while let Some((node, depth)) = waiting.pop() {
            if controls.items.len() == MAX_CONTROLS || Instant::now() > deadline {
                controls.complete = false;
                break;
            }
            match self.describe(&node, depth).await {
                Ok(Some((control, whole))) => {
                    controls.items.push(control);
                    controls.complete &= whole;
                }
                Ok(None) => continue,
                // It closed while being read, or its app is not answering.
                Err(_) => {
                    controls.complete = false;
                    continue;
                }
            }
            match self.children(&node).await {
                Ok(children) => {
                    waiting.extend(children.into_iter().rev().map(|child| (child, depth + 1)))
                }
                Err(_) => controls.complete = false,
            }
        }
        controls
    }

    /// `None` for a control that is not visible. The flag is false when
    /// something about it is left out.
    async fn describe(&self, node: &Node, depth: usize) -> zbus::Result<Option<(Control, bool)>> {
        let states: Vec<u32> = self.ask(node, ACCESSIBLE, "GetState", &()).await?;
        if !has(&states, SHOWING) {
            return Ok(None);
        }
        let role: u32 = self.ask(node, ACCESSIBLE, "GetRole", &()).await?;
        let role_name: String = self.ask(node, ACCESSIBLE, "GetRoleName", &()).await?;
        let interfaces: Vec<String> = self.ask(node, ACCESSIBLE, "GetInterfaces", &()).await?;
        let offers = |wanted: &str| interfaces.iter().any(|name| name == wanted);
        let name: String = self.get(node, ACCESSIBLE, "Name").await.unwrap_or_default();

        // Toolkits can name a password box "text", so only the number counts.
        let password = role == PASSWORD_ROLE;
        // A failed detail leaves a gap, but keeps the control and its children.
        let mut whole = true;
        let value = if password {
            None
        } else if offers(TEXT) {
            self.text(node).await.map(|(text, all)| {
                whole = all;
                text
            })
        } else if offers(VALUE) {
            let value: zbus::Result<f64> = self.get(node, VALUE, "CurrentValue").await;
            value.map(|value| value.to_string()).ok()
        } else {
            None
        };
        whole &= password || value.is_some() || !(offers(TEXT) || offers(VALUE));
        let actions = if offers(ACTION) {
            self.actions(node).await.unwrap_or_else(|_| {
                whole = false;
                Vec::new()
            })
        } else {
            Vec::new()
        };
        let control = Control {
            id: format!("{}{}", node.0, node.1.as_str()),
            depth,
            role: if password {
                "password text".into()
            } else {
                role_name
            },
            name,
            value,
            enabled: has(&states, ENABLED),
            focused: has(&states, FOCUSED),
            checked: (has(&states, CHECKABLE) || has(&states, CHECKED))
                .then(|| has(&states, CHECKED)),
            actions: actions
                .into_iter()
                .filter(|name| !name.is_empty())
                .collect(),
        };
        Ok(Some((control, whole)))
    }

    /// Up to `MAX_TEXT` characters, and whether that is all of them.
    async fn text(&self, node: &Node) -> Option<(String, bool)> {
        let length: i32 = self.get(node, TEXT, "CharacterCount").await.ok()?;
        let range = (0, length.min(MAX_TEXT));
        let text = self.ask(node, TEXT, "GetText", &range).await.ok()?;
        Some((text, length <= MAX_TEXT))
    }

    async fn actions(&self, node: &Node) -> zbus::Result<Vec<String>> {
        let actions: Vec<(String, String, String)> =
            self.ask(node, ACTION, "GetActions", &()).await?;
        Ok(actions.into_iter().map(|(name, ..)| name).collect())
    }

    async fn invoke(&self, node: &Node, action: &str) -> Result<()> {
        let actions = self.actions(node).await.map_err(|error| match error {
            zbus::Error::FDO(error)
                if matches!(
                    *error,
                    fdo::Error::UnknownObject(_)
                        | fdo::Error::UnknownInterface(_)
                        | fdo::Error::UnknownMethod(_)
                        | fdo::Error::ServiceUnknown(_)
                        | fdo::Error::NameHasNoOwner(_)
                ) =>
            {
                Error::Missing("that control")
            }
            error => system("could not read the control's actions", error),
        })?;
        let index = actions
            .iter()
            .position(|name| !name.is_empty() && name == action)
            .and_then(|index| i32::try_from(index).ok())
            .ok_or(Error::Missing("that action for this control"))?;
        // An app can act and still answer late or not at all, for example while
        // it shows a dialog. Trying again could do the action twice.
        let accepted: bool = self
            .ask(node, ACTION, "DoAction", &index)
            .await
            .map_err(|error| system("the action may or may not have happened", error))?;
        if accepted {
            Ok(())
        } else {
            Err(system("the app refused the action", action))
        }
    }
}

fn has(states: &[u32], state: u32) -> bool {
    states
        .get(state as usize / 32)
        .is_some_and(|word| word & (1 << (state % 32)) != 0)
}

/// Splits an id such as `:1.11/org/a11y/atspi/accessible/5`. Only the names
/// that the bus gives out are allowed, because those are never reused.
fn parse_id(id: &str) -> Option<Node> {
    let (app, path) = id.split_at(id.find('/')?);
    let path = OwnedObjectPath::try_from(path).ok()?;
    app.starts_with(':').then(|| (app.to_owned(), path))
}

/// Finds the window called `title` among an app's accessible window names, or
/// nothing when that would be a guess. `others` are the titles of the app's
/// other windows.
fn pick(names: &[&str], title: &str, others: &[String]) -> Option<usize> {
    // KDE apps can leave a double space where the "modified" mark would go.
    let tidy = |name: &str| name.split_whitespace().collect::<Vec<_>>().join(" ");
    // The desktop can add to a title, such as the app's name or a number.
    let extends = |title: &str, name: &str| {
        !name.is_empty()
            && title
                .strip_prefix(name)
                .is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
    };
    let title = tidy(title);
    let names: Vec<_> = names.iter().map(|name| tidy(name)).collect();
    let tests: [&dyn Fn(&str) -> bool; 2] = [&|name| name == title, &|name| extends(&title, name)];
    for test in tests {
        let mut matches = (0..names.len()).filter(|index| test(&names[*index]));
        if let Some(index) = matches.next() {
            // While the app has not shared every window, this name could
            // belong to one of the others.
            let doubtful = names.len() <= others.len()
                && others
                    .iter()
                    .any(|other| extends(&tidy(other), &names[index]));
            return (matches.next().is_none() && !doubtful).then_some(index);
        }
    }
    (others.is_empty() && names.len() == 1).then_some(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_window_only_when_it_is_certain() {
        let pick = |names: &[&str], title: &str, others: &[&str]| {
            let others: Vec<_> = others.iter().map(ToString::to_string).collect();
            super::pick(names, title, &others)
        };
        assert_eq!(pick(&["a", "a – Editor"], "a – Editor", &["a"]), Some(1));
        assert_eq!(pick(&["b", "a"], "a – Editor", &["b"]), Some(1));
        assert_eq!(pick(&["b", "a  — KWrite"], "a — KWrite", &["b"]), Some(1));
        assert_eq!(pick(&["b"], "a", &[]), Some(0));
        assert_eq!(pick(&["b"], "a", &["b"]), None);
        assert_eq!(pick(&["", "b"], "a", &[]), None);
        // Two windows with one name, whether or not the app has shared both.
        assert_eq!(pick(&["a", "a"], "a", &["a <2>"]), None);
        assert_eq!(pick(&["a"], "a", &["a <2>"]), None);
        assert_eq!(pick(&["a"], "a <2>", &["a"]), None);
        let (one, ten) = ("Document 1", "Document 10");
        assert_eq!(pick(&[one, ten], "Document 10 – Editor", &[one]), Some(1));
        assert_eq!(pick(&[one], "Document 10 – Editor", &[one]), None);
    }

    #[test]
    fn rejects_ids_that_are_not_controls() {
        assert!(parse_id(":1.11/org/a11y/atspi/accessible/5").is_some());
        for id in ["", ":1.11", "org.a11y.Bus/org/a11y/bus", ":1.11/bad path"] {
            assert!(parse_id(id).is_none(), "{id}");
        }
    }

    #[test]
    fn reads_states_from_both_words() {
        // A checkable, unchecked Qt check box.
        let states = [1124075776, 512];
        assert!(has(&states, SHOWING) && has(&states, ENABLED) && has(&states, CHECKABLE));
        assert!(!has(&states, CHECKED) && !has(&states, 200));
    }
}
