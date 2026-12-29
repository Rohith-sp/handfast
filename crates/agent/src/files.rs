//! What the file tools do. The policy has already resolved and allowed the paths.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};
use tokio_util::sync::CancellationToken;

const LARGEST_FILE: u64 = 10 * 1024 * 1024;
const MOST_LINES: usize = 500;
const MOST_CHARACTERS: usize = 20_000;

type Result<T> = std::result::Result<T, String>;

fn failed(path: &Path) -> impl Fn(std::io::Error) -> String {
    move |error| format!("{}: {error}", path.display())
}

/// Part of a text file, or the names in a folder.
pub fn read(path: &Path, from_line: usize) -> Result<String> {
    let text = if path.is_dir() {
        let mut names = Vec::new();
        for entry in fs::read_dir(path).map_err(failed(path))? {
            let entry = entry.map_err(failed(path))?;
            let folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            let end = if folder { "/" } else { "" };
            names.push(format!("{}{end}", entry.file_name().to_string_lossy()));
        }
        names.sort();
        names.join("\n")
    } else {
        text(path)?
    };
    if text.is_empty() {
        return Ok("[empty]".into());
    }
    let first = from_line.max(1);
    let mut part = String::new();
    let mut lines = text.lines().enumerate().skip(first - 1).peekable();
    if lines.peek().is_none() {
        return Err(format!("it has only {} lines", text.lines().count()));
    }
    let mut characters = 0;
    for (count, (index, line)) in lines.enumerate() {
        characters += line.chars().count();
        if count > 0 && (count == MOST_LINES || characters > MOST_CHARACTERS) {
            part.push_str(&format!("[more, continue with from_line {}]", index + 1));
            break;
        }
        if line.chars().count() > MOST_CHARACTERS {
            part.extend(line.chars().take(MOST_CHARACTERS));
            part.push_str(" [rest of this line left out]");
        } else {
            part.push_str(line);
        }
        part.push('\n');
    }
    Ok(part.trim_end_matches('\n').to_owned())
}

fn text(path: &Path) -> Result<String> {
    // Reading from a device or a pipe could wait forever.
    let kind = fs::metadata(path).map_err(failed(path))?;
    if !kind.is_file() {
        return Err(format!("{} is not a normal file", path.display()));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(LARGEST_FILE + 1).read_to_end(&mut bytes))
        .map_err(failed(path))?;
    if bytes.len() as u64 > LARGEST_FILE {
        return Err(format!("{} is too large", path.display()));
    }
    String::from_utf8(bytes).map_err(|_| format!("{} is not a text file", path.display()))
}

/// Creates a file, and fails if there is one.
pub fn create(path: &Path, content: &str) -> Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(failed(folder))?;
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| file.write_all(content.as_bytes()))
        .map_err(failed(path))
}

/// Replaces the content in one step, so a failure does not leave half a file.
pub fn replace(path: &Path, content: &str) -> Result<()> {
    let permissions = fs::metadata(path).map_err(failed(path))?.permissions();
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let new = path.with_file_name(format!(".{name}.handfast-{}", std::process::id()));
    create(&new, content)?;
    fs::set_permissions(&new, permissions)
        .and_then(|()| fs::rename(&new, path))
        .map_err(|error| {
            let _ = fs::remove_file(&new);
            failed(path)(error)
        })
}

/// Replaces `old`, which must be there exactly once.
pub fn edit(path: &Path, old: &str, new: &str) -> Result<()> {
    let text = text(path)?;
    match text.matches(old).take(2).count() {
        _ if old.is_empty() => Err("`old` is empty".into()),
        0 => Err("`old` is not in the file".into()),
        1 => replace(path, &text.replacen(old, new, 1)),
        _ => Err("`old` is in the file more than once, so include more text around it".into()),
    }
}

pub fn rename(from: &Path, to: &Path) -> Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(format!("{} exists already", to.display()));
    }
    fs::rename(from, to).map_err(failed(from))
}

pub fn trash(path: &Path) -> Result<()> {
    #[cfg_attr(not(target_os = "macos"), expect(unused_mut))]
    let mut context = trash::TrashContext::default();
    // The other way asks the Finder, which needs a permission of its own.
    #[cfg(target_os = "macos")]
    trash::macos::TrashContextExtMacos::set_delete_method(
        &mut context,
        trash::macos::DeleteMethod::NsFileManager,
    );
    context
        .delete(path)
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// Deletes one thing after the other, so it can stop in between.
pub fn delete(path: &Path, stop: &CancellationToken) -> Result<()> {
    if stop.is_cancelled() {
        return Err("stopped".into());
    }
    let kind = path.symlink_metadata().map_err(failed(path))?.file_type();
    if kind.is_dir() {
        for entry in fs::read_dir(path).map_err(failed(path))? {
            delete(&entry.map_err(failed(path))?.path(), stop)?;
        }
        return fs::remove_dir(path).map_err(failed(path));
    }
    fs::remove_file(path)
        .or_else(|error| {
            // On Windows, a link to a folder counts as a folder here.
            if cfg!(windows) && kind.is_symlink() {
                fs::remove_dir(path)
            } else {
                Err(error)
            }
        })
        .map_err(failed(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_created_changed_and_moved() {
        let folder = tempfile::tempdir().unwrap();
        let (a, b) = (folder.path().join("deep/a"), folder.path().join("b"));
        create(&a, "one two two").unwrap();
        assert!(create(&a, "x").is_err());
        assert!(edit(&a, "two", "x").is_err());
        assert!(edit(&a, "three", "x").is_err());
        edit(&a, "one", "1").unwrap();
        assert_eq!(read(&a, 1).unwrap(), "1 two two");
        assert_eq!(read(folder.path(), 1).unwrap(), "deep/");
        create(&b, "").unwrap();
        assert!(rename(&a, &b).is_err());
        delete(&b, &CancellationToken::new()).unwrap();
        rename(&a, &b).unwrap();
        assert_eq!(read(folder.path(), 1).unwrap(), "b\ndeep/");
        assert_eq!(read(&folder.path().join("deep"), 1).unwrap(), "[empty]");
    }

    #[test]
    fn long_files_are_read_in_parts() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a");
        let lines: Vec<String> = (1..=700).map(|line| line.to_string()).collect();
        create(&path, &lines.join("\n")).unwrap();
        let start = read(&path, 1).unwrap();
        assert!(start.ends_with("500\n[more, continue with from_line 501]"));
        let end = read(&path, 501).unwrap();
        assert!(end.starts_with("501\n") && end.ends_with("\n700"));
        assert!(read(&path, 701).is_err());
        fs::write(&path, [0xff, 0xfe]).unwrap();
        assert!(read(&path, 1).is_err());
    }

    #[test]
    fn deleting_can_be_stopped_and_keeps_link_targets() {
        let folder = tempfile::tempdir().unwrap();
        let (deep, kept) = (folder.path().join("deep"), folder.path().join("kept"));
        create(&deep.join("a/b"), "x").unwrap();
        create(&kept.join("c"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&kept, deep.join("link")).unwrap();
        let stop = CancellationToken::new();
        stop.cancel();
        assert!(delete(&deep, &stop).is_err());
        assert!(deep.join("a/b").exists());
        delete(&deep, &CancellationToken::new()).unwrap();
        assert!(!deep.exists() && kept.join("c").exists());
    }

    #[test]
    #[ignore = "puts files in the real trash, so only for CI"]
    fn trashing_a_link_keeps_its_target() {
        let folder = tempfile::tempdir().unwrap();
        let (file, link) = (folder.path().join("file"), folder.path().join("link"));
        create(&file, "x").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&file, &link).unwrap();
            trash(&link).unwrap();
            assert!(file.exists());
        }
        assert!(link.symlink_metadata().is_err());
        trash(&file).unwrap();
        assert!(!file.exists());
    }
}
