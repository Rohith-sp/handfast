//! Which files the agent may read and change.

use crate::{Action, Assessment, Error, Level, Result, Risk, shell};
use std::{
    ffi::OsStr,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

/// Keys and password stores, below the user's folder. Always off limits.
const SECRETS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".password-store",
    ".aws",
    ".kube",
    ".netrc",
    ".git-credentials",
    ".config/gh",
    ".config/gcloud",
    ".config/keepassxc",
    ".config/Bitwarden",
    ".config/1Password",
    ".local/share/keyrings",
    ".local/share/kwalletd",
    ".mozilla",
    ".config/google-chrome",
    ".config/chromium",
    ".config/BraveSoftware",
    ".config/mozilla",
    "Library/Keychains",
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Firefox",
    "AppData/Local/Google/Chrome",
    "AppData/Roaming/Mozilla",
    "AppData/Roaming/Microsoft/Credentials",
    "AppData/Local/Microsoft/Credentials",
];

/// Files below the user's folder that decide what runs by itself. A change
/// there could get around these rules later.
const STARTUP: &[&str] = &[
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".bash_logout",
    ".profile",
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".gitconfig",
    ".local/bin",
    ".cargo",
    ".local/share/applications",
    ".local/share/dbus-1",
    ".config/autostart",
    ".config/systemd",
    ".config/environment.d",
    ".config/fish",
    ".config/git",
    ".config/plasma-workspace",
    "bin",
    "Library/LaunchAgents",
    "AppData/Roaming/Microsoft/Windows/Start Menu",
];

pub struct Places {
    pub home: PathBuf,
    secrets: Vec<PathBuf>,
    startup: Vec<PathBuf>,
}

impl Places {
    pub fn new(home: PathBuf, own: Vec<PathBuf>) -> Result<Self> {
        let home = resolve(&home)?;
        // Both the place itself and where a link there leads.
        let below = |names: &[&str]| -> Result<Vec<PathBuf>> {
            let mut paths: Vec<_> = names.iter().map(|name| home.join(name)).collect();
            for index in 0..paths.len() {
                paths.push(resolve(&paths[index])?);
            }
            Ok(paths)
        };
        let mut secrets = below(SECRETS)?;
        for path in own {
            secrets.push(resolve(&path)?);
        }
        Ok(Self {
            secrets,
            startup: below(STARTUP)?,
            home,
        })
    }

    /// The action with resolved paths, and what it would do.
    pub fn assess(&self, action: Action) -> Result<(Action, Assessment)> {
        Ok(match action {
            Action::Shell { command, directory } => {
                let directory = resolve(&directory)?;
                let found = shell::assess(&command, &directory, self).and(self.reading(&directory));
                (Action::Shell { command, directory }, found)
            }
            Action::ReadFile(path) => {
                let path = resolve(&path)?;
                let found = self.reading(&path);
                (Action::ReadFile(path), found)
            }
            Action::WriteFile(path) => {
                let path = resolve(&path)?;
                let found = self.writing(&path);
                (Action::WriteFile(path), found)
            }
            Action::ReplaceFile(path) => {
                let path = resolve(&path)?;
                let found = self.changing(&path, Level::Other);
                (Action::ReplaceFile(path), found)
            }
            Action::MoveFile { from, to } => {
                let (from, to) = (resolve(&from)?, resolve(&to)?);
                // Moving something away changes both places.
                // A file with keys stays one under another name.
                let found = self
                    .taking(&from)
                    .and(self.reading(&from))
                    .and(self.writing(&to));
                (Action::MoveFile { from, to }, found)
            }
            Action::TrashFile(path) => {
                let path = resolve(&path)?;
                let found = self.taking(&path);
                (Action::TrashFile(path), found)
            }
            Action::DeleteFile(path) => {
                let path = resolve(&path)?;
                let found = self.taking(&path).with([Risk::Deletion]);
                (Action::DeleteFile(path), found)
            }
        })
    }

    /// `path` must be resolved, as in the methods below.
    fn off_limits(&self, path: &Path) -> Option<Assessment> {
        self.secrets
            .iter()
            .any(|secret| is_within(path, secret))
            .then(|| Assessment::blocked(format!("{} is off limits", path.display())))
    }

    /// Whether something off limits is below this folder.
    pub fn holds_secrets(&self, path: &Path) -> bool {
        self.secrets.iter().any(|secret| is_within(secret, path))
    }

    pub fn reading(&self, path: &Path) -> Assessment {
        if let Some(blocked) = self.off_limits(path) {
            return blocked;
        }
        let name = path.file_name().and_then(OsStr::to_str).unwrap_or_default();
        let lower = name.to_ascii_lowercase();
        let keys = lower == ".env"
            || lower.starts_with(".env.")
            || lower.starts_with("id_rsa")
            || [".pem", ".key", ".p12", ".pfx", ".kdbx"]
                .iter()
                .any(|end| lower.ends_with(end));
        // Memory and environment of other programs.
        let system = path.starts_with("/proc") || path.starts_with("/etc/shadow");
        if keys || system {
            Assessment::new(Level::Read).with([Risk::Credentials])
        } else {
            Assessment::new(Level::Read)
        }
    }

    pub fn writing(&self, path: &Path) -> Assessment {
        // There is no undo yet, so replacing something is not a small change.
        let level = if path.symlink_metadata().is_ok() {
            Level::Other
        } else {
            Level::Low
        };
        self.changing(path, level)
    }

    fn taking(&self, path: &Path) -> Assessment {
        let found = self.changing(path, Level::Low);
        if self.holds_secrets(path) {
            return found.and(Assessment::blocked(format!(
                "{} contains files that are off limits",
                path.display()
            )));
        }
        if self.startup.iter().any(|startup| is_within(startup, path)) {
            return found.with([Risk::Security]);
        }
        found
    }

    fn changing(&self, path: &Path, level: Level) -> Assessment {
        if let Some(blocked) = self.off_limits(path) {
            return blocked;
        }
        let mut found = Assessment::new(level);
        let hooks = path
            .components()
            .any(|part| part.as_os_str().eq_ignore_ascii_case(".git"));
        if hooks || self.startup.iter().any(|startup| is_within(path, startup)) {
            found = found.with([Risk::Security]);
        }
        let shared = !is_within(path, &self.home) && !is_within(path, &temporary());
        if shared {
            found = found.with([Risk::Security]);
        }
        found
    }
}

fn temporary() -> PathBuf {
    let folder = std::env::temp_dir();
    folder.canonicalize().unwrap_or(folder)
}

/// Whether `path` is `folder` or below it.
fn is_within(path: &Path, folder: &Path) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        // Capital letters make no difference there.
        let lower = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
        lower(path).starts_with(lower(folder))
    } else {
        path.starts_with(folder)
    }
}

/// The real place of a path, with every link followed. The last parts do not
/// have to exist.
pub fn resolve(path: &Path) -> Result<PathBuf> {
    let failed = |error| Error::Path(path.to_owned(), error);
    if !path.is_absolute() {
        return Err(failed(std::io::Error::new(
            ErrorKind::InvalidInput,
            "it is not a full path",
        )));
    }
    let mut existing = path.to_owned();
    let mut missing = Vec::new();
    // A link to nowhere counts as existing, or a file could be created through
    // it in a place that was never checked.
    while existing
        .symlink_metadata()
        .is_err_and(|error| matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory))
    {
        match existing.components().next_back() {
            Some(Component::Normal(name)) => missing.push(name.to_owned()),
            _ => {
                return Err(failed(std::io::Error::new(
                    ErrorKind::InvalidInput,
                    "it goes up from a folder that does not exist",
                )));
            }
        }
        existing.pop();
    }
    let mut resolved = match existing.canonicalize() {
        Ok(resolved) => resolved,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let target = existing.read_link().map_err(failed)?;
            existing.pop();
            // Links in a circle give another error above, so this ends.
            resolve(&existing.join(target))?
        }
        Err(error) => return Err(failed(error)),
    };
    resolved.extend(missing.into_iter().rev());
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> (tempfile::TempDir, Places) {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().canonicalize().unwrap();
        for name in [".ssh", "docs", ".config/handfast"] {
            std::fs::create_dir_all(home.join(name)).unwrap();
        }
        std::fs::write(home.join("docs/old.txt"), "x").unwrap();
        let own = home.join(".config/handfast");
        let places = Places::new(home, vec![own]).unwrap();
        (folder, places)
    }

    fn assess(places: &Places, action: Action) -> Assessment {
        places.assess(action).unwrap().1
    }

    #[test]
    fn secrets_and_own_files_are_off_limits() {
        let (_folder, places) = places();
        let home = places.home.clone();
        for name in [
            ".ssh/id_ed25519",
            ".ssh",
            "docs/../.ssh/config",
            ".config/handfast/audit.jsonl",
        ] {
            for action in [Action::ReadFile, Action::WriteFile, Action::TrashFile] {
                let found = assess(&places, action(home.join(name)));
                assert!(found.blocked.is_some(), "{name}");
            }
        }
        // Moving the folder around them does not help.
        let found = assess(
            &places,
            Action::MoveFile {
                from: home.join(".config"),
                to: home.join("visible"),
            },
        );
        assert!(found.blocked.is_some());
        let near = assess(&places, Action::ReadFile(home.join(".sshx")));
        assert_eq!(near, Assessment::new(Level::Read));
    }

    #[test]
    fn changes_are_graded() {
        let (_folder, places) = places();
        let home = places.home.clone();
        let write = |name: &str| assess(&places, Action::WriteFile(home.join(name)));
        assert_eq!(write("docs/new.txt"), Assessment::new(Level::Low));
        assert_eq!(write("docs/old.txt"), Assessment::new(Level::Other));
        for name in [".bashrc", ".local/bin/ls", "docs/.git/hooks/pre-commit"] {
            assert!(write(name).risks.contains(&Risk::Security), "{name}");
        }
        let env = assess(&places, Action::ReadFile(home.join("docs/.env")));
        assert!(env.risks.contains(&Risk::Credentials));
        let delete = assess(&places, Action::DeleteFile(home.join("docs/old.txt")));
        assert!(delete.risks.contains(&Risk::Deletion));
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed() {
        use std::os::unix::fs::symlink;
        let (_folder, places) = places();
        let home = places.home.clone();
        symlink(home.join(".ssh"), home.join("docs/link")).unwrap();
        symlink(home.join(".ssh/new"), home.join("docs/nowhere")).unwrap();
        symlink("circle", home.join("docs/circle")).unwrap();
        for name in ["docs/link/id_ed25519", "docs/nowhere"] {
            let found = assess(&places, Action::WriteFile(home.join(name)));
            assert!(found.blocked.is_some(), "{name}");
        }
        assert!(resolve(&home.join("docs/circle")).is_err());
        assert!(resolve(&home.join("none/../../x")).is_err());
        assert!(resolve(Path::new("relative")).is_err());
        let outside = assess(&places, Action::WriteFile("/etc/new".into()));
        assert!(outside.risks.contains(&Risk::Security));
    }
}
