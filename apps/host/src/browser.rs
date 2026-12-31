use std::ffi::OsString;
use std::path::PathBuf;
#[cfg(any(unix, not(test)))]
use std::process::{Command, Stdio};
use std::sync::Arc;

/// Opens an address in the owner's browser. It is only ever given an address this host has
/// checked against the maker's own sign-in origin, never one a caller named.
pub(crate) type Browser = Arc<dyn Fn(&str) + Send + Sync>;

/// The system's own opener, with no shell. A failure is not reported, as the page draws the
/// address as well.
#[cfg(not(test))]
pub(crate) fn system_browser() -> Browser {
    let (program, words) = opener(std::env::consts::OS, std::env::var_os("SystemRoot"));
    opening(program, words)
}

/// The system's opener and the words it takes before the address. Inputs: the operating
/// system and, for Windows, the folder it is in. Output: them.
fn opener(os: &str, windows: Option<OsString>) -> (PathBuf, &'static [&'static str]) {
    match os {
        "macos" => ("/usr/bin/open".into(), &[]),
        "windows" => {
            let windows = windows.unwrap_or_else(|| r"C:\Windows".into());
            let program = PathBuf::from(windows).join("System32").join("rundll32.exe");
            (program, &["url.dll,FileProtocolHandler"])
        }
        _ => ("/usr/bin/xdg-open".into(), &[]),
    }
}

/// A browser that gives an address to `program` as its last argument, after `words`, with no
/// shell and no terminal, and reaps it on a thread of its own.
#[cfg(any(unix, not(test)))]
pub(crate) fn opening(program: PathBuf, words: &'static [&'static str]) -> Browser {
    Arc::new(move |url| {
        let mut opener = Command::new(&program);
        opener
            .args(words)
            .arg(url)
            .stderr(Stdio::null())
            .stdout(Stdio::null())
            .stdin(Stdio::null());
        let Ok(mut opened) = kernel_processes::spawn_gate::spawn(&mut opener) else {
            return;
        };
        let reaper = std::thread::Builder::new().name("sign-in-browser".into());
        let _ = reaper.spawn(move || opened.wait());
    })
}

/// No test opens a real browser.
#[cfg(test)]
pub(crate) fn system_browser() -> Browser {
    Arc::new(|_| {})
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn each_system_is_asked_with_an_opener_it_has() {
        let windows = std::ffi::OsString::from("D:/Windows");
        let (program, words) = opener("windows", Some(windows));
        assert!(program.starts_with("D:/Windows") && program.ends_with("System32/rundll32.exe"));
        assert_eq!(words, ["url.dll,FileProtocolHandler"]);
        assert_eq!(opener("macos", None).0, Path::new("/usr/bin/open"));
        assert_eq!(opener("linux", None).0, Path::new("/usr/bin/xdg-open"));
    }
}
