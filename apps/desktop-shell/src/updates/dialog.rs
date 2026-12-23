use std::process::Command;

const KEEP: &str = "Keep running";
const STOP: &str = "Stop and restart";
const TITLE: &str = "CrazyAgent";

fn question(agents: u64) -> String {
    format!(
        "CrazyAgent was updated, but its background service is still the old one and runs \
         {agents} agent(s). Stopping it ends them now; their work so far stays on disk. Keep \
         running lets them finish, and you are asked again when you next open the app."
    )
}

#[cfg(target_os = "macos")]
fn show(text: &str) -> bool {
    let script = format!(
        "display dialog \"{text}\" with title \"{TITLE}\" buttons {{\"{KEEP}\", \"{STOP}\"}} \
         default button \"{KEEP}\" giving up after 600"
    );
    Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output()
        .is_ok_and(|out| {
            String::from_utf8_lossy(&out.stdout).contains(&format!("button returned:{STOP}"))
        })
}

#[cfg(all(unix, not(target_os = "macos")))]
fn show(text: &str) -> bool {
    let zenity = Command::new("zenity")
        .args(["--question", "--title", TITLE, "--text", text])
        .args(["--ok-label", STOP, "--cancel-label", KEEP])
        .status();
    match zenity {
        Ok(status) => status.success(),
        Err(_) => Command::new("kdialog")
            .args(["--title", TITLE, "--yes-label", STOP, "--no-label", KEEP])
            .args(["--warningyesno", text])
            .status()
            .is_ok_and(|status| status.success()),
    }
}

/// No dialog here, so running agents are kept.
#[cfg(not(unix))]
fn show(_: &str) -> bool {
    false
}

/// Asks the owner, in the OS's own dialog that no page can answer, whether the running agents
/// may be stopped. Input: how many run. Output: true only for an explicit yes.
pub fn stop_agents(agents: u64) -> bool {
    show(&question(agents))
}
