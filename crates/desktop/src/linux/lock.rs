//! Follows whether the screen is locked. Desktops tell systemd's login service,
//! so this does not depend on which desktop is running.

use futures_util::StreamExt;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use zbus::{MatchRule, MessageStream, OwnedObjectPath, OwnedVariant, connection, message::Type};

const SERVICE: &str = "org.freedesktop.login1";
const SESSION: &str = "org.freedesktop.login1.Session";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const HINT: &str = "LockedHint";

pub struct LockWatch {
    locked: Arc<AtomicBool>,
    changes: MessageStream,
}

impl LockWatch {
    pub async fn start() -> zbus::Result<Self> {
        let bus = connection::Builder::system()
            .method_timeout(Duration::from_secs(2))
            .build()
            .await?;
        // "auto" also finds the desktop session from a background service.
        let session: OwnedObjectPath = bus
            .call_method(
                Some(SERVICE),
                "/org/freedesktop/login1",
                Some("org.freedesktop.login1.Manager"),
                "GetSession",
                &"auto",
            )
            .await?
            .body()
            .deserialize()?;
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(SERVICE)
            .path(session.as_str())
            .interface(PROPERTIES)
            .member("PropertiesChanged")
            .build()?;
        // Listening starts before the first read, so no change is missed.
        let changes = MessageStream::for_match_rule(rule, &bus, None).await?;
        let now: OwnedVariant = bus
            .call_method(
                Some(SERVICE),
                session.as_str(),
                Some(PROPERTIES),
                "Get",
                &(SESSION, HINT),
            )
            .await?
            .body()
            .deserialize()?;
        let locked = bool::try_from(now).map_err(|_| zbus::Error::IncorrectType)?;
        Ok(Self {
            locked: Arc::new(AtomicBool::new(locked)),
            changes,
        })
    }

    pub fn state(&self) -> Arc<AtomicBool> {
        self.locked.clone()
    }

    /// Waits for the screen to be locked or unlocked and records it. `None`
    /// means the login service can no longer be followed.
    pub async fn changed(&mut self) -> Option<bool> {
        loop {
            let message = self.changes.next().await?.ok()?;
            let body = message.body();
            let changed: zbus::Result<(String, HashMap<String, OwnedVariant>, Vec<String>)> =
                body.deserialize();
            let Ok((_, mut values, _)) = changed else {
                continue;
            };
            if let Some(Ok(locked)) = values.remove(HINT).map(bool::try_from) {
                self.locked.store(locked, Ordering::SeqCst);
                return Some(locked);
            }
        }
    }
}
