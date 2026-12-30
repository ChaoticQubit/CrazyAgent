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
    opening(if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "/usr/bin/xdg-open"
    })
}

/// A browser that gives an address to `program` as its only argument, with no shell and no
/// terminal, and reaps it on a thread of its own.
#[cfg(any(unix, not(test)))]
pub(crate) fn opening(program: &'static str) -> Browser {
    Arc::new(move |url| {
        let mut opener = Command::new(program);
        opener
            .arg(url)
            .stderr(Stdio::null())
            .stdout(Stdio::null())
            .stdin(Stdio::null());
        let Ok(mut opened) = opener.spawn() else {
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
