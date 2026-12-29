use std::process::Command;

const KEEP: &str = "Keep running";
const STOP: &str = "Stop and restart";
const LATER: &str = "Not now";
const INSTALL: &str = "Install and restart";
const VERSION_CHARS_MAX: usize = 64;
const TITLE: &str = "CrazyAgent";

fn question(running: u64) -> String {
    format!(
        "CrazyAgent was updated, but its background service is still the old one and has \
         {running} running task(s): agents, terminals, sign-ins, installs, clones, folder moves \
         or copies, landings or workflow runs. Stopping it ends them now; their work so far stays on disk. Keep running leaves \
         them as they are, and you are asked again when you next open the app."
    )
}

#[cfg(target_os = "macos")]
fn show(text: &str, no: &str, yes: &str) -> bool {
    let script = format!(
        "display dialog \"{text}\" with title \"{TITLE}\" buttons {{\"{no}\", \"{yes}\"}} \
         default button \"{no}\" giving up after 600"
    );
    Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output()
        .is_ok_and(|out| {
            String::from_utf8_lossy(&out.stdout).contains(&format!("button returned:{yes}"))
        })
}

#[cfg(all(unix, not(target_os = "macos")))]
fn show(text: &str, no: &str, yes: &str) -> bool {
    let zenity = Command::new("zenity")
        .args(["--question", "--title", TITLE, "--text", text])
        .args(["--ok-label", yes, "--cancel-label", no])
        .status();
    match zenity {
        Ok(status) => status.success(),
        Err(_) => Command::new("kdialog")
            .args(["--title", TITLE, "--yes-label", yes, "--no-label", no])
            .args(["--warningyesno", text])
            .status()
            .is_ok_and(|status| status.success()),
    }
}

/// No dialog here, so the answer is always no.
#[cfg(not(unix))]
fn show(_: &str, _: &str, _: &str) -> bool {
    false
}

/// Asks the owner, in the OS's own dialog that no page can answer, whether the running work
/// may be stopped. Input: how many pieces run. Output: true only for an explicit yes.
pub fn stop_agents(running: u64) -> bool {
    show(&question(running), KEEP, STOP)
}

/// The offer of a release, its version cut to the characters a version holds so no feed can
/// write into the dialog or its script.
fn offer(version: &str) -> String {
    let version: String = version
        .chars()
        .filter(|char| char.is_ascii_alphanumeric() || ".-+".contains(*char))
        .take(VERSION_CHARS_MAX)
        .collect();
    format!(
        "The CrazyAgent background service is not usable. Version {version} is available. \
         Install it and restart the app?"
    )
}

/// Asks the owner whether to install a release. Input: its version. Output: true only for an
/// explicit yes.
pub fn install(version: &str) -> bool {
    show(&offer(version), LATER, INSTALL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feeds_version_cannot_write_into_the_dialog_script() {
        let text = offer("9.0.0\" & (do shell script \"x\") & \"");
        assert!(
            !text.contains('"') && !text.contains('(') && !text.contains('&'),
            "{text}"
        );
        assert!(text.contains("9.0.0"));
    }
}
