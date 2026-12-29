//! `crazyagent update`: which release channel this app follows and whether that channel has a
//! newer version. It installs nothing: this command ships inside the app, which updates
//! itself.

use std::ffi::OsString;
use std::path::Path;

use kernel_processes::update::{
    Channel, UpdateError, is_newer, not_published, read_channel, write_channel,
};
use serde::Deserialize;

/// Why the command failed.
#[derive(Debug, PartialEq, Eq)]
pub enum Failed {
    /// The words are not its own.
    Usage,
    /// The sentence that says what went wrong.
    Said(String),
}

/// What the words after `update` ask.
#[derive(Default)]
struct Asked {
    check: bool,
    channel: Option<Channel>,
}

/// The one field this command reads from a channel's release feed.
#[derive(Deserialize)]
struct Feed {
    version: String,
}

fn asked(args: &[OsString]) -> Option<Asked> {
    let mut asked = Asked::default();
    let mut words = args.iter().map(|word| word.to_str());
    while let Some(word) = words.next() {
        match word? {
            "--check" if !asked.check => asked.check = true,
            "--channel" if asked.channel.is_none() => {
                asked.channel = Some(Channel::parse(words.next()??)?);
            }
            _ => return None,
        }
    }
    Some(asked)
}

fn told(error: UpdateError) -> Failed {
    Failed::Said(error.message)
}

/// Runs the command. A picked channel is saved once its feed was read. Inputs: the arguments after `update`, the app's state folder, the
/// running version and the source of a channel's release feed. Output: what to say.
///
/// # Errors
///
/// [`Failed::Usage`] before anything is read or saved; [`Failed::Said`] for a channel that
/// cannot be read or saved and for a feed that cannot be fetched or read.
pub fn update(
    args: &[OsString],
    state_root: &Path,
    current: &str,
    feed: impl FnOnce(Channel) -> Result<Vec<u8>, UpdateError>,
) -> Result<String, Failed> {
    let asked = asked(args).ok_or(Failed::Usage)?;
    let channel = match asked.channel {
        Some(channel) => channel,
        None => read_channel(state_root).map_err(told)?,
    };
    let bytes = feed(channel).map_err(|error| match error.code {
        "update_download_missing" => told(not_published(channel)),
        _ => told(error),
    })?;
    let unreadable = || Failed::Said("The release feed could not be read.".to_owned());
    let named: Feed = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
    let newer = is_newer(&named.version, current).map_err(|_| unreadable())?;
    if asked.channel.is_some() {
        write_channel(state_root, channel).map_err(told)?;
    }
    let followed = channel.as_str();
    if !newer {
        return Ok(format!(
            "CrazyAgent {current} is up to date on the {followed} channel."
        ));
    }
    Ok(format!(
        "CrazyAgent {} is available on the {followed} channel. This is {current}. Update the \
         app to get it: open CrazyAgent, then Updates in Settings.",
        named.version
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel_processes::update::fail;
    use std::cell::RefCell;

    fn words(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    /// One run against a feed that names `version`, with the channels it was asked for.
    fn run(args: &[&str], root: &Path, version: &str) -> (Result<String, Failed>, Vec<Channel>) {
        let asked = RefCell::new(Vec::new());
        let feed = format!(r#"{{"version":"{version}","platforms":{{}}}}"#);
        let said = update(&words(args), root, "2.5.0", |channel| {
            asked.borrow_mut().push(channel);
            Ok(feed.into_bytes())
        });
        (said, asked.into_inner())
    }

    fn state() -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        write_channel(folder.path(), Channel::Stable).unwrap();
        folder
    }

    #[test]
    fn a_newer_version_is_named_and_nothing_is_installed() {
        let root = state();
        for args in [&["--check"][..], &[]] {
            let (said, asked) = run(args, root.path(), "2.6.0");
            let said = said.unwrap();
            assert_eq!(asked, [Channel::Stable]);
            assert!(
                said.contains("2.6.0 is available on the stable channel"),
                "{said}"
            );
            assert!(said.contains("Update the app"), "{said}");
        }
        let (said, _) = run(&["--check"], root.path(), "2.5.0");
        assert_eq!(
            said.unwrap(),
            "CrazyAgent 2.5.0 is up to date on the stable channel."
        );
    }

    #[test]
    fn a_picked_channel_is_saved_and_asked() {
        let root = state();
        let (said, asked) = run(&["--channel", "dev", "--check"], root.path(), "2.5.0");
        assert!(said.unwrap().contains("dev channel"));
        assert_eq!(asked, [Channel::Dev]);
        assert_eq!(read_channel(root.path()).unwrap(), Channel::Dev);
    }

    #[test]
    fn a_picked_channel_is_kept_only_when_its_feed_was_read() {
        let root = state();
        let picked = words(&["--channel", "dev"]);
        let lost = update(&picked, root.path(), "2.5.0", |_| {
            Err(fail("update_download_missing", "404"))
        });
        assert!(lost.is_err());
        assert_eq!(read_channel(root.path()).unwrap(), Channel::Stable);
        let (said, _) = run(&["--channel", "dev"], root.path(), "newest");
        assert!(said.is_err());
        assert_eq!(read_channel(root.path()).unwrap(), Channel::Stable);
    }

    #[test]
    fn words_it_does_not_know_save_nothing_and_fetch_nothing() {
        let root = state();
        for args in [
            &["--channel", "nightly"][..],
            &["--channel"],
            &["--channel", "dev", "--force"],
            &["--channel", "dev", "--channel", "dev"],
            &["--check", "--check"],
        ] {
            let (said, asked) = run(args, root.path(), "2.6.0");
            assert_eq!(said, Err(Failed::Usage), "{args:?}");
            assert!(asked.is_empty());
        }
        assert_eq!(read_channel(root.path()).unwrap(), Channel::Stable);
    }

    #[test]
    fn a_feed_that_cannot_be_trusted_is_reported_and_not_quoted() {
        let root = state();
        for version in ["\\u001b]0;owned", "newest", ""] {
            let (said, _) = run(&["--check"], root.path(), version);
            let Err(Failed::Said(why)) = said else {
                panic!("{version} was taken: {said:?}");
            };
            assert!(!why.contains("owned") && !why.contains('\u{1b}'), "{why}");
        }
        let lost = update(&words(&["--check"]), root.path(), "2.5.0", |_| {
            Err(fail("update_download_missing", "404"))
        });
        let missing = "No stable release is published yet.";
        assert_eq!(lost, Err(Failed::Said(missing.to_owned())));
    }
}
