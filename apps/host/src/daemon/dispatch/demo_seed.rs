use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::Arc;

use rusqlite::Connection;

use crate::sdk_settings::demo::{self, Made};
use crate::serving::Serving;
use crate::session::STORE_FAILED;

#[cfg(test)]
#[path = "demo_seed_tests.rs"]
mod tests;

/// The demo project's folder name inside the projects folder.
pub(super) const FOLDER: &str = "CrazyAgent demo";

/// The demo's files, each path relative to its folder, with its contents.
const FILES: [(&str, &str); 5] = [
    ("README.md", include_str!("demo_seed/readme.txt")),
    ("app.js", include_str!("demo_seed/app.js")),
    ("index.html", include_str!("demo_seed/index.html")),
    ("style.css", include_str!("demo_seed/style.css")),
    (
        "test/app.test.js",
        include_str!("demo_seed/test/app.test.js"),
    ),
];

const FAILED: &str = "home_folder_failed";
const EXISTS: &str = "home_folder_exists";

/// Makes the demo's folder with its files, or finishes the one the app made before and could
/// not. The app records which folder is its own before and after it makes it, so another
/// folder of that name is never written into, and it removes nothing. A finished demo is left
/// as it is. Inputs: the host's store, its serving flag and where the folder goes. Output:
/// nothing, `home_folder_exists` for a folder the app did not make, or `home_folder_failed`.
pub(super) fn make(
    db: &mut Connection,
    serving: &Arc<Serving>,
    folder: &Path,
) -> Result<(), &'static str> {
    let made =
        demo::made(&db.transaction().map_err(|_| STORE_FAILED)?).map_err(|_| STORE_FAILED)?;
    let place = folder.to_str().ok_or(FAILED)?;
    let mut save = |id: &str, whole: bool| {
        let made = Made {
            folder: place.to_owned(),
            id: (!id.is_empty()).then(|| id.to_owned()),
            whole,
        };
        demo::save(db, serving, &made, super::super::now_ms())
    };
    let id = if std::fs::symlink_metadata(folder).is_ok() {
        let made = made.ok_or(EXISTS)?;
        let id = demo::identity_at(folder).ok_or(EXISTS)?;
        let begun = made.id.is_none() && made.folder == place && is_empty(folder);
        if made.id.as_ref() != Some(&id) && !begun {
            return Err(EXISTS);
        }
        if made.whole {
            return Ok(());
        }
        id
    } else {
        save("", false)?;
        std::fs::create_dir(folder).map_err(|error| match error.kind() {
            ErrorKind::AlreadyExists => EXISTS,
            _ => FAILED,
        })?;
        demo::identity_at(folder).ok_or(FAILED)?
    };
    save(&id, false)?;
    finish(folder)?;
    save(&id, true)
}

fn is_empty(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_none())
}

/// Writes what is missing of the demo's files: a file that is not there, and the rest of one
/// that was cut short. Any other file is kept as it is.
fn finish(folder: &Path) -> Result<(), &'static str> {
    let tests = folder.join("test");
    if std::fs::symlink_metadata(&tests).is_err() {
        std::fs::create_dir(&tests).map_err(|_| FAILED)?;
    }
    demo::identity_at(&tests).ok_or(EXISTS)?;
    for (path, body) in FILES {
        write_rest(&folder.join(path), body.as_bytes()).map_err(|_| FAILED)?;
    }
    Ok(())
}

fn write_rest(path: &Path, body: &[u8]) -> std::io::Result<()> {
    let found = match std::fs::symlink_metadata(path) {
        Ok(found) => found,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return File::create_new(path)?.write_all(body);
        }
        Err(error) => return Err(error),
    };
    let short = usize::try_from(found.len()).is_ok_and(|length| length < body.len());
    if !found.is_file() || !short {
        return Ok(());
    }
    match body.strip_prefix(std::fs::read(path)?.as_slice()) {
        Some(rest) => OpenOptions::new().append(true).open(path)?.write_all(rest),
        None => Ok(()),
    }
}
