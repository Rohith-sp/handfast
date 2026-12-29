mod accessibility;
mod capture;
mod input;
mod kwin;
mod lock;
mod portal;
mod x11;

use crate::{Desktop, Error, Result};
use std::{path::Path, sync::Arc};

pub fn open(state_dir: &Path) -> Result<Arc<dyn Desktop>> {
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if set("WAYLAND_DISPLAY") {
        Ok(Arc::new(portal::Portal::open(state_dir)?))
    } else if set("DISPLAY") {
        Ok(Arc::new(x11::X11::open()?))
    } else {
        Err(Error::Unsupported(
            "Linux without a graphical session".into(),
        ))
    }
}

fn system(context: &'static str, error: impl std::fmt::Display) -> Error {
    Error::System {
        context,
        message: error.to_string(),
    }
}
