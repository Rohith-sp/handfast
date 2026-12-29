//! Follows whether the screen is locked. Desktops tell systemd's login service,
//! so this does not depend on which desktop is running.

use crate::{Error, Result};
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

/// Whether the screen is locked. Empty if the system does not report it.
#[derive(Clone, Default)]
pub struct LockState(Option<Arc<AtomicBool>>);

impl LockState {
    pub fn reported(&self) -> Result<bool> {
        self.0
            .as_ref()
            .map(|locked| locked.load(Ordering::SeqCst))
            .ok_or(Error::Missing("the state of the lock screen"))
    }

    /// Fails while the screen is locked.
    pub fn check(&self) -> Result<()> {
        if matches!(self.reported(), Ok(true)) {
            Err(Error::Locked)
        } else {
            Ok(())
        }
    }

    pub fn assume_locked(&self) {
        if let Some(locked) = &self.0 {
            locked.store(true, Ordering::SeqCst);
        }
    }
}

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

    pub fn state(&self) -> LockState {
        LockState(Some(self.locked.clone()))
    }

    /// Like [`Self::changed`], but waits forever if there is nothing to watch.
    pub async fn next(watch: &mut Option<Self>) -> Option<bool> {
        match watch {
            Some(watch) => watch.changed().await,
            None => std::future::pending().await,
        }
    }

    /// Waits for the screen to be locked or unlocked and records it. `None`
    /// means the login service can no longer be followed.
    async fn changed(&mut self) -> Option<bool> {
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
