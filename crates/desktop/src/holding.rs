//! Keeps track of held keys and buttons, and never leaves one down when the
//! screen is locked.

use crate::{Error, Result, key::track};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread::JoinHandle,
    time::Duration,
};

/// How often to check for a lock while keys are held.
const LOCK_INTERVAL: Duration = Duration::from_millis(50);

/// What a system must offer.
pub trait System: Send + Sync + 'static {
    fn locked(&self) -> Result<bool>;
    /// Sends one key. `held` lists the keys that are down after it.
    fn press_key(&self, code: u32, pressed: bool, held: &[u32]) -> Result<()>;
    /// Sends one button. `keys` lists the keys that are down.
    fn press_button(&self, code: u32, pressed: bool, keys: &[u32]) -> Result<()>;
}

#[derive(Default)]
pub struct Held {
    /// Codes from [`crate::key::key_code`] in the order they were pressed.
    pub keys: Vec<u32>,
    pub buttons: Vec<u32>,
    /// The screen was locked while something was held. The system may ignore a
    /// release then, so everything is released again after the unlock.
    interrupted: bool,
}

pub struct Holding<S> {
    pub system: S,
    /// Whether the system told the lock state when the session opened.
    known: bool,
    held: Mutex<Held>,
}

impl<S: System> Holding<S> {
    pub fn new(system: S) -> Self {
        Self {
            known: system.locked().is_ok(),
            system,
            held: Mutex::default(),
        }
    }

    pub fn locked(&self) -> Result<bool> {
        if self.known {
            self.system.locked()
        } else {
            Err(Error::Missing("the state of the lock screen"))
        }
    }

    /// Fails while the screen is locked. If the system stops telling, this
    /// assumes the worst.
    pub fn check(&self) -> Result<()> {
        if self.known && self.system.locked().unwrap_or(true) {
            Err(Error::Locked)
        } else {
            Ok(())
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The held keys, for sending input while the screen is not locked.
    pub fn unlocked(&self) -> Result<MutexGuard<'_, Held>> {
        let mut held = self.held();
        self.check()?;
        // First, so that this cannot release a key that is pressed next.
        if held.interrupted {
            self.release(&mut held, false)?;
        }
        Ok(held)
    }

    /// Records a press before it is sent and a release after it was sent, so
    /// nothing that may be down is forgotten.
    pub fn key(&self, code: u32, pressed: bool) -> Result<()> {
        let mut held = self.unlocked()?;
        if pressed {
            track(&mut held.keys, code, true);
        }
        let mut after = held.keys.clone();
        track(&mut after, code, pressed);
        self.system.press_key(code, pressed, &after)?;
        held.keys = after;
        Ok(())
    }

    /// Like [`Self::key`].
    pub fn button(&self, code: u32, pressed: bool) -> Result<()> {
        let mut held = self.unlocked()?;
        if pressed {
            track(&mut held.buttons, code, true);
        }
        self.system.press_button(code, pressed, &held.keys)?;
        track(&mut held.buttons, code, pressed);
        Ok(())
    }

    /// Keeps what could not be released, so that a later call tries again.
    pub fn release_all(&self) -> Result<()> {
        let mut held = self.held();
        let locked = self.check().is_err();
        self.release(&mut held, locked)
    }

    /// Forgets only what was released while the screen was not locked.
    fn release(&self, held: &mut Held, locked: bool) -> Result<()> {
        let mut result = Ok(());
        let mut keys = held.keys.clone();
        while let Some(code) = keys.pop() {
            let released = self.system.press_key(code, false, &keys);
            if released.is_ok() && !locked {
                track(&mut held.keys, code, false);
            }
            result = result.and(released);
        }
        for code in held.buttons.clone().into_iter().rev() {
            let released = self.system.press_button(code, false, &held.keys);
            if released.is_ok() && !locked {
                track(&mut held.buttons, code, false);
            }
            result = result.and(released);
        }
        let empty = held.keys.is_empty() && held.buttons.is_empty();
        held.interrupted = !empty && (held.interrupted || locked);
        result
    }

    /// Releases everything when the screen is locked, and again after the
    /// unlock. Called repeatedly, so this goes on until it succeeds.
    fn release_if_locked(&self) {
        let mut held = self.held();
        if !held.keys.is_empty() || !held.buttons.is_empty() {
            let locked = self.check().is_err();
            if locked || held.interrupted {
                let _ = self.release(&mut held, locked);
            }
        }
    }
}

/// Releases held keys when the screen is locked. Dropping it releases them too.
pub struct Watcher<S: System> {
    holding: Arc<Holding<S>>,
    stop: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl<S: System> Watcher<S> {
    pub fn start(holding: Arc<Holding<S>>) -> Result<Self> {
        let (stop, stopped) = mpsc::channel();
        let watched = holding.clone();
        let thread = std::thread::Builder::new()
            .name("handfast-lock".into())
            .spawn(move || {
                while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(LOCK_INTERVAL)
                {
                    watched.release_if_locked();
                }
            })
            .map_err(|error| Error::System {
                context: "could not start the session thread",
                message: error.to_string(),
            })?;
        Ok(Self {
            holding,
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

impl<S: System> Drop for Watcher<S> {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = self.holding.release_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Ignores input while locked without saying so, like Windows may.
    #[derive(Default)]
    struct Fake {
        locked: AtomicBool,
        down: Mutex<Vec<u32>>,
    }

    impl System for Fake {
        fn locked(&self) -> Result<bool> {
            Ok(self.locked.load(Ordering::SeqCst))
        }
        fn press_key(&self, code: u32, pressed: bool, held: &[u32]) -> Result<()> {
            assert_eq!(held.contains(&code), pressed);
            if !self.locked()? {
                track(&mut self.down.lock().unwrap(), code, pressed);
            }
            Ok(())
        }
        fn press_button(&self, code: u32, pressed: bool, _: &[u32]) -> Result<()> {
            self.press_key(code + 1000, pressed, if pressed { &[1001] } else { &[] })
        }
    }

    impl Holding<Fake> {
        fn lock(&self, locked: bool) {
            self.system.locked.store(locked, Ordering::SeqCst);
        }
        fn down(&self) -> Vec<u32> {
            self.system.down.lock().unwrap().clone()
        }
    }

    #[test]
    fn keys_held_during_a_lock_are_released_after_it() {
        let holding = Holding::new(Fake::default());
        holding.key(29, true).unwrap();
        holding.button(1, true).unwrap();
        holding.release_if_locked();
        assert_eq!(holding.down(), [29, 1001], "not locked, so still held");

        holding.lock(true);
        assert!(holding.locked().unwrap());
        holding.release_if_locked();
        assert!(matches!(holding.key(30, true), Err(Error::Locked)));
        // Seems to work, but the system ignores it.
        holding.release_all().unwrap();
        assert_eq!(holding.down(), [29, 1001]);

        holding.lock(false);
        holding.release_if_locked();
        assert!(holding.down().is_empty());
    }

    #[test]
    fn a_key_pressed_after_the_unlock_stays_down() {
        let holding = Holding::new(Fake::default());
        holding.key(29, true).unwrap();
        holding.lock(true);
        holding.release_if_locked();
        holding.lock(false);
        holding.key(42, true).unwrap();
        holding.release_if_locked();
        assert_eq!(holding.down(), [42]);
    }

    #[test]
    fn dropping_the_watcher_releases_keys() {
        let holding = Arc::new(Holding::new(Fake::default()));
        let watcher = Watcher::start(holding.clone()).unwrap();
        holding.key(29, true).unwrap();
        drop(watcher);
        assert!(holding.down().is_empty());
    }
}
