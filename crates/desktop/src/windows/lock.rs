//! Whether the screen is locked, according to the session service.

use super::system;
use crate::{Error, Result};
use windows::{
    Win32::System::RemoteDesktop::{
        WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK, WTSFreeMemory,
        WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
    },
    core::PWSTR,
};

pub struct Lock {
    /// Whether Windows told the lock state when the session opened.
    known: bool,
}

impl Lock {
    pub fn new() -> Self {
        Self {
            known: query().is_ok(),
        }
    }

    pub fn reported(&self) -> Result<bool> {
        if self.known {
            query()
        } else {
            Err(Error::Missing("the state of the lock screen"))
        }
    }

    /// Fails while the screen is locked. If Windows stops telling, this assumes
    /// the worst.
    pub fn check(&self) -> Result<()> {
        if self.known && query().unwrap_or(true) {
            Err(Error::Locked)
        } else {
            Ok(())
        }
    }
}

fn query() -> Result<bool> {
    let mut buffer = PWSTR::null();
    let mut length = 0;
    // SAFETY: both pointers are to local variables that outlive the call.
    unsafe {
        WTSQuerySessionInformationW(
            None,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut length,
        )
    }
    .map_err(|error| system("could not read the lock state", error))?;
    let whole = !buffer.is_null() && length as usize >= size_of::<WTSINFOEXW>();
    let flags = whole.then(|| {
        // SAFETY: for this request the buffer holds a `WTSINFOEXW`, and its size
        // was just checked.
        let info = unsafe { buffer.0.cast::<WTSINFOEXW>().read_unaligned() };
        // SAFETY: the union has only this one member.
        let flags = unsafe { info.Data.WTSInfoExLevel1.SessionFlags };
        (info.Level == 1).then_some(flags)
    });
    // SAFETY: the service allocated the buffer and it is not used after this.
    unsafe { WTSFreeMemory(buffer.0.cast()) };
    match flags.flatten().map(|flags| flags as u32) {
        Some(WTS_SESSIONSTATE_LOCK) => Ok(true),
        Some(WTS_SESSIONSTATE_UNLOCK) => Ok(false),
        _ => Err(Error::Missing("the state of the lock screen")),
    }
}
