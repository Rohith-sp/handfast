mod accessibility;
mod capture;
mod input;
mod kwin;
mod lock;
mod portal;

use crate::{Desktop, Error, Result};
use std::{path::Path, sync::Arc};

pub fn open(state_dir: &Path) -> Result<Arc<dyn Desktop>> {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return Err(Error::Unsupported("Linux without Wayland".into()));
    }
    Ok(Arc::new(portal::Portal::open(state_dir)?))
}

fn system(context: &'static str, error: impl std::fmt::Display) -> Error {
    Error::System {
        context,
        message: error.to_string(),
    }
}
