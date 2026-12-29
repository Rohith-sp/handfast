//! Window control on KDE. Wayland gives apps no way to manage other windows,
//! so each request runs a short script inside KWin, which sends its answer
//! back over D-Bus.

use super::system;
use crate::{Error, Rect, Result, Size, Window, WindowAction};
use serde::Deserialize;
use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Duration,
};
use tokio::{
    runtime::Handle,
    sync::{Mutex, mpsc as async_mpsc},
};
use zbus::{Connection, connection, message::Header};

const SERVICE: &str = "org.kde.KWin";
const TIMEOUT: Duration = Duration::from_secs(3);

/// Cheap to clone. Its work runs on the portal thread's runtime.
#[derive(Clone)]
pub struct Kwin {
    runtime: Handle,
    connection: Connection,
    /// Holding this lets one request run at a time.
    answers: Arc<Mutex<Answers>>,
    scripts: PathBuf,
}

struct Answers {
    receiver: async_mpsc::UnboundedReceiver<Answer>,
    count: u64,
}

struct Answer {
    sender: String,
    request: String,
    json: String,
}

struct AnswerService(async_mpsc::UnboundedSender<Answer>);

#[zbus::interface(name = "dev.handfast.Answer")]
impl AnswerService {
    fn reply(&self, #[zbus(header)] header: Header<'_>, request: String, json: String) {
        let sender = header.sender().map(ToString::to_string).unwrap_or_default();
        let _ = self.0.send(Answer {
            sender,
            request,
            json,
        });
    }
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    title: String,
    app: String,
    pid: i32,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    active: bool,
    minimized: bool,
}

impl Kwin {
    /// Must be called on the runtime that will run the requests.
    pub async fn connect() -> Result<Self> {
        let failed = |error| system("could not reach KWin", error);
        let (sender, receiver) = async_mpsc::unbounded_channel();
        let connection = connection::Builder::session()
            .serve_at("/", AnswerService(sender))
            .method_timeout(TIMEOUT)
            .build()
            .await
            .map_err(failed)?;
        // KWin has to read the script, and no other user may.
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or(Error::Missing("a runtime folder (XDG_RUNTIME_DIR)"))?;
        Ok(Self {
            runtime: Handle::current(),
            connection,
            answers: Arc::new(Mutex::new(Answers { receiver, count: 0 })),
            scripts: runtime_dir.into(),
        })
    }

    /// Windows from front to back.
    pub fn windows(&self) -> Result<Vec<Window>> {
        let json = self.run(
            "const active = workspace.activeWindow;
             answer(workspace.stackingOrder.filter(usable).reverse().map(w => ({
                 id: String(w.internalId), title: w.caption,
                 app: w.desktopFileName || w.resourceClass, pid: w.pid,
                 x: w.frameGeometry.x, y: w.frameGeometry.y,
                 width: w.frameGeometry.width, height: w.frameGeometry.height,
                 active: w === active, minimized: w.minimized })));"
                .into(),
        )?;
        let listed: Vec<Listed> = parse(&json)?;
        Ok(listed
            .into_iter()
            .map(|w| Window {
                id: w.id,
                title: w.title,
                app: w.app,
                pid: u32::try_from(w.pid).ok().filter(|pid| *pid > 0),
                area: Rect {
                    x: w.x.round() as i32,
                    y: w.y.round() as i32,
                    size: Size {
                        width: w.width.round() as u32,
                        height: w.height.round() as u32,
                    },
                },
                active: w.active,
                minimized: w.minimized,
            })
            .collect())
    }

    pub fn control(&self, id: &str, action: WindowAction) -> Result<()> {
        let action = match action {
            WindowAction::Focus => "w.minimized = false; workspace.activeWindow = w;".into(),
            WindowAction::Minimize => "w.minimized = true;".into(),
            WindowAction::Maximize => "w.minimized = false; w.setMaximize(true, true);".into(),
            WindowAction::Restore => "w.minimized = false; w.setMaximize(false, false);".into(),
            WindowAction::Close => "w.closeWindow();".into(),
            WindowAction::Move(area) => format!(
                "w.setMaximize(false, false);
                 w.frameGeometry = {{ x: {}, y: {}, width: {}, height: {} }};",
                area.x, area.y, area.size.width, area.size.height
            ),
        };
        // JSON quoting keeps an id from being read as script code.
        let id = serde_json::to_string(id).map_err(|e| system("invalid window id", e))?;
        let json = self.run(format!(
            "const w = workspace.stackingOrder.filter(usable)
                 .find(w => String(w.internalId) === {id});
             if (w) {{ {action} }}
             answer(Boolean(w));"
        ))?;
        if parse(&json)? {
            Ok(())
        } else {
            Err(Error::Missing("that window"))
        }
    }

    fn run(&self, script: String) -> Result<String> {
        let (done, result) = mpsc::channel();
        let kwin = self.clone();
        self.runtime.spawn(async move {
            let _ = done.send(kwin.request(&script).await);
        });
        // If the portal thread has ended, the task is dropped or never runs.
        result
            .recv_timeout(TIMEOUT * 2)
            .map_err(|_| Error::SessionClosed)?
    }

    async fn request(&self, body: &str) -> Result<String> {
        let failed = |error| system("KWin refused the request", error);
        let mut answers = self.answers.lock().await;
        answers.count += 1;
        let name = format!("handfast-{}-{}", std::process::id(), answers.count);
        let own_name = self
            .connection
            .unique_name()
            .ok_or(Error::SessionClosed)?
            .to_string();
        let script = format!(
            "const usable = w => !w.specialWindow && !w.deleted;
             const answer = value => callDBus('{own_name}', '/', 'dev.handfast.Answer',
                 'Reply', '{name}', JSON.stringify(value));
             {body}"
        );
        let file = ScriptFile::write(self.scripts.join(format!("{name}.js")), &script)
            .map_err(|error| system("could not write the KWin script", error))?;

        self.scripting("loadScript", &(file.0.to_string_lossy(), &name))
            .await
            .map_err(failed)?;
        let answer = async {
            // Starts every loaded script that is not already running. Calling
            // the script by number is unsafe because KWin can reuse numbers.
            self.scripting("start", &()).await.map_err(failed)?;
            let kwin = self
                .connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "GetNameOwner",
                    &SERVICE,
                )
                .await
                .map_err(failed)?;
            let kwin: String = kwin.body().deserialize().map_err(failed)?;
            tokio::time::timeout(TIMEOUT, async {
                loop {
                    let answer = answers.receiver.recv().await.ok_or(Error::SessionClosed)?;
                    if answer.sender == kwin && answer.request == name {
                        return Ok(answer.json);
                    }
                }
            })
            .await
            .map_err(|_| Error::Missing("an answer from KWin"))?
        }
        .await;
        let unloaded = self.scripting("unloadScript", &name).await.map_err(failed);
        let answer = answer?;
        unloaded?;
        Ok(answer)
    }

    async fn scripting<B>(&self, method: &str, body: &B) -> zbus::Result<()>
    where
        B: serde::Serialize + zbus::wire::DynamicType,
    {
        self.connection
            .call_method(
                Some(SERVICE),
                "/Scripting",
                Some("org.kde.kwin.Scripting"),
                method,
                body,
            )
            .await
            .map(drop)
    }
}

fn parse<T: serde::de::DeserializeOwned>(json: &str) -> Result<T> {
    serde_json::from_str(json).map_err(|error| system("KWin sent an unexpected answer", error))
}

/// Deletes the file when dropped.
struct ScriptFile(PathBuf);

impl ScriptFile {
    fn write(path: PathBuf, script: &str) -> std::io::Result<Self> {
        // A crashed process with the same id could have left one behind.
        let _ = fs::remove_file(&path);
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)?;
        let this = Self(path);
        file.write_all(script.as_bytes())?;
        Ok(this)
    }
}

impl Drop for ScriptFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(Path::new(&self.0));
    }
}
